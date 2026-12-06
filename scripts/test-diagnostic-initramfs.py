import gzip
import hashlib
from pathlib import Path
import platform
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
BUILDER = ROOT / "os/oneplus12/build-diagnostic-initramfs.sh"


@unittest.skipUnless(
    platform.system() == "Linux" and platform.machine() == "aarch64",
    "diagnostic initramfs builder requires ARM64 Linux",
)
class DiagnosticInitramfsTests(unittest.TestCase):
    def test_default_and_legacy_lz4_archives(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, options in (("default", []), ("lz4", ["--legacy-lz4"])):
                with self.subTest(name=name):
                    output = root / name
                    subprocess.run(
                        ["sh", str(BUILDER), str(output), *options],
                        check=True, capture_output=True, text=True,
                    )
                    archive = (output / "initramfs.cpio").read_bytes()
                    self.assertEqual(gzip.decompress(
                        (output / "initramfs.cpio.gz").read_bytes()), archive)
                    compressed = output / "initramfs.cpio.lz4"
                    if options:
                        self.assertEqual(compressed.read_bytes()[:4], bytes.fromhex("02214c18"))
                        decoded = subprocess.run(
                            ["lz4", "-d", "-c", str(compressed)],
                            check=True, capture_output=True,
                        ).stdout
                        self.assertEqual(decoded, archive)
                        self.assertFalse((output / "initramfs.roundtrip.cpio").exists())
                    else:
                        self.assertFalse(compressed.exists())
                    lines = (output / "SHA256SUMS").read_text().splitlines()
                    expected = {"root/init", "initramfs.cpio", "initramfs.cpio.gz"}
                    if options:
                        expected.add("initramfs.cpio.lz4")
                    recorded = {}
                    for line in lines:
                        digest, path = line.split("  ", 1)
                        recorded[path] = digest
                    self.assertEqual(set(recorded), expected)
                    for path, digest in recorded.items():
                        self.assertEqual(hashlib.sha256((output / path).read_bytes()).hexdigest(),
                                         digest)

    def test_invalid_option_does_not_create_output(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            result = subprocess.run(
                ["sh", str(BUILDER), str(output), "--unknown"],
                capture_output=True, text=True,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("unknown option", result.stderr)
            self.assertFalse(output.exists())

    def test_empty_output_is_rejected(self):
        result = subprocess.run(
            ["sh", str(BUILDER), ""], capture_output=True, text=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("output directory must not be empty", result.stderr)


if __name__ == "__main__":
    unittest.main()
