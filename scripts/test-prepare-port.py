import importlib.util
from pathlib import Path
import struct
import tempfile
import unittest
import subprocess
import sys
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "prepare_port", Path(__file__).resolve().parents[1] / "os/oneplus12/prepare-port.py"
)
port = importlib.util.module_from_spec(spec)
spec.loader.exec_module(port)


class PreparationTests(unittest.TestCase):
    def test_unavailable_or_unbooted_targets_are_rejected(self):
        with patch.object(port, "adb_read", return_value="offline"):
            with self.assertRaisesRegex(ValueError, "authorized"):
                port.device_inventory("adb")
        properties = dict(zip(port.PROPERTIES,
                              ["CPH2583", "pineapple", "lineage", "0", "_b",
                               "22877", "", ""]))
        def read(adb, *args):
            return "device" if args == ("get-state",) else properties[args[2]]
        with patch.object(port, "adb_read", side_effect=read):
            with self.assertRaisesRegex(ValueError, "completed boot"):
                port.device_inventory("adb")

    def test_missing_adb_is_an_explicit_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run(
                [sys.executable, str(Path(port.__file__)), "--adb",
                 str(Path(directory) / "missing-adb")],
                capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("Port preparation failed:", result.stderr)
            self.assertEqual(result.stdout, "")

    def test_inventory_only_uses_read_commands_and_filters_battery_dump(self):
        properties = dict(zip(port.PROPERTIES,
                              ["CPH2583", "pineapple", "lineage", "1", "_b",
                               "22877", "unlocked", "0"]))
        calls = []

        def read(adb, *args):
            calls.append(args)
            if args == ("get-state",):
                return "device"
            if args[:2] == ("shell", "getprop"):
                return properties[args[2]]
            if args == ("shell", "dumpsys", "battery"):
                return "level: 80\nUSB powered: true\nunrelated: excluded"
            return "aarch64" if args[-1] == "-m" else "6.1.177"

        with patch.object(port, "adb_read", side_effect=read):
            result = port.device_inventory("adb")
        self.assertEqual(result["battery"], ["level: 80", "USB powered: true"])
        self.assertTrue(all(call == ("get-state",) or call[1] in
                            ("getprop", "uname", "dumpsys") for call in calls))
        properties["ro.boot.flash.locked"] = ""
        with patch.object(port, "adb_read", side_effect=read):
            result = port.device_inventory("adb")
        self.assertIsNone(result["properties"]["ro.boot.flash.locked"])
        self.assertTrue(result["warnings"])
        properties["ro.product.model"] = "other"
        with patch.object(port, "adb_read", side_effect=read):
            with self.assertRaisesRegex(ValueError, "CPH2583"):
                port.device_inventory("adb")

    def test_artifact_architecture_and_tree_size_validation(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "artifact"
            header = bytearray(64)
            header[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", header, 18, 183)
            path.write_bytes(header)
            self.assertEqual(port.artifact(path, "elf")["bytes"], 64)
            struct.pack_into("<H", header, 18, 62)
            path.write_bytes(header)
            with self.assertRaisesRegex(ValueError, "ARM64"):
                port.artifact(path, "elf")
            path.write_bytes(struct.pack(">II", 0xD00DFEED, 40) + bytes(32))
            self.assertEqual(len(port.artifact(path, "dt")["sha256"]), 64)
            path.write_bytes(path.read_bytes() + b"x")
            with self.assertRaisesRegex(ValueError, "size mismatch"):
                port.artifact(path, "dt")


if __name__ == "__main__":
    unittest.main()
