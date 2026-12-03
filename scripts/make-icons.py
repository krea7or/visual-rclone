#!/usr/bin/env python3
"""Draws the app icon and the menu-bar/tray icon with no dependencies.

    python3 scripts/make-icons.py          # writes app-icon.png and src-tauri/icons/tray.png
    npx tauri icon app-icon.png            # regenerates every platform size from app-icon.png
"""
import math
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

COBALT = (43, 80, 224)
WHITE = (255, 255, 255)
AMBER = (227, 160, 8)


def png(path: Path, w: int, h: int, rows: list[bytes]) -> None:
    raw = b"".join(b"\x00" + r for r in rows)

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    path.write_bytes(data)


def in_circle(x, y, cx, cy, r):
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def in_capsule(x, y, ax, bx, cy, r):
    px = min(max(x, ax), bx)
    return (x - px) ** 2 + (y - cy) ** 2 <= r * r


def in_cloud(x, y):
    return (
        in_circle(x, y, 0.38, 0.50, 0.14)
        or in_circle(x, y, 0.55, 0.41, 0.18)
        or in_circle(x, y, 0.69, 0.53, 0.115)
        or in_capsule(x, y, 0.33, 0.70, 0.575, 0.07)
    )


def in_arrow(x, y):
    if 0.30 <= x <= 0.66 and 0.735 <= y <= 0.785:
        return True
    # Triangle head pointing right.
    if 0.64 <= x <= 0.77:
        half = 0.075 * (0.77 - x) / 0.13
        return abs(y - 0.76) <= half
    return False


def in_rounded(x, y, x0, y0, x1, y1, r):
    if not (x0 <= x <= x1 and y0 <= y <= y1):
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def render(size: int, shade, ss: int = 2) -> list[bytes]:
    rows = []
    n = ss * ss
    for py in range(size):
        row = bytearray()
        for px in range(size):
            acc = [0.0, 0.0, 0.0, 0.0]
            for sy in range(ss):
                for sx in range(ss):
                    x = (px + (sx + 0.5) / ss) / size
                    y = (py + (sy + 0.5) / ss) / size
                    c = shade(x, y)
                    if c:
                        a = c[3] / 255
                        acc[0] += c[0] * a
                        acc[1] += c[1] * a
                        acc[2] += c[2] * a
                        acc[3] += a
            a = acc[3] / n
            if a > 0:
                row += bytes((round(acc[0] / acc[3]), round(acc[1] / acc[3]), round(acc[2] / acc[3]), round(a * 255)))
            else:
                row += b"\x00\x00\x00\x00"
        rows.append(bytes(row))
    return rows


def app_shade(x, y):
    # macOS-style body with transparent margin.
    if not in_rounded(x, y, 0.09, 0.09, 0.91, 0.91, 0.19):
        return None
    # Map the artwork into the body.
    ux = 0.09 + (x - 0.09)
    if in_arrow(ux, y):
        return (*AMBER, 255)
    if in_cloud(ux, y):
        return (*WHITE, 255)
    # Subtle top-to-bottom shade.
    t = (y - 0.09) / 0.82
    k = 1.08 - 0.16 * t
    return (min(255, int(COBALT[0] * k)), min(255, int(COBALT[1] * k)), min(255, int(COBALT[2] * k)), 255)


def tray_shade(x, y):
    # Template image: black with alpha; macOS tints it for light/dark menu bars.
    sx = (x - 0.5) * 1.15 + 0.5
    sy = (y - 0.5) * 1.15 + 0.5 - 0.03
    if in_cloud(sx, sy) or in_arrow(sx, sy + 0.02):
        return (0, 0, 0, 255)
    return None


def main():
    size = int(sys.argv[1]) if len(sys.argv) > 1 else 1024
    png(ROOT / "app-icon.png", size, size, render(size, app_shade))
    png(ROOT / "src-tauri" / "icons" / "tray.png", 44, 44, render(44, tray_shade, ss=4))
    print("app-icon.png y src-tauri/icons/tray.png generados")


if __name__ == "__main__":
    main()
