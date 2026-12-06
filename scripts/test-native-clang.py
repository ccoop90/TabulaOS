import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "native_clang",
    Path(__file__).resolve().parents[1] / "os/oneplus12/build-native-clang.py",
)
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class NativeClangTests(unittest.TestCase):
    def run_build(self, compat_available):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reference = root / "toolchains/reference"
            reference.mkdir(parents=True)
            (reference / "compiler-manifest.xml").write_text(
                f'<manifest><project name="toolchain/llvm-project" '
                f'revision="{builder.LLVM_REVISION}"/></manifest>'
            )
            install = root / "toolchains/clang-native"
            install.mkdir()
            marker = install / "build-provenance.json"
            marker.write_text('{"stale": true}')

            def run(command, **kwargs):
                if "-o" in command:
                    output = Path(command[command.index("-o") + 1])
                    if "--target=arm-linux-gnueabi" in command and not compat_available:
                        raise subprocess.CalledProcessError(1, command)
                    output.touch()

            def check_output(command, **kwargs):
                if "--version" in command:
                    return "clang version 21.0.0git\nTarget: aarch64-unknown-linux-gnu\n"
                machine = "ARM" if "compat-vdso" in command[-1] else "AArch64"
                return f"  Machine:                           {machine}\n"

            with patch.object(builder.platform, "system", return_value="Linux"), \
                    patch.object(builder.platform, "machine", return_value="aarch64"), \
                    patch.object(builder.fetcher, "fetch"), \
                    patch.object(builder.subprocess, "run", side_effect=run), \
                    patch.object(builder.subprocess, "check_output", side_effect=check_output), \
                    patch.object(builder.sys, "argv", ["build", str(root), "--jobs", "18"]):
                result = builder.main()
            return result, json.loads(marker.read_text()) if marker.exists() else None

    def test_missing_compat_backend_invalidates_completed_provenance(self):
        result, provenance = self.run_build(False)
        self.assertEqual(result, 1)
        self.assertIsNone(provenance)

    def test_completed_compiler_requires_both_object_probes(self):
        result, provenance = self.run_build(True)
        self.assertEqual(result, 0)
        self.assertTrue(provenance["compat_vdso_probe_passed"])
        self.assertFalse(provenance["kernel_abi_validated"])


if __name__ == "__main__":
    unittest.main()
