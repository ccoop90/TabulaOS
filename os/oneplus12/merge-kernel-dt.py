"""Run the pinned LineageOS Qualcomm merge pipeline on native Kbuild DT outputs."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys


def stage_inputs(vendor, base, techpack):
    blobs = sorted([*vendor.rglob("*.dtb"), *vendor.rglob("*.dtbo")])
    if not blobs:
        raise ValueError("No Kbuild device-tree outputs found.")
    for blob in blobs:
        relative = blob.relative_to(vendor)
        destination = base / blob.name if len(relative.parts) == 2 else techpack / relative
        if destination.exists():
            raise ValueError(f"Duplicate base filename: {destination.name}")
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(blob, destination)
    return len(blobs)


def validate_overlays(trees, tools, log):
    checks = 0
    with log.open("w") as stream:
        for dtb in trees:
            for dtbo in trees:
                if (Path(dtb.filename).suffix == ".dtb"
                        and Path(dtbo.filename).suffix == ".dtbo" and dtbo > dtb):
                    subprocess.run(
                        [str(tools / "ufdt_apply_overlay"), dtb.filename,
                         dtbo.filename, "/dev/null"], check=True,
                        stdout=stream, stderr=subprocess.STDOUT,
                    )
                    checks += 1
    if not checks:
        raise ValueError("No compatible base/overlay pairs were validated.")
    return checks


def validate_outputs(merged, lineage, tools, log):
    # The upstream worker loop does not retrieve overlay-check exceptions.
    spec = importlib.util.spec_from_file_location(
        "lineage_merge_dtbs", lineage / "build/tools/merge_dtbs.py"
    )
    merger = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(merger)
    return validate_overlays(merger.parse_dt_files(str(merged)), tools, log)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    parser.add_argument("dt_kbuild_output", type=Path)
    parser.add_argument("native_tools", type=Path)
    parser.add_argument("new_output", type=Path)
    args = parser.parse_args()
    try:
        if platform.system() != "Linux" or platform.machine() != "aarch64":
            raise ValueError("Run the merge pipeline on ARM64 Linux.")
        root = args.build_root.resolve(strict=True)
        lineage = root / "sources/lineage-build-config"
        revision = subprocess.check_output(
            ["git", "-C", str(lineage), "rev-parse", "HEAD"], text=True
        ).strip()
        status = subprocess.check_output(
            ["git", "-C", str(lineage), "status", "--porcelain"], text=True
        ).strip()
        if revision != "ca37c450e98fefb0cd53b864c469c1a7d024c53f" or status:
            raise ValueError("Expected the clean installed-build LineageOS merge tools.")
        tools = args.native_tools.resolve(strict=True)
        for name in ("fdtget", "fdtput", "fdtoverlay", "fdtoverlaymerge", "ufdt_apply_overlay"):
            header = subprocess.check_output(
                ["readelf", "-h", str(tools / name)], text=True
            )
            if "AArch64" not in header:
                raise ValueError(f"Not an ARM64 merge tool: {name}")
        vendor = args.dt_kbuild_output.resolve(strict=True) / "arch/arm64/boot/dts/vendor"
        out = args.new_output.resolve()
        out.mkdir(parents=True, exist_ok=False)
        base, techpack, merged = (out / name for name in ("base", "techpack", "merged"))
        for directory in (base, techpack, merged):
            directory.mkdir()
        input_count = stage_inputs(vendor, base, techpack)
        environment = os.environ.copy()
        environment["PATH"] = str(tools) + os.pathsep + environment["PATH"]
        log = out / "merge.log"
        with log.open("w") as stream:
            subprocess.run(
                [sys.executable, str(lineage / "build/tools/merge_dtbs.py"),
                 "--base", str(base), "--techpack", str(techpack), "--out", str(merged)],
                check=True, env=environment, stdout=stream, stderr=subprocess.STDOUT,
            )
        outputs = sorted([*merged.glob("*.dtb"), *merged.glob("*.dtbo")])
        if not outputs:
            raise ValueError("Merge pipeline produced no output trees.")
        os.environ["PATH"] = environment["PATH"]
        checks = validate_outputs(merged, lineage, tools, out / "overlay-checks.log")
        with (out / "SHA256SUMS").open("w") as stream:
            for blob in outputs:
                stream.write(f"{hashlib.sha256(blob.read_bytes()).hexdigest()}  "
                             f"merged/{blob.name}\n")
        (out / "merge-provenance.json").write_text(json.dumps({
            "lineage_revision": revision, "input_blob_count": input_count,
            "output_blob_count": len(outputs), "host": "aarch64",
            "bootloader_overlay_checks": checks,
            "reference_properties_equal": False, "handset_validated": False,
        }, indent=2) + "\n")
        print(f"Pinned merge completed: {len(outputs)} trees. Handset remains untested.")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Kernel DT merge failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
