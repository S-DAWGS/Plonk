#!/usr/bin/env python3
"""Fit a native Plonk render inside the macOS card and add an alpha mask."""

import argparse
from pathlib import Path
import struct
import zlib


SIZE = 1024
MARGIN = 100  # Matches the previous icon's 200 px inset at 2048 px.
CORNER = 184
CROP = 24  # Trim only the outer clay border before sizing the card.
PNG = b"\x89PNG\r\n\x1a\n"
HEADER = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
STRIDE = SIZE * 4 + 1


def read_render(path):
    data = path.read_bytes()
    if not data.startswith(PNG) or data[16:29] != HEADER:
        raise ValueError("Expected a 1024 × 1024 RGBA PNG from Plonk")
    blocks = []
    pos = len(PNG)
    while pos < len(data):
        size, kind = struct.unpack_from(">I4s", data, pos)
        if kind == b"IDAT":
            blocks.append(data[pos + 8 : pos + 8 + size])
        pos += size + 12
    rows = zlib.decompress(b"".join(blocks))
    if len(rows) != STRIDE * SIZE or any(rows[::STRIDE]):
        raise ValueError("Expected unfiltered scanlines from Plonk's PNG encoder")
    if any(rows[y * STRIDE + x * 4 + 4] != 255 for y in range(SIZE) for x in range(SIZE)):
        raise ValueError("Expected an opaque clay background")
    return rows


def mask(rows):
    card = SIZE - 2 * MARGIN
    scale = (SIZE - 2 * CROP) / card
    coords = []
    curve = []
    for pixel in range(card):
        sample = CROP + (pixel + 0.5) * scale - 0.5
        index = int(sample)
        coords.append((index, sample - index))
        # A continuous, gently squared corner along the straight edges.
        curve.append(max(0, CORNER - min(pixel + 0.5, card - pixel - 0.5)))

    out = bytearray(STRIDE * SIZE)
    for y, (sy, fy) in enumerate(coords):
        for x, (sx, fx) in enumerate(coords):
            # One-pixel coverage ramp along the curved edge.
            radius = (curve[x] ** 3 + curve[y] ** 3) ** (1 / 3)
            alpha = round(255 * max(0, min(1, CORNER + 0.5 - radius)))
            if not alpha:
                continue
            src = sy * STRIDE + sx * 4 + 1
            dst = (y + MARGIN) * STRIDE + (x + MARGIN) * 4 + 1
            for c in range(3):
                top = rows[src + c] * (1 - fx) + rows[src + c + 4] * fx
                bottom = rows[src + STRIDE + c] * (1 - fx) + rows[src + STRIDE + c + 4] * fx
                out[dst + c] = round(top * (1 - fy) + bottom * fy)
            out[dst + 3] = alpha
    return out


def chunk(kind, payload):
    body = kind + payload
    return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("render", type=Path)
    parser.add_argument("icon", type=Path)
    args = parser.parse_args()
    pixels = mask(read_render(args.render))
    args.icon.write_bytes(
        PNG + chunk(b"IHDR", HEADER) + chunk(b"IDAT", zlib.compress(pixels, 9)) + chunk(b"IEND", b"")
    )


if __name__ == "__main__":
    main()
