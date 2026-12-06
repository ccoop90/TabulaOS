"""Compare FDT properties without pretending byte differences establish hardware safety."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys

PHANDLE_LISTS = {
    "interrupt-parent", "remote-endpoint", "memory-region", "parent-node",
    "actuator-src", "eeprom-src", "ois-src", "led-flash-src", "asoc-codec",
    "connectors", "pll_codes_region", "pxlw,iris-lightup-config",
    "oplus,dsi-panel-primary", "qcom,display-panels", "qcom,dsi-ctrl",
    "qcom,dsi-default-panel", "qcom,dsi-phy", "qcom,ext-disp", "qcom,iommu-group",
    "qcom,iris-supply-entries", "qcom,lpass-cdc-handle", "qcom,mdp",
    "qcom,msm_audio_ssr_devs", "qcom,panel-sec-supply-entries", "qcom,panel-supply-entries",
}
PHANDLE_ARRAYS = {"clocks": "#clock-cells", "mboxes": "#mbox-cells"}


def cells(value):
    if len(value) % 4:
        raise ValueError("Phandle property is not a cell array.")
    return struct.unpack(f">{len(value) // 4}I", value)


def phandle_index(tree):
    result = {}
    for path, properties in tree.items():
        handles = [cells(properties[name]) for name in ("phandle", "linux,phandle")
                   if name in properties]
        if not handles:
            continue
        if any(len(handle) != 1 or handle[0] in (0, 0xFFFFFFFF) for handle in handles):
            raise ValueError(f"Invalid phandle definition: {path}")
        if any(handle != handles[0] for handle in handles):
            raise ValueError(f"Conflicting phandle definitions: {path}")
        handle = handles[0][0]
        if handle in result:
            raise ValueError(f"Duplicate phandle: {handle}")
        result[handle] = path
    return result


def normalized_reference(tree, index, name, value):
    data = cells(value)
    result = []
    position = 0
    while position < len(data):
        handle = data[position]
        if handle not in index:
            raise ValueError(f"Unresolved phandle: {handle}")
        path = index[handle]
        position += 1
        arguments = 0
        if name in PHANDLE_ARRAYS:
            count = tree[path].get(PHANDLE_ARRAYS[name])
            if count is None or len(count) != 4:
                raise ValueError(f"Missing provider cell count: {path}")
            arguments = cells(count)[0]
        if position + arguments > len(data):
            raise ValueError("Truncated provider arguments.")
        result.append((path, data[position:position + arguments]))
        position += arguments
    return result


def review_phandle_differences(reference, candidate, differences):
    indexes = phandle_index(reference), phandle_index(candidate)
    explained, unresolved = [], []
    for difference in differences:
        path, name = difference["node"], difference["property"]
        left, right = reference.get(path, {}).get(name), candidate.get(path, {}).get(name)
        supported = (name in PHANDLE_LISTS or name in PHANDLE_ARRAYS
                     or name in ("phandle", "linux,phandle")
                     or (name.startswith("pinctrl-") and name[8:].isdigit()))
        if not supported or left is None or right is None:
            unresolved.append({"node": path, "property": name, "reason": "Not a supported paired phandle property."})
            continue
        try:
            normalized = [
                normalized_reference(tree, index, name, value)
                for tree, index, value in ((reference, indexes[0], left),
                                           (candidate, indexes[1], right))
            ]
        except ValueError as error:
            unresolved.append({"node": path, "property": name, "reason": str(error)})
            continue
        if normalized[0] == normalized[1]:
            explained.append({"node": path, "property": name})
        else:
            unresolved.append({"node": path, "property": name, "reason": "Targets or provider arguments differ."})
    return {
        "renumbered_phandle_properties": explained,
        "unresolved_differences": unresolved,
        "scope": "Reviews raw differences only, using explicit property types and provider argument "
                 "counts. Unchanged properties and unsupported bindings are not semantically validated.",
    }


def read_tree(data):
    if len(data) < 40:
        raise ValueError("Truncated FDT header.")
    header = struct.unpack_from(">10I", data)
    magic, total, structure, strings, _, version, _, _, strings_size, structure_size = header
    if magic != 0xD00DFEED or total != len(data) or version < 17:
        raise ValueError("Expected a complete version-17-or-later FDT.")
    if (structure < 40 or strings < 40 or structure + structure_size > total
            or strings + strings_size > total):
        raise ValueError("FDT blocks are outside the supplied data.")
    names = data[strings:strings + strings_size]
    position = structure
    end = structure + structure_size
    stack = []
    nodes = {}

    def word():
        nonlocal position
        if position + 4 > end:
            raise ValueError("Truncated FDT structure.")
        value = struct.unpack_from(">I", data, position)[0]
        position += 4
        return value

    while position < end:
        token = word()
        if token == 1:
            terminator = data.find(b"\0", position, end)
            if terminator < 0:
                raise ValueError("Unterminated FDT node.")
            name = data[position:terminator].decode("ascii")
            position = (terminator + 4) & ~3
            if not stack and name:
                raise ValueError("FDT root must have an empty name.")
            stack.append(name)
            path = "/" + "/".join(stack[1:])
            if path in nodes:
                raise ValueError(f"Duplicate FDT node: {path}")
            nodes[path] = {}
        elif token == 2:
            if not stack:
                raise ValueError("Unbalanced FDT end-node.")
            stack.pop()
        elif token == 3:
            length, name_offset = word(), word()
            if not stack or position + length > end or name_offset >= len(names):
                raise ValueError("Invalid FDT property bounds.")
            terminator = names.find(b"\0", name_offset)
            if terminator < 0:
                raise ValueError("Unterminated FDT property name.")
            name = names[name_offset:terminator].decode("ascii")
            path = "/" + "/".join(stack[1:])
            if name in nodes[path]:
                raise ValueError(f"Duplicate FDT property: {path}:{name}")
            nodes[path][name] = data[position:position + length]
            position = (position + length + 3) & ~3
        elif token == 4:
            continue
        elif token == 9:
            if stack or "/" not in nodes:
                raise ValueError("Incomplete FDT node tree.")
            return nodes
        else:
            raise ValueError(f"Unknown FDT structure token: {token}")
    raise ValueError("FDT end token is missing.")


def describe(value):
    return {"bytes": len(value), "sha256": hashlib.sha256(value).hexdigest(),
            "preview_hex": value[:32].hex()}


def compare(reference, candidate):
    differences = []
    for path in sorted(reference.keys() | candidate.keys()):
        left, right = reference.get(path, {}), candidate.get(path, {})
        for name in sorted(left.keys() | right.keys()):
            if left.get(name) != right.get(name):
                differences.append({
                    "node": path, "property": name,
                    "reference": describe(left[name]) if name in left else None,
                    "candidate": describe(right[name]) if name in right else None,
                })
    return {
        "reference_nodes": len(reference), "candidate_nodes": len(candidate),
        "only_reference_nodes": sorted(reference.keys() - candidate.keys()),
        "only_candidate_nodes": sorted(candidate.keys() - reference.keys()),
        "different_properties": differences,
        "byte_properties_equal": reference == candidate,
        "hardware_validated": False,
        "warning": "Phandle numbers are not normalized. Raw differences require semantic review; "
                   "equal properties do not establish safe handset operation.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--review-phandles", action="store_true",
                        help="Classify raw differences in supported, fully applied phandle properties.")
    args = parser.parse_args()
    try:
        reference = read_tree(args.reference.read_bytes())
        candidate = read_tree(args.candidate.read_bytes())
        report = compare(reference, candidate)
        if args.review_phandles:
            report["phandle_review"] = review_phandle_differences(
                reference, candidate, report["different_properties"]
            )
        with args.output.open("x", encoding="utf-8") as stream:
            json.dump(report, stream, indent=2)
            stream.write("\n")
        print(f"Compared {report['reference_nodes']} reference / "
              f"{report['candidate_nodes']} candidate nodes; "
              f"{len(report['different_properties'])} raw property differences.")
    except (OSError, ValueError, UnicodeError, struct.error) as error:
        print(f"Device-tree comparison failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
