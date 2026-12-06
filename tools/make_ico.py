#!/usr/bin/env python3
"""Junta PNGs quadrados num .ico (entradas PNG, aceitas desde o Windows Vista).

Uso: python3 tools/make_ico.py saida.ico a-16.png a-32.png ...
"""
import struct
import sys


def size_of(png):
    if png[:8] != b"\x89PNG\r\n\x1a\n":
        raise SystemExit("não é PNG")
    return struct.unpack(">II", png[16:24])


def main(out, paths):
    images = [open(p, "rb").read() for p in paths]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, data = b"", b""
    for png in images:
        w, h = size_of(png)
        entries += struct.pack("<BBBBHHII", w % 256, h % 256, 0, 0, 1, 32, len(png), offset + len(data))
        data += png
    with open(out, "wb") as f:
        f.write(header + entries + data)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
