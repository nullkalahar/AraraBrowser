#!/usr/bin/env python3
"""Gera o ícone do Arara (PNG 1024x1024) sem dependências externas.

Um quadrado arredondado com três faixas diagonais nas cores da arara-vermelha
(vermelho, amarelo, azul). Uso: python3 tools/make_icon.py saida.png [tamanho]
"""
import struct
import sys
import zlib

SIZE = 1024
RADIUS = 220
MARGIN = 72
COLORS = [(217, 52, 43), (245, 183, 0), (30, 90, 168)]


def inside_rounded(x, y):
    lo, hi = MARGIN, SIZE - MARGIN
    if not (lo <= x < hi and lo <= y < hi):
        return False
    cx = min(max(x, lo + RADIUS), hi - RADIUS)
    cy = min(max(y, lo + RADIUS), hi - RADIUS)
    return (x - cx) ** 2 + (y - cy) ** 2 <= RADIUS ** 2


def pixel(x, y):
    if not inside_rounded(x, y):
        return (0, 0, 0, 0)
    t = (x + y) / (2 * SIZE)  # 0..1 ao longo da diagonal
    band = min(int(t * 3), 2)
    r, g, b = COLORS[band]
    return (r, g, b, 255)


def main(path):
    rows = []
    for y in range(SIZE):
        row = bytearray(b"\x00")
        for x in range(SIZE):
            row.extend(pixel(x, y))
        rows.append(bytes(row))
    raw = zlib.compress(b"".join(rows), 9)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", raw) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


if __name__ == "__main__":
    if len(sys.argv) > 2:
        # Mesmo desenho em outra resolução (proporções de 1024).
        scale = int(sys.argv[2]) / SIZE
        SIZE = int(sys.argv[2])
        RADIUS = round(RADIUS * scale)
        MARGIN = round(MARGIN * scale)
    main(sys.argv[1] if len(sys.argv) > 1 else "icon.png")
