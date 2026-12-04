#!/usr/bin/env python3
"""Draw the legacy Plonk icon: a drilled block in the app's face colours on a dark
rounded square. Writes assets/icon.png (2048 px). The Mac package uses a
separate native-rendered asset. See docs/macos-icon.md.

Plain Python only (zlib for PNG). Shapes are filled one scanline at a time, and
the large canvas is downsampled by sips, which smooths the edges.
"""
import math
import pathlib
import struct
import zlib

N = 2048
pixels = bytearray(N * N * 4)  # RGBA, transparent


def span(y, x0, x1, colour):
    x0, x1 = max(0, int(math.ceil(x0))), min(N - 1, int(math.floor(x1)))
    if x1 < x0:
        return
    row = bytes(colour) * (x1 - x0 + 1)
    start = (y * N + x0) * 4
    pixels[start : start + len(row)] = row


def polygon(points, colour):
    """Convex polygon, filled row by row."""
    ys = [p[1] for p in points]
    for y in range(max(0, int(min(ys))), min(N, int(max(ys)) + 1)):
        yc = y + 0.5
        xs = []
        for (ax, ay), (bx, by) in zip(points, points[1:] + points[:1]):
            if (ay <= yc < by) or (by <= yc < ay):
                xs.append(ax + (yc - ay) * (bx - ax) / (by - ay))
        if len(xs) >= 2:
            span(y, min(xs), max(xs), colour)


def ellipse(cx, cy, a, b, colour):
    for y in range(int(cy - b), int(cy + b) + 1):
        t = (y + 0.5 - cy) / b
        if abs(t) <= 1:
            w = a * math.sqrt(1 - t * t)
            span(y, cx - w, cx + w, colour)


# Background: rounded square on the macOS icon grid, dark vertical gradient.
margin, radius = 200, 370
top, bottom = (58, 64, 78), (26, 29, 36)
for y in range(margin, N - margin):
    k = (y - margin) / (N - 2 * margin)
    colour = [round(top[i] + (bottom[i] - top[i]) * k) for i in range(3)] + [255]
    inset = 0.0
    for corner_y in (margin + radius, N - margin - radius):
        d = abs(y + 0.5 - corner_y)
        if (y < margin + radius and corner_y == margin + radius) or (
            y >= N - margin - radius and corner_y == N - margin - radius
        ):
            inset = radius - math.sqrt(max(0.0, radius * radius - d * d))
    span(y, margin + inset, N - margin - inset, colour)

# Isometric block.
cx, cy, s = 1024, 1090, 560
c30 = math.cos(math.radians(30))
T = (cx, cy - s)
UR = (cx + s * c30, cy - s / 2)
LR = (cx + s * c30, cy + s / 2)
B = (cx, cy + s)
LL = (cx - s * c30, cy + s / 2)
UL = (cx - s * c30, cy - s / 2)
C = (cx, cy)
polygon([T, UR, C, UL], (150, 180, 222, 255))  # top, blue
polygon([UL, C, B, LL], (112, 174, 162, 255))  # front-left, teal
polygon([C, UR, LR, B], (192, 167, 132, 255))  # front-right, tan
# Through-hole on the top face: a circle seen at 30 degrees is an ellipse.
ellipse(cx, cy - s / 2, 190, 190 * math.tan(math.radians(30)), (34, 38, 47, 255))
ellipse(cx, cy - s / 2 + 26, 150, 150 * math.tan(math.radians(30)), (24, 27, 33, 255))
# Amber edge highlight along the top-right edge, like a picked edge in the app.
w = 16
dx, dy = UR[0] - T[0], UR[1] - T[1]
length = math.hypot(dx, dy)
nx, ny = -dy / length * w, dx / length * w
polygon([(T[0] - nx, T[1] - ny), (UR[0] - nx, UR[1] - ny), (UR[0] + nx, UR[1] + ny), (T[0] + nx, T[1] + ny)],
        (255, 196, 84, 255))


def png(path):
    raw = b"".join(b"\x00" + bytes(pixels[y * N * 4 : (y + 1) * N * 4]) for y in range(N))

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", N, N, 8, 6, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    )


out = pathlib.Path(__file__).resolve().parent.parent / "assets" / "icon.png"
out.parent.mkdir(exist_ok=True)
png(out)
print(out)
