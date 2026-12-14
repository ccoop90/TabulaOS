import gzip
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
BUILDER = ROOT / "os/oneplus12/build-diagnostic-initramfs.sh"


@unittest.skipUnless(
    platform.system() == "Linux" and platform.machine() in ("aarch64", "x86_64"),
    "diagnostic initramfs builder requires ARM64 or x86_64 Linux",
)
class DiagnosticInitramfsTests(unittest.TestCase):
    def check_archive(self, options):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "output"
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

    def test_default_archive(self):
        self.check_archive([])

    @unittest.skipUnless(shutil.which("lz4"), "legacy LZ4 validation requires lz4")
    def test_legacy_lz4_archive(self):
        self.check_archive(["--legacy-lz4"])

    @unittest.skipUnless(platform.machine() == "x86_64", "requires an x86_64 native compiler")
    def test_native_x86_compiler_output_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            result = subprocess.run(
                ["sh", str(BUILDER), str(Path(directory) / "output")],
                env=dict(os.environ, CC="cc"), capture_output=True, text=True,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("AArch64", result.stderr)
            self.assertFalse((Path(directory) / "output/initramfs.cpio").exists())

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
