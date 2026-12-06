"""Build a pinned ARM64 kernel with the reconstructed Android-source compiler."""

import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import struct
import sys

spec = importlib.util.spec_from_file_location(
    "external_modules", Path(__file__).with_name("build-external-modules.py")
)
modules = importlib.util.module_from_spec(spec)
spec.loader.exec_module(modules)
spec = importlib.util.spec_from_file_location(
    "fetch_sources", Path(__file__).with_name("fetch-sources.py")
)
sources = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sources)


def config_values(text):
    return dict(line.split("=", 1) for line in text.splitlines() if line.startswith("CONFIG_"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    parser.add_argument("new_output", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--diagnostic", action="store_true",
                        help="Enable devtmpfs for the storage-nonwriting diagnostic init.")
    args = parser.parse_args()
    try:
        if not 1 <= args.jobs <= 12:
            raise ValueError("Use 1-12 build jobs and provision sufficient ARM VM memory.")
        root = args.build_root.resolve(strict=True)
        environment, compiler = modules.native_environment(root)
        reference_path = root / "reference/installed-kernel.config"
        if hashlib.sha256(reference_path.read_bytes()).hexdigest() != (
            "33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad"
        ):
            raise ValueError("Kernel reference config does not match the retained installed image.")
        for repo, revision in sources.port.SOURCE_REVISIONS.items():
            source = root / "sources" / sources.SOURCE_NAMES[repo]
            if (sources.git(source, "rev-parse", "HEAD") != revision
                    or sources.git(source, "status", "--porcelain")):
                raise ValueError(f"Expected clean manifest-pinned source: {source}")
        for alias, target in (
            ("sm8650-modules", "modules"), ("sm8650-devicetrees", "devicetrees"),
        ):
            if (root / "sources" / alias).resolve(strict=True) != (root / "sources" / target):
                raise ValueError(f"Unexpected kernel source alias: {alias}")
        output = args.new_output.resolve()
        output.mkdir(parents=True, exist_ok=False)
        kernel = root / "sources/kernel"
        log = output / "build.log"
        base_command = [
            "make", "-C", str(kernel), f"O={output}", "ARCH=arm64",
            "LLVM=1", "LLVM_IAS=1", "CONFIG_OPLUS_DEVICE_DTBS=y", "CONFIG_WAFFLE_DTB=y",
        ]
        with log.open("w") as stream:
            def run(command):
                subprocess.run(command, env=environment, check=True,
                               stdout=stream, stderr=subprocess.STDOUT)

            run([*base_command, "gki_defconfig"])
            fragments = [
                kernel / "arch/arm64/configs/vendor/pineapple_GKI.config",
                kernel / "arch/arm64/configs/vendor/oplus/pineapple_GKI.config",
            ]
            if args.diagnostic:
                fragments.append(Path(__file__).with_name("diagnostic-kernel.config"))
            for fragment in fragments:
                run([str(kernel / "scripts/kconfig/merge_config.sh"), "-m", "-O", str(output),
                     str(output / ".config"), str(fragment)])
                run([*base_command, "olddefconfig"])
            config = config_values((output / ".config").read_text())
            if config.get("CONFIG_CC_VERSION_TEXT") != f'"{compiler}"':
                raise ValueError("Kernel configuration identifies a different compiler.")
            if config.get("CONFIG_DEBUG_INFO_BTF") != "y" or config.get("CONFIG_MODVERSIONS") != "y":
                raise ValueError("Do not disable reference BTF or module versioning to force a build.")
            reference = config_values(reference_path.read_text())
            differences = {
                name: {"reference": reference.get(name), "candidate": config.get(name)}
                for name in sorted(reference.keys() | config.keys())
                if reference.get(name) != config.get(name)
            }
            (output / "config-differences.json").write_text(json.dumps(differences, indent=2) + "\n")
            print(f"Building native kernel; {len(differences)} config differences need review. "
                  f"Log: {log}", flush=True)
            run([*base_command, f"-j{args.jobs}", "Image", "modules", "dtbs"])
        image = output / "arch/arm64/boot/Image"
        if image.read_bytes()[56:60] != b"ARM\x64":
            raise ValueError("Kernel Image does not have the ARM64 header magic.")
        header = subprocess.check_output(["readelf", "-h", str(output / "vmlinux")], text=True)
        if "AArch64" not in header:
            raise ValueError("Kernel ELF is not AArch64.")
        blobs = sorted(output.rglob("*.ko"))
        if not blobs or not (output / "Module.symvers").stat().st_size:
            raise ValueError("Kernel did not produce modules and versioned symbols.")
        release = (output / "include/config/kernel.release").read_text().strip()
        if release != "6.1.177-g311084c0cf6d":
            raise ValueError(f"Unexpected pinned kernel release: {release}")
        for blob in blobs:
            header = subprocess.check_output(["readelf", "-h", str(blob)], text=True)
            if "AArch64" not in header:
                raise ValueError(f"Non-ARM64 module: {blob}")
            vermagic = subprocess.check_output(
                ["modinfo", "-F", "vermagic", str(blob)], text=True
            ).strip()
            if not vermagic.startswith(release + " "):
                raise ValueError(f"Module kernel release mismatch: {blob}")
        vendor = output / "arch/arm64/boot/dts/vendor"
        trees = sorted([*vendor.rglob("*.dtb"), *vendor.rglob("*.dtbo")])
        if not trees:
            raise ValueError("Kernel build produced no device trees.")
        for tree in trees:
            data = tree.read_bytes()
            if len(data) < 40 or struct.unpack_from(">II", data) != (0xD00DFEED, len(data)):
                raise ValueError(f"Invalid compiled device-tree header: {tree}")
        files = [image, output / "vmlinux", output / ".config", output / "Module.symvers",
                 output / "include/config/kernel.release", *blobs, *trees]
        with (output / "SHA256SUMS").open("w") as stream:
            for blob in files:
                with blob.open("rb") as source:
                    digest = hashlib.file_digest(source, "sha256").hexdigest()
                stream.write(f"{digest}  "
                             f"{blob.relative_to(output)}\n")
        (output / "build-provenance.json").write_text(json.dumps({
            "compiler": compiler, "source_revisions": sources.port.SOURCE_REVISIONS,
            "diagnostic": args.diagnostic, "module_count": len(blobs),
            "kernel_release": release, "device_tree_count": len(trees),
            "config_difference_count": len(differences), "reference_abi_validated": False,
            "external_modules_built": False, "handset_validated": False,
        }, indent=2) + "\n")
        print("Native kernel built. Config/ABI review, external modules and phone validation remain.")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Native kernel build failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
