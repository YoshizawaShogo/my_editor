#!/usr/bin/env python3
"""Windows 用の起動 exe に埋め込むアイコン（my_editor.ico）を描く。

濃紺の角丸の四角に、文字の行を表す横線3本と入力カーソル。色はエディタの
テーマ（iceberg dark）から取る。標準ライブラリだけで描き、各サイズを PNG で
ICO に詰める（Windows Vista 以降は PNG 形式のアイコンを読める）。

    python3 scripts/wsl/make-icon.py scripts/wsl/my_editor.ico [preview.png]
"""

import struct
import sys
import zlib

SIZES = [16, 24, 32, 48, 64, 128, 256]
SAMPLES = 4  # 1ピクセルあたり SAMPLES×SAMPLES 点でアンチエイリアスする

BACKGROUND = (0x16, 0x18, 0x21)
BORDER = (0x33, 0x37, 0x4C)


def rounded_rect(x0, y0, x1, y1, radius):
    def inside(x, y):
        cx = min(max(x, x0 + radius), x1 - radius)
        cy = min(max(y, y0 + radius), y1 - radius)
        return x0 <= x <= x1 and y0 <= y <= y1 and (x - cx) ** 2 + (y - cy) ** 2 <= radius**2

    return inside


# 単位正方形 (0..1) の上の図形と色。後ろのものほど手前に描く。
SHAPES = [
    (rounded_rect(0.03, 0.03, 0.97, 0.97, 0.20), BORDER),
    (rounded_rect(0.06, 0.06, 0.94, 0.94, 0.17), BACKGROUND),
    (rounded_rect(0.20, 0.25, 0.78, 0.34, 0.045), (0x84, 0xA0, 0xC6)),  # 青
    (rounded_rect(0.20, 0.45, 0.64, 0.54, 0.045), (0xB4, 0xBE, 0x82)),  # 緑
    (rounded_rect(0.20, 0.65, 0.46, 0.74, 0.045), (0xC6, 0xC8, 0xD1)),  # 文字色
    (rounded_rect(0.53, 0.60, 0.60, 0.79, 0.02), (0xE2, 0xA4, 0x78)),  # カーソル
]


def render(size):
    rows = []
    for py in range(size):
        row = bytearray([0])  # PNG の行フィルタ: なし
        for px in range(size):
            red = green = blue = alpha = 0.0
            for sy in range(SAMPLES):
                for sx in range(SAMPLES):
                    x = (px + (sx + 0.5) / SAMPLES) / size
                    y = (py + (sy + 0.5) / SAMPLES) / size
                    colour = None
                    for inside, shape_colour in SHAPES:
                        if inside(x, y):
                            colour = shape_colour
                    if colour:
                        red += colour[0]
                        green += colour[1]
                        blue += colour[2]
                        alpha += 1
            if alpha:
                row += bytes([round(red / alpha), round(green / alpha), round(blue / alpha)])
            else:
                row += bytes(3)
            row.append(round(255 * alpha / SAMPLES**2))
        rows.append(bytes(row))
    return png(size, b"".join(rows))


def png(size, raw):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)  # 8bit RGBA
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def ico(images):
    offset = 6 + 16 * len(images)
    directory = b""
    for size, data in images:
        side = 0 if size == 256 else size  # 256 は 0 と書く決まり
        directory += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return struct.pack("<HHH", 0, 1, len(images)) + directory + b"".join(data for _, data in images)


def main():
    images = [(size, render(size)) for size in SIZES]
    with open(sys.argv[1], "wb") as file:
        file.write(ico(images))
    if len(sys.argv) > 2:
        with open(sys.argv[2], "wb") as file:
            file.write(images[-1][1])


main()
