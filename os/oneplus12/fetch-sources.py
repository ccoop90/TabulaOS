"""Restore manifest-pinned port sources on ARM64 Linux without touching the phone."""

import argparse
import importlib.util
import json
from pathlib import Path
import platform
import subprocess
import sys

spec = importlib.util.spec_from_file_location(
    "prepare_port", Path(__file__).with_name("prepare-port.py")
)
port = importlib.util.module_from_spec(spec)
spec.loader.exec_module(port)
SOURCE_NAMES = {
    "android_kernel_oneplus_sm8650": "kernel",
    "android_kernel_oneplus_sm8650-devicetrees": "devicetrees",
    "android_kernel_oneplus_sm8650-modules": "modules",
    "android_device_oneplus_sm8650-common": "common",
    "android_device_oneplus_waffle": "waffle",
}


def git(path, *args):
    return subprocess.run(
        ["git", "-C", str(path), *args], check=True,
        stdout=subprocess.PIPE, text=True,
    ).stdout.strip()


def fetch(path, url, revision):
    path.mkdir(parents=True, exist_ok=True)
    if not (path / ".git").exists():
        if any(path.iterdir()):
            raise ValueError(f"Refusing nonempty non-Git source directory: {path}")
        git(path, "init")
        git(path, "remote", "add", "origin", url)
    if git(path, "remote", "get-url", "origin") != url:
        raise ValueError(f"Unexpected source remote: {path}")
    if git(path, "status", "--porcelain"):
        raise ValueError(f"Refusing modified worktree: {path}")
    head = subprocess.run(
        ["git", "-C", str(path), "rev-parse", "--verify", "HEAD"],
        capture_output=True, text=True,
    )
    if head.returncode == 0 and head.stdout.strip() != revision:
        raise ValueError(f"Existing revision differs; use a new build root: {path}")
    if head.returncode != 0:
        git(path, "fetch", "--depth=1", "origin", revision)
        git(path, "checkout", "--detach", revision)
    if git(path, "rev-parse", "HEAD") != revision or git(path, "status", "--porcelain"):
        raise ValueError(f"Source verification failed: {path}")
    git(path, "fsck", "--connectivity-only")
    return {"revision": revision, "url": url, "clean": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build_root", type=Path)
    args = parser.parse_args()
    try:
        if platform.system() != "Linux" or platform.machine() != "aarch64":
            raise ValueError("Use the ARM64 Linux build environment.")
        root = args.build_root.resolve()
        sources = root / "sources"
        results = {}
        for repo, revision in port.SOURCE_REVISIONS.items():
            name = SOURCE_NAMES[repo]
            print(f"Restoring {name} at {revision}", flush=True)
            results[name] = fetch(
                sources / name, f"https://github.com/LineageOS/{repo}.git", revision
            )
            (root / "source-progress.json").write_text(
                json.dumps(results, indent=2) + "\n", encoding="utf-8"
            )
        for alias, target in (
            ("sm8650-modules", "modules"), ("sm8650-devicetrees", "devicetrees")
        ):
            path = sources / alias
            if not path.exists() and not path.is_symlink():
                path.symlink_to(target, target_is_directory=True)
            if path.resolve() != (sources / target).resolve():
                raise ValueError(f"Unexpected kernel sibling alias: {path}")
        print("Pinned sources restored; compiler ABI, DT merge and handset boot remain unverified.")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Source restoration failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
