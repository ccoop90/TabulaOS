import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "native_kernel",
    Path(__file__).resolve().parents[1] / "os/oneplus12/build-native-kernel.py",
)
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class NativeKernelTests(unittest.TestCase):
    def test_config_values_preserve_quoted_compiler_and_equals(self):
        self.assertEqual(builder.config_values(
            '# CONFIG_TEST is not set\nCONFIG_CC_VERSION_TEXT="clang a=b"\nCONFIG_MODULES=y\n'
        ), {"CONFIG_CC_VERSION_TEXT": '"clang a=b"', "CONFIG_MODULES": "y"})

    def test_rejects_wrong_reference_before_creating_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reference = root / "reference"
            reference.mkdir()
            (reference / "installed-kernel.config").write_text("CONFIG_MODULES=y\n")
            output = root / "output"
            with patch.object(builder.modules, "native_environment", return_value=({}, "clang")), \
                    patch.object(builder.sys, "argv", ["build", str(root), str(output)]):
                self.assertEqual(builder.main(), 1)
                self.assertFalse(output.exists())

    def test_requires_completed_native_compiler_before_creating_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "output"
            with patch.object(builder.modules, "native_environment",
                              side_effect=ValueError("Native compiler not ready")), \
                    patch.object(builder.sys, "argv",
                                 ["build", str(root), str(output), "--jobs", "8"]):
                self.assertEqual(builder.main(), 1)
                self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
