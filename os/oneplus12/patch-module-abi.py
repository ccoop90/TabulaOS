#!/usr/bin/env python3
"""Patch selected exported symbol CRCs in an AArch64 kernel module."""

import argparse
from pathlib import Path
import struct


def section_headers(data):
    if data[:4] != b"\x7fELF" or data[4:6] != b"\x02\x01":
        raise ValueError("Expected an ELF64 little-endian module")
    table_offset = struct.unpack_from("<Q", data, 0x28)[0]
    entry_size, entry_count, string_index = struct.unpack_from("<HHH", data, 0x3A)
    if entry_size < 64 or string_index >= entry_count:
        raise ValueError("Invalid ELF section table")
    headers = []
    for index in range(entry_count):
        headers.append(
            struct.unpack_from("<IIQQQQIIQQ", data, table_offset + index * entry_size)
        )
    string_header = headers[string_index]
    strings = data[string_header[4]:string_header[4] + string_header[5]]
    named = {}
    for header in headers:
        end = strings.find(b"\0", header[0])
        name = strings[header[0]:end].decode()
        named[name] = header
    return headers, named


def patch(module, replacements):
    data = bytearray(module.read_bytes())
    headers, named = section_headers(data)
    symbols = named.get(".symtab")
    crc_table = named.get("__kcrctab")
    if symbols is None or crc_table is None:
        raise ValueError("Module lacks symbol or CRC tables")
    string_header = headers[symbols[6]]
    strings = data[string_header[4]:string_header[4] + string_header[5]]
    patched = set()
    symbol_size = symbols[9] or 24
    for offset in range(symbols[4], symbols[4] + symbols[5], symbol_size):
        name_offset, _, _, _, value, _ = struct.unpack_from("<IBBHQQ", data, offset)
        end = strings.find(b"\0", name_offset)
        name = strings[name_offset:end].decode()
        if not name.startswith("__crc_"):
            continue
        export = name[len("__crc_"):]
        if export not in replacements:
            continue
        if value + 4 > crc_table[5]:
            raise ValueError(f"CRC for {export} is outside __kcrctab")
        struct.pack_into("<I", data, crc_table[4] + value, replacements[export])
        patched.add(export)
    missing = set(replacements) - patched
    if missing:
        raise ValueError(f"Missing exported symbols: {', '.join(sorted(missing))}")
    module.write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path)
    parser.add_argument(
        "replacement",
        nargs="+",
        help="SYMBOL=HEX_CRC copied from the consuming vendor module",
    )
    args = parser.parse_args()
    replacements = {}
    for item in args.replacement:
        symbol, separator, value = item.partition("=")
        if not separator or not symbol or not value:
            raise ValueError(f"Invalid replacement: {item}")
        replacements[symbol] = int(value, 16)
    patch(args.module, replacements)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(f"module ABI patch: {error}")
