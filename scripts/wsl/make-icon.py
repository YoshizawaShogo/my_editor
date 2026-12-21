#!/usr/bin/env python3
"""Windows 用の起動 exe に埋め込むアイコン（my_editor.ico）を描く。

角丸の色付きの四角に、白の太字で「my / editor」の2行。文字は DejaVu Sans Bold
（自由なライセンスのフォント。Debian/Ubuntu では fonts-dejavu-core）の輪郭を
TrueType から読んで塗る。標準ライブラリだけで描き、各サイズを PNG で ICO に
詰める（Windows Vista 以降は PNG 形式のアイコンを読める）。

    python3 scripts/wsl/make-icon.py scripts/wsl/my_editor.ico [preview.png]
"""

import struct
import sys
import zlib

FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
LINES = ["my", "editor"]
SIZES = [16, 24, 32, 48, 64, 128, 256]
SAMPLES = 4  # 1ピクセルあたり SAMPLES×SAMPLES 点でアンチエイリアスする

BACKGROUND = (0x2A, 0x9D, 0x8F)
TEXT = (0xFF, 0xFF, 0xFF)
CORNER = 0.22  # 四角の角の丸み（辺の長さに対する比）
TEXT_WIDTH = 0.78  # いちばん長い行の幅（辺の長さに対する比）
LINE_SPACING = 1.05  # 行送り（em 比）


class Font:
    """TrueType の、ここで使う分だけの読み取り（cmap 形式4・単純グリフ）。"""

    def __init__(self, path):
        self.data = open(path, "rb").read()
        count = struct.unpack(">H", self.data[4:6])[0]
        self.tables = {}
        for index in range(count):
            entry = self.data[12 + 16 * index : 28 + 16 * index]
            tag, _, offset, _ = struct.unpack(">4sIII", entry)
            self.tables[tag.decode()] = offset
        head = self.tables["head"]
        self.units_per_em = struct.unpack(">H", self.data[head + 18 : head + 20])[0]
        self.long_loca = struct.unpack(">h", self.data[head + 50 : head + 52])[0] == 1
        hhea = self.tables["hhea"]
        self.metric_count = struct.unpack(">H", self.data[hhea + 34 : hhea + 36])[0]

    def u16(self, offset):
        return struct.unpack(">H", self.data[offset : offset + 2])[0]

    def glyph_index(self, character):
        cmap = self.tables["cmap"]
        for index in range(self.u16(cmap + 2)):
            platform, encoding, offset = struct.unpack(">HHI", self.data[cmap + 4 + 8 * index : cmap + 12 + 8 * index])
            table = cmap + offset
            if platform == 3 and encoding == 1 and self.u16(table) == 4:
                segments = self.u16(table + 6) // 2
                ends = table + 14
                starts = ends + 2 * segments + 2
                deltas = starts + 2 * segments
                range_offsets = deltas + 2 * segments
                code = ord(character)
                for segment in range(segments):
                    if self.u16(ends + 2 * segment) >= code:
                        if self.u16(starts + 2 * segment) > code:
                            return 0
                        delta = self.u16(deltas + 2 * segment)
                        range_offset = self.u16(range_offsets + 2 * segment)
                        if range_offset == 0:
                            return (code + delta) & 0xFFFF
                        address = range_offsets + 2 * segment + range_offset + 2 * (code - self.u16(starts + 2 * segment))
                        glyph = self.u16(address)
                        return (glyph + delta) & 0xFFFF if glyph else 0
        raise ValueError("no Unicode cmap")

    def advance(self, glyph):
        hmtx = self.tables["hmtx"]
        return self.u16(hmtx + 4 * min(glyph, self.metric_count - 1))

    def contours(self, glyph):
        """グリフの輪郭を、2次ベジエを折れ線に直した点列のリストで返す（フォント単位）。"""
        loca = self.tables["loca"]
        if self.long_loca:
            start, end = struct.unpack(">II", self.data[loca + 4 * glyph : loca + 4 * glyph + 8])
        else:
            start, end = (2 * value for value in struct.unpack(">HH", self.data[loca + 2 * glyph : loca + 2 * glyph + 4]))
        if start == end:
            return []
        at = self.tables["glyf"] + start
        contour_count = struct.unpack(">h", self.data[at : at + 2])[0]
        if contour_count < 0:
            raise ValueError("composite glyphs are not supported")
        at += 10
        end_points = [self.u16(at + 2 * index) for index in range(contour_count)]
        at += 2 * contour_count
        at += 2 + self.u16(at)  # 命令は使わない
        point_count = end_points[-1] + 1
        flags = []
        while len(flags) < point_count:
            flag = self.data[at]
            at += 1
            flags.append(flag)
            if flag & 8:
                flags.extend([flag] * self.data[at])
                at += 1
        coordinates = []
        for short_bit, same_bit in ((2, 16), (4, 32)):
            value, values = 0, []
            for flag in flags:
                if flag & short_bit:
                    delta = self.data[at]
                    at += 1
                    value += delta if flag & same_bit else -delta
                elif not flag & same_bit:
                    value += struct.unpack(">h", self.data[at : at + 2])[0]
                    at += 2
                values.append(value)
            coordinates.append(values)
        points = [(x, y, bool(flag & 1)) for x, y, flag in zip(*coordinates, flags)]
        result, first = [], 0
        for last in end_points:
            result.append(flatten(points[first : last + 1]))
            first = last + 1
        return result


