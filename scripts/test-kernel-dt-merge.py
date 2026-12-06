import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "kernel_dt_merge",
    Path(__file__).resolve().parents[1] / "os/oneplus12/merge-kernel-dt.py",
)
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class Tree:
    def __init__(self, filename, compatible=True):
        self.filename = filename
        self.compatible = compatible

    def __gt__(self, other):
        return self.compatible


class KernelDtMergeTests(unittest.TestCase):
    def test_stages_authoritative_layout_without_moving_originals(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            vendor, base, techpack = (root / name for name in ("vendor", "base", "techpack"))
            files = ("qcom/pineapple.dtb", "oplus/waffle.dtbo", "qcom/camera/waffle.dtbo")
            for name in files:
                blob = vendor / name
                blob.parent.mkdir(parents=True, exist_ok=True)
                blob.write_bytes(name.encode())
            self.assertEqual(builder.stage_inputs(vendor, base, techpack), 3)
            for name in files:
                original = vendor / name
                target = base / original.name if len(Path(name).parts) == 2 else techpack / name
                self.assertEqual(original.read_bytes(), target.read_bytes())

    def test_rejects_empty_inputs_and_duplicate_base_names(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            vendor, base, techpack = (root / name for name in ("vendor", "base", "techpack"))
            vendor.mkdir()
            self.assertRaises(ValueError, builder.stage_inputs, vendor, base, techpack)
            for name in ("qcom/tree.dtb", "oplus/tree.dtb"):
                blob = vendor / name
                blob.parent.mkdir()
                blob.touch()
            self.assertRaises(ValueError, builder.stage_inputs, vendor, base, techpack)

    def test_overlay_failures_propagate(self):
        trees = [Tree("base.dtb"), Tree("board.dtbo")]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(builder.subprocess, "run",
                              side_effect=subprocess.CalledProcessError(1, "ufdt_apply_overlay")):
                self.assertRaises(subprocess.CalledProcessError, builder.validate_overlays,
                                  trees, root, root / "checks.log")
            with patch.object(builder.subprocess, "run") as run:
                self.assertEqual(builder.validate_overlays(trees, root, root / "checks.log"), 1)
                self.assertTrue(run.call_args.kwargs["check"])

    def test_rejects_zero_compatible_pairs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.assertRaises(ValueError, builder.validate_overlays,
                              [Tree("base.dtb"), Tree("board.dtbo", False)],
                              root, root / "checks.log")


if __name__ == "__main__":
    unittest.main()
