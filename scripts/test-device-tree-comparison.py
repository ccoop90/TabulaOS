import importlib.util
from pathlib import Path
import struct
import unittest

spec = importlib.util.spec_from_file_location(
    "dt_compare", Path(__file__).resolve().parents[1] / "os/oneplus12/compare-device-trees.py"
)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def fixture(value=b"test"):
    structure = struct.pack(">I", 1) + bytes(4)
    structure += struct.pack(">III", 3, len(value), 0) + value
    structure += bytes((-len(value)) % 4) + struct.pack(">II", 2, 9)
    names = b"model\0"
    offset = 56
    return (struct.pack(">10I", 0xD00DFEED, offset + len(structure) + len(names),
                        offset, offset + len(structure), 40, 17, 16, 0,
                        len(names), len(structure))
            + bytes(16) + structure + names)


class DeviceTreeTests(unittest.TestCase):
    def test_phandle_review_preserves_provider_arguments_and_unknown_literals(self):
        def tree(handle, argument, literal):
            return {
                "/": {"clocks": struct.pack(">II", handle, argument),
                      "literal": struct.pack(">I", literal)},
                "/provider": {"phandle": struct.pack(">I", handle),
                              "#clock-cells": struct.pack(">I", 1)},
            }
        reference, candidate = tree(4, 4, 4), tree(9, 4, 9)
        report = module.review_phandle_differences(
            reference, candidate, module.compare(reference, candidate)["different_properties"]
        )
        self.assertEqual(len(report["renumbered_phandle_properties"]), 2)
        self.assertEqual(report["unresolved_differences"][0]["property"], "literal")
        candidate = tree(9, 9, 4)
        report = module.review_phandle_differences(
            reference, candidate, module.compare(reference, candidate)["different_properties"]
        )
        self.assertEqual(report["unresolved_differences"][0]["property"], "clocks")

    def test_phandle_review_rejects_bad_definitions_and_truncated_arguments(self):
        with self.assertRaises(ValueError):
            module.phandle_index({"/a": {"phandle": struct.pack(">I", 2)},
                                  "/b": {"phandle": struct.pack(">I", 2)}})
        tree = {"/provider": {"phandle": struct.pack(">I", 2),
                             "#mbox-cells": struct.pack(">I", 2)}}
        index = module.phandle_index(tree)
        with self.assertRaises(ValueError):
            module.normalized_reference(tree, index, "mboxes", struct.pack(">II", 2, 1))
        with self.assertRaises(ValueError):
            module.normalized_reference(tree, index, "interrupt-parent", struct.pack(">I", 3))

    def test_reads_and_compares_properties(self):
        reference = module.read_tree(fixture())
        self.assertEqual(reference, {"/": {"model": b"test"}})
        self.assertTrue(module.compare(reference, reference)["byte_properties_equal"])
        report = module.compare(reference, module.read_tree(fixture(b"other")))
        self.assertEqual(len(report["different_properties"]), 1)
        self.assertFalse(report["hardware_validated"])

    def test_rejects_truncated_header_and_wrong_size(self):
        for data in (b"", fixture()[:-1], bytes(40)):
            with self.assertRaises(ValueError):
                module.read_tree(data)

    def test_rejects_out_of_bounds_property_and_bad_token(self):
        data = bytearray(fixture())
        struct.pack_into(">I", data, 68, 10000)
        with self.assertRaisesRegex(ValueError, "property bounds"):
            module.read_tree(data)
        data = bytearray(fixture())
        struct.pack_into(">I", data, 56, 999)
        with self.assertRaisesRegex(ValueError, "token"):
            module.read_tree(data)


if __name__ == "__main__":
    unittest.main()
