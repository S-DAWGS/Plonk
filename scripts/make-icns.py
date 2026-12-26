"""Package PNG images from an iconset into a macOS icon resource."""
import pathlib
import struct
import sys

source = pathlib.Path(sys.argv[1])
destination = pathlib.Path(sys.argv[2])
entries = [
    ("icp4", "16x16"), ("icp5", "32x32"), ("icp6", "32x32@2x"),
    ("ic07", "128x128"), ("ic08", "256x256"), ("ic09", "512x512"),
    ("ic10", "512x512@2x"), ("ic11", "16x16@2x"),
    ("ic12", "32x32@2x"), ("ic13", "128x128@2x"), ("ic14", "256x256@2x"),
]
chunks = []
for kind, size in entries:
    png = (source / f"icon_{size}.png").read_bytes()
    if not png.startswith(b"\x89PNG\r\n\x1a\n"):
        raise ValueError(f"Invalid PNG: {size}")
    chunks.append(kind.encode("ascii") + struct.pack(">I", len(png) + 8) + png)
data = b"".join(chunks)
destination.write_bytes(b"icns" + struct.pack(">I", len(data) + 8) + data)
