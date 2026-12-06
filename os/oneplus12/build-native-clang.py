"""Build the manifest-pinned Android LLVM source natively; not an official prebuilt."""

import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import platform
import subprocess
import sys
import xml.etree.ElementTree as ET

LLVM_REVISION = "5e96669f06077099aa41290cdb4c5e6fa0f59349"
LLVM_URL = "https://android.googlesource.com/toolchain/llvm-project"
spec = importlib.util.spec_from_file_location(
    "fetch_sources", Path(__file__).with_name("fetch-sources.py")
)
fetcher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetcher)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    parser.add_argument("--jobs", type=int, default=2)
    args = parser.parse_args()
    try:
        if platform.system() != "Linux" or platform.machine() != "aarch64":
            raise ValueError("This compiler must be built on ARM64 Linux.")
        if not 1 <= args.jobs <= 18:
            raise ValueError("Use 1-18 build jobs and provision sufficient ARM VM memory.")
        root = args.build_root.resolve(strict=True)
        manifest = root / "toolchains/reference/compiler-manifest.xml"
        projects = ET.parse(manifest).findall("project")
        revisions = {
            project.get("name"): project.get("revision") for project in projects
        }
        if revisions.get("toolchain/llvm-project") != LLVM_REVISION:
            raise ValueError("Compiler manifest does not match the selected Android LLVM source.")
        source = root / "toolchains/llvm-project"
        fetcher.fetch(source, LLVM_URL, LLVM_REVISION)
        build = root / "toolchains/llvm-native-build"
        install = root / "toolchains/clang-native"
        build.mkdir(parents=True, exist_ok=True)
        provenance = {
            "revision": LLVM_REVISION, "url": LLVM_URL, "host": "aarch64",
            "manifest_sha256": hashlib.sha256(manifest.read_bytes()).hexdigest(),
            "official_prebuilt_equivalent": False,
        }
        marker = build / "source-provenance.json"
        if marker.exists() and json.loads(marker.read_text()) != provenance:
            raise ValueError("Existing compiler build has different provenance.")
        marker.write_text(json.dumps(provenance, indent=2) + "\n")
        (install / "build-provenance.json").unlink(missing_ok=True)
        commands = [
            ["cmake", "-S", str(source / "llvm"), "-B", str(build), "-G", "Ninja",
             "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_C_COMPILER=clang",
             "-DCMAKE_CXX_COMPILER=clang++", "-DLLVM_USE_LINKER=lld",
             "-DLLVM_ENABLE_PROJECTS=clang;lld", "-DLLVM_TARGETS_TO_BUILD=AArch64;ARM",
             "-DLLVM_INCLUDE_TESTS=OFF", "-DLLVM_INCLUDE_BENCHMARKS=OFF",
             "-DLLVM_INCLUDE_EXAMPLES=OFF", "-DLLVM_ENABLE_ASSERTIONS=OFF",
             "-DLLVM_PARALLEL_LINK_JOBS=1", f"-DCMAKE_INSTALL_PREFIX={install}"],
            ["cmake", "--build", str(build), "--parallel", str(args.jobs)],
            ["cmake", "--install", str(build)],
        ]
        for index, command in enumerate(commands):
            log = build / f"stage-{index}.log"
            print(f"Compiler stage {index}: {log}", flush=True)
            with log.open("w") as stream:
                subprocess.run(command, check=True, stdout=stream,
                               stderr=subprocess.STDOUT)
        clang = install / "bin/clang"
        version = subprocess.check_output([str(clang), "--version"], text=True)
        if "clang version 21." not in version or "aarch64" not in version:
            raise ValueError(f"Unexpected native compiler identity: {version}")
        probe = build / "native-probe.o"
        subprocess.run([str(clang), "-x", "c", "-c", "-", "-o", str(probe)],
                       input="int probe(void) { return 0; }\n", text=True, check=True)
        header = subprocess.check_output(["readelf", "-h", str(probe)], text=True)
        if "AArch64" not in header:
            raise ValueError("Compiler produced a non-AArch64 object.")
        probe.unlink()
        compat_probe = build / "compat-vdso-probe.o"
        subprocess.run(
            [str(clang), "--target=arm-linux-gnueabi", "-march=armv8-a", "-mthumb",
             "-x", "c", "-c", "-", "-o", str(compat_probe)],
            input="int probe(void) { return 0; }\n", text=True, check=True,
        )
        header = subprocess.check_output(["readelf", "-h", str(compat_probe)], text=True)
        if "Machine:                           ARM\n" not in header:
            raise ValueError("Compiler cannot produce the reference kernel's ARM compat VDSO.")
        compat_probe.unlink()
        provenance["compiler_version"] = version.strip()
        provenance["compat_vdso_probe_passed"] = True
        provenance["kernel_abi_validated"] = False
        (install / "build-provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
        print("Native Android-source compiler built; kernel ABI still requires validation.")
    except (OSError, ValueError, ET.ParseError, subprocess.SubprocessError) as error:
        print(f"Native compiler build failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