def flatten(points):
    """オンカーブ/オフカーブ点の輪郭を折れ線にする（オフカーブが続けば中点を補う）。"""
    if not points[0][2]:
        points = points[1:] + points[:1] if points[1][2] else [midpoint(points[-1], points[0])] + points
    start = points[0]
    path = [(start[0], start[1])]
    control = None
    for point in points[1:] + [start]:
        if point[2]:
            if control:
                path += quadratic(path[-1], control, point)
            else:
                path.append((point[0], point[1]))
            control = None
        else:
            if control:
                middle = midpoint(control, point)
                path += quadratic(path[-1], control, middle)
            control = point
    return path


def midpoint(a, b):
    return ((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, True)


def quadratic(start, control, end, steps=8):
    return [
        ((1 - t) ** 2 * start[0] + 2 * (1 - t) * t * control[0] + t * t * end[0],
         (1 - t) ** 2 * start[1] + 2 * (1 - t) * t * control[1] + t * t * end[1])
        for t in (step / steps for step in range(1, steps + 1))
    ]


def text_edges():
    """各行の輪郭を中央に揃え、単位正方形（y 下向き）の辺のリストにする。"""
    font = Font(FONT)
    lines = []
    for text in LINES:
        x, polygons = 0, []
        for character in text:
            glyph = font.glyph_index(character)
            for contour in font.contours(glyph):
                polygons.append([(px + x, py) for px, py in contour])
            x += font.advance(glyph)
        xs = [px for polygon in polygons for px, _ in polygon]
        lines.append((min(xs), max(xs), polygons))
    scale = TEXT_WIDTH / max(right - left for left, right, _ in lines)
    step = LINE_SPACING * font.units_per_em
    placed = []
    for row, (left, right, polygons) in enumerate(lines):
        shift = -(left + right) / 2
        placed += [[(px + shift, py - row * step) for px, py in polygon] for polygon in polygons]
    ys = [py for polygon in placed for _, py in polygon]
    middle = (min(ys) + max(ys)) / 2
    edges = []
    for polygon in placed:
        points = [(0.5 + px * scale, 0.5 - (py - middle) * scale) for px, py in polygon]
        edges += list(zip(points, points[1:] + points[:1]))
    return edges


EDGES = text_edges()


def text_mask(size):
    """サンプル点ごとに文字の内側かどうか（非ゼロ巻き数）。"""
    side = size * SAMPLES
    mask = bytearray(side * side)
    for row in range(side):
        y = (row + 0.5) / side
        crossings = []
        for (x0, y0), (x1, y1) in EDGES:
            if (y0 <= y < y1) or (y1 <= y < y0):
                crossings.append((x0 + (y - y0) / (y1 - y0) * (x1 - x0), 1 if y1 > y0 else -1))
        crossings.sort()
        winding = 0
        for (x, direction), (next_x, _) in zip(crossings, crossings[1:] + [(1.0, 0)]):
            winding += direction
            if winding:
                first = max(0, int(x * side - 0.5) + 1)
                last = min(side - 1, int(next_x * side - 0.5))
                mask[row * side + first : row * side + last + 1] = b"\x01" * max(0, last - first + 1)
    return mask


def in_background(x, y):
    r = CORNER
    cx = min(max(x, r), 1 - r)
    cy = min(max(y, r), 1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def render(size):
    mask = text_mask(size)
    side = size * SAMPLES
    rows = []
    for py in range(size):
        row = bytearray([0])  # PNG の行フィルタ: なし
        for px in range(size):
            text = background = 0
            for sy in range(py * SAMPLES, (py + 1) * SAMPLES):
                for sx in range(px * SAMPLES, (px + 1) * SAMPLES):
                    if in_background((sx + 0.5) / side, (sy + 0.5) / side):
                        background += 1
                        text += mask[sy * side + sx]
            if background:
                share = text / background
                row += bytes(round(t * share + b * (1 - share)) for t, b in zip(TEXT, BACKGROUND))
            else:
                row += bytes(3)
            row.append(round(255 * background / SAMPLES**2))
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
