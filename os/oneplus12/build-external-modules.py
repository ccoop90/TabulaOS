#!/usr/bin/env python3
"""Build the pinned device's external modules in the prepared Linux build host."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys


def native_environment(root):
    if platform.system() != "Linux" or platform.machine() != "aarch64":
        raise ValueError("Build external modules on ARM64 Linux.")
    toolchain = root / "toolchains/clang-native"
    provenance = json.loads((toolchain / "build-provenance.json").read_text())
    if (provenance.get("revision") != "5e96669f06077099aa41290cdb4c5e6fa0f59349"
            or provenance.get("host") != "aarch64"):
        raise ValueError("Native compiler provenance does not match the installed-build source.")
    for name in ("clang", "ld.lld", "llvm-ar", "llvm-nm", "llvm-objcopy",
                 "llvm-objdump", "llvm-readelf", "llvm-strip"):
        tool = toolchain / "bin" / name
        header = subprocess.check_output(["readelf", "-h", str(tool)], text=True)
        if "AArch64" not in header:
            raise ValueError(f"Non-ARM64 compiler tool: {tool}")
    version = subprocess.check_output(
        [str(toolchain / "bin/clang"), "--version"], text=True
    ).strip()
    if version != provenance.get("compiler_version") or "clang version 21." not in version:
        raise ValueError("Native compiler identity differs from its build provenance.")
    environment = os.environ.copy()
    environment["PATH"] = str(toolchain / "bin") + os.pathsep + environment["PATH"]
    return environment, version.splitlines()[0]


def module_targets(board_config):
    blocks = re.findall(
        r"^TARGET_KERNEL_EXT_MODULES\s*(?::=|\+=)\s*([^\n]*(?:\n[ \t]+[^\n]*)*)",
        board_config, re.M,
    )
    targets = " ".join(blocks).replace("\\", " ").split()
    if not targets or any(
        not re.fullmatch(r"[a-zA-Z0-9_./-]+(?::kbuild)?", target)
        or ".." in target.split(":")[0].split("/")
        or target.startswith("/")
        for target in targets
    ):
        raise ValueError("Invalid or missing BoardConfig external module targets")
    return targets


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    parser.add_argument("--jobs", type=int, default=1,
                        help="Compile workers within each target (1-18); target order is unchanged.")
    parser.add_argument("--resume", action="store_true",
                        help="Skip the successful target prefix in the existing progress file.")
    args = parser.parse_args()
    if not 1 <= args.jobs <= 18:
        raise ValueError("Use 1-18 module build jobs and provision sufficient ARM VM memory.")
    root = args.build_root.resolve(strict=True)
    environment, compiler = native_environment(root)
    source = root / "sources/kernel"
    output = root / "out/waffle-diagnostic"
    exported = root / "sources/modules-build"
    if not (exported / "qcom").is_dir() or not (output / "Module.symvers").is_file():
        raise ValueError("Prepare the modules-build source export and diagnostic kernel first")
    kernel_config = (output / ".config").read_text()
    if f'CONFIG_CC_VERSION_TEXT="{compiler}"' not in kernel_config.splitlines():
        raise ValueError("Rebuild the diagnostic kernel with the same native compiler first.")
    alias = root / "out/sm8650-modules"
    if not alias.exists() and not alias.is_symlink():
        alias.symlink_to("modules-build", target_is_directory=True)
    if alias.resolve() != (root / "out/modules-build").resolve():
        raise ValueError("Unexpected out/sm8650-modules alias")
    config = (root / "sources/common/BoardConfigCommon.mk").read_text()
    targets = module_targets(config)
    board_platform = re.search(r"^TARGET_BOARD_PLATFORM\s*:=\s*(\w+)\s*$", config, re.M)
    if board_platform is None:
        raise ValueError("Missing device board platform")
    results = []
    progress = root / "out/external-build-progress.json"
    if args.resume:
        results = json.loads(progress.read_text())
        if (not isinstance(results, list) or len(results) > len(targets)
                or any(not isinstance(entry, dict)
                       or entry.get("target") != targets[index]
                       or entry.get("exit_code") != 0
                       for index, entry in enumerate(results))):
            raise ValueError("Resume requires a successful prefix of the pinned module target order.")
        print(f"Resuming after {len(results)}/{len(targets)} successful targets", flush=True)
    for target in targets[len(results):]:
        name, _, method = target.partition(":")
        common = [
            f"O={output}", "ARCH=arm64", "LLVM=1", "LLVM_IAS=1",
            f"TARGET_BOARD_PLATFORM={board_platform.group(1)}", f"-j{args.jobs}",
        ]
        if method == "kbuild":
            command = ["make", "-C", str(source), f"M=../modules-build/{name}", *common, "modules"]
        else:
            command = [
                "make", "-C", str(exported / name), f"M=../modules-build/{name}",
                f"KERNEL_SRC={source}", f"OUT_DIR={output}", *common,
            ]
        log = root / "out" / ("external-" + name.replace("/", "_") + ".log")
        print(f"Building {target}", flush=True)
        with log.open("a" if args.resume else "w") as stream:
            result = subprocess.run(command, env=environment, stdout=stream, stderr=subprocess.STDOUT)
        results.append({"target": target, "exit_code": result.returncode, "log": str(log)})
        progress.write_text(json.dumps(results, indent=2) + "\n")
        if result.returncode:
            print(log.read_text(errors="replace")[-5000:], file=sys.stderr)
            return result.returncode
    print(f"All {len(targets)} external module targets built")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"External module build: {error}", file=sys.stderr)
        sys.exit(1)
