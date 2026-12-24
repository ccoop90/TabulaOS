import importlib.util
from pathlib import Path
import struct
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "package_boot", HERE.parents[0] / "os/oneplus12/package-boot-candidate.py"
)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class BootCandidateTest(unittest.TestCase):
    def image(self, kernel_size, ramdisk_size):
        data = bytearray(1584 + 8192)
        data[:8] = package.ANDROID_MAGIC
        struct.pack_into("<I", data, 8, kernel_size)
        struct.pack_into("<I", data, 12, ramdisk_size)
        struct.pack_into("<I", data, 20, 1584)
        struct.pack_into("<I", data, 40, 4)
        if kernel_size:
            data[4096:4096 + kernel_size] = b"K" * kernel_size
        if ramdisk_size:
            data[4096:4096 + ramdisk_size] = b"R" * ramdisk_size
        return data

    def test_replaces_kernel_and_ramdisk_without_changing_partition_size(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            boot = root / "boot.img"
            init = root / "init_boot.img"
            kernel = root / "Image"
            ramdisk = root / "initramfs"
            output = root / "candidate"
            boot.write_bytes(self.image(100, 0))
            init.write_bytes(self.image(0, 100))
            kernel.write_bytes(b"K" * 137)
            ramdisk.write_bytes(b"R" * 97)
            package.repack(boot, kernel, output, "kernel")
            self.assertEqual(output.stat().st_size, boot.stat().st_size)
            self.assertEqual(struct.unpack_from("<I", output.read_bytes(), 8)[0], 137)
            output.unlink()
            package.repack(init, ramdisk, output, "ramdisk")
            self.assertEqual(output.stat().st_size, init.stat().st_size)
            self.assertEqual(struct.unpack_from("<I", output.read_bytes(), 12)[0], 97)

    def test_rejects_non_v4_and_oversize_payloads(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            boot = root / "boot.img"
            payload = root / "payload"
            boot.write_bytes(self.image(100, 0))
            payload.write_bytes(b"K" * 9000)
            with self.assertRaises(ValueError):
                package.repack(boot, payload, root / "out", "kernel")


if __name__ == "__main__":
    unittest.main()
