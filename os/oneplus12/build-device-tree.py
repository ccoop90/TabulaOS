"""Reconstruct the selected waffle DT on ARM64; outputs are not phone boot images."""

import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import platform
import re
import subprocess
import sys


def run(*args, **kwargs):
    return subprocess.run(list(map(str, args)), check=True, **kwargs)


def cells(blob, property_name):
    result = run("fdtget", "-t", "x", blob, "/", property_name,
                 capture_output=True, text=True)
    return [int(value, 16) for value in result.stdout.split()]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    parser.add_argument("new_output", type=Path)
    args = parser.parse_args()
    try:
        if platform.system() != "Linux" or platform.machine() != "aarch64":
            raise ValueError("Use the ARM64 Linux environment.")
        root = args.build_root.resolve(strict=True)
        spec = importlib.util.spec_from_file_location(
            "prepare_port", Path(__file__).with_name("prepare-port.py")
        )
        port = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(port)
        for repo, name in (
            ("android_kernel_oneplus_sm8650", "kernel"),
            ("android_kernel_oneplus_sm8650-devicetrees", "devicetrees"),
            ("android_kernel_oneplus_sm8650-modules", "modules"),
        ):
            path = root / "sources" / name
            head = run("git", "-C", path, "rev-parse", "HEAD",
                       capture_output=True, text=True).stdout.strip()
            status = run("git", "-C", path, "status", "--porcelain",
                         capture_output=True, text=True).stdout.strip()
            if head != port.SOURCE_REVISIONS[repo] or status:
                raise ValueError(f"Expected clean pinned source: {path}")
        tree = root / "sources/devicetrees"
        modules = root / "sources/modules"
        out = args.new_output.resolve()
        out.mkdir(parents=True, exist_ok=False)
        includes = [
            root / "sources/kernel/include",
            root / "sources/kernel/scripts/dtc/include-prefixes",
            tree / "qcom", tree / "oplus",
        ]
        includes += sorted({
            path.parent for base in (tree / "qcom", modules)
            for name in ("bindings", "dt-bindings")
            for path in base.rglob(name) if path.is_dir()
        })
        flags = [arg for path in includes for arg in ("-I", str(path))]

        def compile_tree(source, name):
            blob = out / name
            preprocessed = blob.with_suffix(".preprocessed.dts")
            with preprocessed.open("w") as stream:
                run("cc", "-E", "-nostdinc", "-undef", "-D__DTS__",
                    "-x", "assembler-with-cpp", *flags, source, stdout=stream)
            with blob.with_suffix(".log").open("w") as log:
                run("dtc", "-@", "-I", "dts", "-O", "dtb", "-o", blob,
                    preprocessed, stdout=log, stderr=subprocess.STDOUT)
            return blob

        raw = compile_tree(tree / "qcom/pineapple-v2.dts", "raw-pineapple-v2.dtb")
        board = compile_tree(
            tree / "oplus/waffle-22877-pineapple-overlay.dts", "waffle-22877.dtbo"
        )
        if cells(board, "oplus,project-id") != [22877]:
            raise ValueError("Unexpected board project.")
        selected = []
        for source in sorted((tree / "qcom").rglob("pineapple*.dts")):
            if source.parent == tree / "qcom" or "oplus" in source.relative_to(tree).parts:
                continue
            # Select explicit generic board-zero sources before compilation.
            if not re.search(r"qcom,board-id\s*=\s*<0\s+0>\s*;", source.read_text()):
                continue
            blob = compile_tree(
                source, str(source.relative_to(tree)).replace("/", "_") + ".dtbo"
            )
            ids = cells(blob, "qcom,msm-id")
            if cells(blob, "qcom,board-id") == [0, 0] and (557, 0x20000) in list(
                zip(ids[::2], ids[1::2])
            ):
                selected.append(blob)
        if not selected:
            raise ValueError("No generic Pineapple v2 techpack overlays selected.")
        merged = out / "merged-pineapple-v2.dtb"
        merged.write_bytes(raw.read_bytes())
        pending = selected.copy()
        applied = []
        while pending:
            progress = False
            for blob in pending.copy():
                candidate = out / "merge-next.dtb"
                result = subprocess.run(
                    ["fdtoverlay", "-i", str(merged), "-o", str(candidate), str(blob)],
                    capture_output=True, text=True,
                )
                if result.returncode:
                    print(f"Deferred overlay {blob.name}: {result.stderr.strip()}", flush=True)
                    continue
                candidate.replace(merged)
                pending.remove(blob)
                applied.append(blob.name)
                progress = True
            if not progress:
                raise ValueError(f"Unresolved techpack dependencies: {[p.name for p in pending]}")
        run("fdtoverlay", "-i", merged, "-o", out / "merged-waffle-22877.dtb", board)
        blobs = sorted([*out.glob("*.dtb"), *out.glob("*.dtbo")])
        with (out / "SHA256SUMS").open("w") as manifest:
            for blob in blobs:
                manifest.write(f"{hashlib.sha256(blob.read_bytes()).hexdigest()}  {blob.name}\n")
        (out / "merge-summary.json").write_text(json.dumps({
            "applied": applied, "board_overlay_applies": True,
            "reference_equivalence": False, "handset_tested": False,
            "selection_pipeline_validated": False,
            "source_revisions": {
                name: port.SOURCE_REVISIONS[name] for name in (
                    "android_kernel_oneplus_sm8650",
                    "android_kernel_oneplus_sm8650-devicetrees",
                    "android_kernel_oneplus_sm8650-modules",
                )
            },
            "remaining_checks": [
                "Compare alternative NFC and test-techpack selection against official DTB 2.",
                "Validate full Qualcomm merge order and semantic properties, not only fixups.",
            ],
        }, indent=2) + "\n")
        print(f"Compiled and merged selected board tree: {out}; not handset validated.")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Device-tree reconstruction failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
