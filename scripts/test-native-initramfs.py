import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

BUILDER = Path(__file__).resolve().parents[1] / "os/oneplus12/build-native-initramfs.sh"


@unittest.skipUnless(all(map(shutil.which, ("cpio", "lz4", "file"))), "requires cpio, lz4 and file")
class NativeInitramfsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.output = self.folder / "output"
        self.program("test-gcc", 'while [ "$1" != -o ]; do shift; done; echo program > "$2"')

    def program(self, name, body):
        path = self.folder / name
        path.write_text(f"#!/bin/sh\n{body}\n")
        path.chmod(0o755)

    def build(self):
        environment = {**os.environ, "CROSS_COMPILE": f"{self.folder}/test-",
                       "PATH": f"{self.folder}:{os.environ['PATH']}"}
        for name in ("FIRMWARE_DIR", "MODULES_OUT"):
            environment.pop(name, None)
        return subprocess.run(["sh", BUILDER, self.output], capture_output=True, text=True,
                              env=environment)

    def test_image_holds_the_programs(self):
        result = self.build()
        self.assertEqual(result.returncode, 0, result.stderr)
        archive = subprocess.run(["lz4", "-dc", self.output / "initramfs.cpio.lz4"],
                                 capture_output=True, check=True).stdout
        names = subprocess.run(["cpio", "-t", "--quiet"], input=archive, capture_output=True,
                               check=True).stdout.decode().split()
        self.assertLessEqual({"init", "sbin/tabula-splash", "dev", "proc", "sys", "newroot"}, set(names))
        self.assertEqual(sorted(path.name for path in self.output.iterdir()),
                         ["SHA256SUMS", "initramfs.cpio.lz4", "root"])

    def test_error_while_packing_is_noticed(self):
        self.program("cpio", "echo half an archive; exit 2")
        self.assertNotEqual(self.build().returncode, 0)
        self.assertFalse((self.output / "initramfs.cpio.lz4").exists())
        self.assertFalse((self.output / "SHA256SUMS").exists())


if __name__ == "__main__":
    unittest.main()
