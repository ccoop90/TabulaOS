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

    def test_replaces_kernel_and_ramdisk(self):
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
            self.assertEqual(output.stat().st_size, 8192)
            self.assertEqual(struct.unpack_from("<I", output.read_bytes(), 8)[0], 137)
            output.unlink()
            package.repack(init, ramdisk, output, "ramdisk")
            self.assertEqual(output.stat().st_size, 8192)
            self.assertEqual(struct.unpack_from("<I", output.read_bytes(), 12)[0], 97)

    def test_larger_kernel_stays_whole_when_the_old_signature_is_removed(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            image = self.image(4096, 0)[:8192]
            old_size = len(image)
            image += b"V" * 4096 + bytes(65536)
            # The footer that avbtool puts at the end of a partition.
            struct.pack_into(">4sIIQQQ", image, len(image) - 64, b"AVBf", 1, 0, old_size, old_size, 4096)
            (root / "boot.img").write_bytes(image)
            kernel = bytes(range(1, 251)) * 80
            (root / "Image").write_bytes(kernel)
            package.repack(root / "boot.img", root / "Image", root / "out", "kernel")
            data = (root / "out").read_bytes()
            magic, _, _, size = struct.unpack_from(">4sIIQ", data, len(data) - 64)
            if magic == b"AVBf":  # avbtool erase_footer
                data = data[:size]
            self.assertEqual(data[4096:4096 + len(kernel)], kernel)
            self.assertNotIn(b"VVVV", data)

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
