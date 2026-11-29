#!/usr/bin/env python3
"""Draws the GTI Drive app icon and writes assets/icon.icns.

A black Golf GTI head-on, red stripes across the grille, against dusk in Mosnita Veche:
houses with tiled roofs, utility poles and the church spire. Plain Python (no Pillow); the macOS tools sips and
iconutil make the .icns. Run from anywhere: python3 tools/make_icon.py [preview.png]
"""

import math
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

SIZE = 1024
SUB = 4  # sample rows per pixel row; across a row the coverage is exact
ASSETS = Path(__file__).resolve().parent.parent / "assets"

# Premultiplied RGBA, 0..1.
canvas = [[0.0, 0.0, 0.0, 0.0] for _ in range(SIZE * SIZE)]


def rgb(r, g, b, a=1.0):
    return (r / 255, g / 255, b / 255, a)


def vertical(*stops):
    """A paint that changes with height: (y, colour) stops."""

    def paint(_x, y):
        if y <= stops[0][0]:
            return stops[0][1]
        for (y0, c0), (y1, c1) in zip(stops, stops[1:]):
            if y <= y1:
                t = (y - y0) / (y1 - y0)
                return tuple(a + (b - a) * t for a, b in zip(c0, c1))
        return stops[-1][1]

    return paint


def glow(cx, cy, radius, colour):
    """A soft round light, fading to nothing at `radius`."""

    def paint(x, y):
        k = max(0.0, 1.0 - math.hypot(x - cx, y - cy) / radius)
        return (colour[0], colour[1], colour[2], colour[3] * k * k)

    return paint


def fill(points, paint, clip=None):
    """Fills a polygon, anti-aliased. `paint` is a colour or a function of (x, y)."""
    solid = None if callable(paint) else paint
    ys = [p[1] for p in points]
    for py in range(max(0, int(min(ys))), min(SIZE, int(math.ceil(max(ys))))):
        cover = {}
        for s in range(SUB):
            y = py + (s + 0.5) / SUB
            xs = sorted(
                x0 + (y - y0) * (x1 - x0) / (y1 - y0)
                for (x0, y0), (x1, y1) in zip(points, points[1:] + points[:1])
                if (y0 > y) != (y1 > y)
            )
            for a, b in zip(xs[::2], xs[1::2]):
                a, b = max(a, 0.0), min(b, float(SIZE))
                for px in range(int(a), int(math.ceil(b))):
                    cover[px] = cover.get(px, 0.0) + (min(b, px + 1) - max(a, px)) / SUB
        for px, c in cover.items():
            colour = solid or paint(px + 0.5, py + 0.5)
            alpha = colour[3] * min(c, 1.0)
            if clip:
                alpha *= clip[py * SIZE + px]
            if alpha <= 0.0:
                continue
            dst = canvas[py * SIZE + px]
            for i in range(3):
                dst[i] = colour[i] * alpha + dst[i] * (1 - alpha)
            dst[3] = alpha + dst[3] * (1 - alpha)


def mirrored(half):
    """A symmetrical shape about the middle from its left side, listed top to bottom."""
    return half + [(SIZE - x, y) for x, y in reversed(half)]


def flip(points):
    return [(SIZE - x, y) for x, y in points]


def box(x0, y0, x1, y1):
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]


def rounded(x0, y0, x1, y1, r):
    pts = []
    for cx, cy, start in [(x1 - r, y0 + r, -90), (x1 - r, y1 - r, 0), (x0 + r, y1 - r, 90), (x0 + r, y0 + r, 180)]:
        for i in range(17):
            a = math.radians(start + i * 90 / 16)
            pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts


def ellipse(cx, cy, rx, ry, n=96):
    return [(cx + rx * math.cos(i * math.tau / n), cy + ry * math.sin(i * math.tau / n)) for i in range(n)]


def stroke(paint, points, width, colour):
    """A thin line through `points`."""
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        length = math.hypot(x1 - x0, y1 - y0)
        if length == 0:
            continue  # a gable's two ridge points are one
        nx, ny = -(y1 - y0) / length * width / 2, (x1 - x0) / length * width / 2
        paint([(x0 + nx, y0 + ny), (x1 + nx, y1 + ny), (x1 - nx, y1 - ny), (x0 - nx, y0 - ny)], colour)


def house(paint, x0, x1, eaves, ridge, hip, tiles, windows=()):
    """A village house: a plastered wall under a tiled roof. `hip` is how far the ridge
    stops short of each end; 0 gives a gable end seen square on."""
    paint(box(x0, eaves, x1, 645), vertical((eaves, rgb(66, 36, 66)), (645, rgb(40, 23, 45))))
    mid = (x0 + x1) / 2
    inset = min(hip, (x1 - x0) / 2) if hip else (x1 - x0) / 2
    left, right = x0 + inset, x1 - inset
    roof = [(x0 - 9, eaves + 3), (left if hip else mid, ridge), (right if hip else mid, ridge), (x1 + 9, eaves + 3)]
    paint(roof, vertical((ridge, tiles), (eaves, tuple(v * 0.62 for v in tiles[:3]) + (1.0,))))
    # Rows of tiles, narrowing with the roof.
    y = ridge + 9
    while y < eaves:
        t = (y - ridge) / (eaves + 3 - ridge)
        a = roof[1][0] + (roof[0][0] - roof[1][0]) * t
        c = roof[2][0] + (roof[3][0] - roof[2][0]) * t
        paint(box(a + 2, y, c - 2, y + 2), rgb(40, 14, 28, 0.4))
        y += 9
    stroke(paint, roof, 3, rgb(255, 158, 112, 0.75))
    for wx, wy in windows:
        paint(box(wx - 3, wy - 3, wx + 17, wy + 21), rgb(255, 170, 90, 0.22))
        paint(box(wx, wy, wx + 14, wy + 18), rgb(255, 205, 118))
        paint(box(wx + 6, wy, wx + 8, wy + 18), rgb(90, 46, 52))


def village(paint):
    """The skyline: the church spire in the middle, houses and trees round it, power lines."""
    silhouette = rgb(48, 27, 62)
    red, brick, brown = rgb(176, 72, 58), rgb(151, 60, 56), rgb(122, 58, 58)

    # Far trees along the horizon.
    for cx, cy, rx, ry in [(118, 604, 40, 46), (356, 590, 44, 52), (400, 610, 36, 36), (632, 600, 46, 48), (668, 584, 30, 54), (905, 598, 40, 50)]:
        paint(ellipse(cx, cy, rx, ry), silhouette)
    # Poplars.
    for cx, top in [(212, 448), (792, 470)]:
        paint(ellipse(cx, (top + 620) / 2, 17, (620 - top) / 2), silhouette)

    # The church: a slender tower with a tin spire, the nave beside it.
    house(paint, 548, 700, 452, 396, 0, brown)
    plaster = vertical((290, rgb(104, 62, 92)), (645, rgb(48, 27, 55)))
    paint(box(468, 330, 556, 645), plaster)
    paint(box(460, 322, 564, 336), silhouette)
    for ax in (488, 522):
        paint(rounded(ax, 350, ax + 14, 390, 7), rgb(34, 18, 40))
    paint(ellipse(512, 408, 11, 11), rgb(255, 210, 128))
    spire = [(466, 323), (494, 286), (503, 232), (512, 176), (521, 232), (530, 286), (558, 323)]
    paint(spire, vertical((176, rgb(92, 58, 92)), (323, rgb(44, 25, 54))))
    stroke(paint, spire[:4], 3, rgb(255, 164, 118, 0.8))
    paint(ellipse(512, 174, 7, 7), silhouette)
    paint(box(509.5, 132, 514.5, 174), silhouette)
    paint(box(499, 144, 525, 149), silhouette)

    # Houses, the ones nearer the road drawn last. Chimneys first so the roofs cover their feet.
    for cx, top in [(150, 478), (318, 496), (738, 486), (884, 468)]:
        paint(box(cx, top, cx + 17, top + 60), silhouette)
        paint(box(cx - 3, top - 5, cx + 20, top + 2), silhouette)
    house(paint, 286, 404, 548, 482, 34, brick, [(300, 566)])
    house(paint, 620, 742, 546, 478, 36, red, [(708, 564)])
    house(paint, 96, 214, 536, 466, 0, red, [(132, 556), (172, 556)])
    house(paint, 190, 300, 566, 514, 30, brown, [(206, 582)])
    house(paint, 724, 830, 556, 500, 32, brick, [(798, 574)])
    house(paint, 814, 924, 530, 456, 0, red, [(846, 552), (886, 552)])

    # Wooden utility poles with sagging wires.
    wood = rgb(30, 17, 36)
    poles = [(178, 300), (846, 316)]
    for x, top in poles:
        paint([(x - 4, top), (x + 4, top), (x + 7, 645), (x - 7, 645)], wood)
        for dy, half in [(12, 34), (38, 25)]:
            paint(box(x - half, top + dy, x + half, top + dy + 6), wood)
            for end in (-half + 3, -half * 0.45, half * 0.45, half - 3):
                paint(box(x + end - 2.5, top + dy - 7, x + end + 2.5, top + dy), wood)

    def wire(a, b, sag):
        points = [(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t + sag * 4 * t * (1 - t)) for t in (i / 32 for i in range(33))]
        stroke(paint, points, 2.2, rgb(30, 17, 36, 0.85))

    (lx, ly), (rx, ry) = poles
    for dy, half, sag in [(6, 31, 34), (32, 22, 40)]:
        wire((lx + half, ly + dy), (rx - half, ry + dy), sag)
        wire((90, ly + dy - 22), (lx - half, ly + dy), 18)
        wire((rx + half, ry + dy), (934, ry + dy - 20), 16)


def draw():
    # The macOS icon shape: a rounded square with a clear margin.
    shape = rounded(100, 100, 924, 924, 186)
    fill(shape, rgb(0, 0, 0))
    clip = [px[3] for px in canvas]

    def paint(points, colour):
        fill(points, colour, clip)

    # Dusk sky and the last of the sun.
    horizon = 640
    paint(box(0, 100, SIZE, horizon), vertical((100, rgb(26, 28, 72)), (300, rgb(73, 49, 112)), (450, rgb(170, 76, 112)), (550, rgb(236, 122, 84)), (640, rgb(255, 190, 104))))
    paint(box(0, 250, SIZE, horizon), glow(512, 620, 430, rgb(255, 214, 140, 0.85)))

    village(paint)

    # The road, running back to the sunset.
    paint(box(0, horizon, SIZE, 924), vertical((horizon, rgb(74, 42, 66)), (720, rgb(34, 25, 42)), (924, rgb(12, 11, 18))))
    for side in (-1, 1):
        paint([(512 + side * 70, horizon), (512 + side * 76, horizon), (512 + side * 470, 924), (512 + side * 440, 924)], rgb(255, 196, 140, 0.4))

    # The car's shadow.
    for grow, alpha in [(44, 0.18), (24, 0.25), (6, 0.45)]:
        paint(ellipse(512, 842, 318 + grow, 28 + grow * 0.5), rgb(0, 0, 0, alpha))

    # Tyres.
    for tyre in (rounded(238, 720, 338, 850, 28), rounded(686, 720, 786, 850, 28)):
        paint(tyre, vertical((720, rgb(26, 25, 30)), (850, rgb(7, 7, 9))))

    # Cabin: roof and pillars, with an orange rim of sunset light on top.
    cabin = mirrored([(420, 418), (372, 428), (344, 448), (276, 586)])
    paint(cabin, vertical((418, rgb(44, 40, 54)), (470, rgb(17, 17, 22)), (586, rgb(11, 11, 15))))
    paint(mirrored([(420, 418), (372, 428), (354, 440), (378, 437), (422, 427)]), rgb(255, 176, 128, 0.75))
    screen = mirrored([(390, 448), (362, 462), (306, 576)])
    paint(screen, vertical((448, rgb(205, 112, 118)), (500, rgb(98, 66, 106)), (576, rgb(28, 30, 48))))
    paint([(410, 450), (470, 450), (380, 574), (330, 574)], rgb(255, 226, 214, 0.13))

    # Mirrors.
    for mirror in ([(222, 548), (262, 538), (300, 548), (298, 580), (240, 584), (220, 570)],):
        for side in (mirror, flip(mirror)):
            paint(side, vertical((538, rgb(52, 46, 60)), (560, rgb(14, 14, 19))))

    # Body.
    body = mirrored([(318, 566), (276, 580), (238, 616), (222, 668), (222, 748), (236, 786), (276, 804), (360, 812)])
    paint(body, vertical((566, rgb(48, 45, 60)), (602, rgb(15, 15, 20)), (700, rgb(23, 23, 30)), (812, rgb(6, 6, 9))))
    # Bonnet edge and shoulders catching the sky.
    paint(mirrored([(318, 566), (278, 580), (250, 604), (284, 586), (322, 574)]), rgb(255, 170, 130, 0.6))
    paint(mirrored([(300, 600), (380, 590), (460, 587), (460, 590), (380, 594), (302, 605)]), rgb(210, 170, 200, 0.45))

    # Upper grille between the headlights, framed by the two red stripes.
    grille = mirrored([(384, 626), (398, 674)])
    paint(grille, rgb(5, 5, 7))
    for row in range(3):
        paint(box(398, 637 + row * 11, 626, 640 + row * 11), rgb(52, 52, 62))
    paint(mirrored([(380, 620), (382, 629)]), rgb(232, 20, 30))
    paint(mirrored([(394, 669), (397, 677)]), rgb(232, 20, 30))

    # Headlights, swept back, with projector eyes.
    lamp = [(248, 622), (300, 618), (378, 628), (391, 668), (332, 674), (270, 662)]
    for points, eyes in ((lamp, (350, 308)), (flip(lamp), (SIZE - 350, SIZE - 308))):
        paint(points, vertical((618, rgb(236, 240, 252)), (674, rgb(122, 132, 158))))
        for i, ex in enumerate(eyes):
            paint(ellipse(ex, 647 - i * 3, 19, 19), rgb(30, 34, 48))
            paint(ellipse(ex, 647 - i * 3, 12, 12), rgb(205, 222, 255))
            paint(ellipse(ex - 4, 643 - i * 3, 4, 4), rgb(255, 255, 255))
    # A neutral badge: a plain chrome ring.
    paint(ellipse(512, 649, 23, 23), rgb(206, 210, 222))
    paint(ellipse(512, 649, 17, 17), rgb(14, 15, 21))

    # Lower intake with its honeycomb, and the round fog lamps.
    intake = mirrored([(372, 726), (346, 738), (370, 790)])
    paint(intake, rgb(4, 4, 6))
    for row in range(5):
        for col in range(18):
            cx, cy = 380 + col * 16 + (row % 2) * 8, 736 + row * 11.5
            if 368 + (cy - 736) * 0.4 < cx < 656 - (cy - 736) * 0.4:
                paint(ellipse(cx, cy, 6.4, 5.2, 6), rgb(44, 44, 54))
                paint(ellipse(cx, cy, 4.4, 3.4, 6), rgb(5, 5, 8))
    fog = [(250, 722), (330, 732), (342, 778), (272, 772)]
    for points, fx in ((fog, 298), (flip(fog), SIZE - 298)):
        paint(points, rgb(5, 5, 7))
        paint(ellipse(fx, 752, 19, 19), rgb(190, 196, 212))
        paint(ellipse(fx, 752, 13, 13), rgb(238, 232, 214))

    # Number plate: white, with the blue EU strip.
    paint(rounded(432, 690, 592, 722, 5), rgb(232, 234, 238))
    paint(box(436, 693, 452, 719), rgb(28, 66, 158))
    for x, w in [(462, 24), (498, 24), (540, 40)]:
        paint(box(x, 699, x + w, 713), rgb(28, 30, 38))

    # Front splitter.
    paint(mirrored([(300, 800), (318, 812), (370, 818)]), rgb(36, 34, 46))

    # A thin light edge round the icon.
    inner = rounded(103, 103, 921, 921, 183)
    paint(shape + shape[:1] + inner[:1] + inner[::-1], rgb(255, 255, 255, 0.13))


def png(path):
    rows = bytearray()
    for y in range(SIZE):
        rows.append(0)
        for r, g, b, a in canvas[y * SIZE : (y + 1) * SIZE]:
            k = 1 / a if a > 0 else 0
            rows.extend(min(255, int(v * 255 + 0.5)) for v in (r * k, g * k, b * k, a))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    Path(path).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b""))


def icns(source, out):
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "icon.iconset"
        iconset.mkdir()
        for points in (16, 32, 128, 256, 512):
            for scale in (1, 2):
                name = f"icon_{points}x{points}{'@2x' if scale == 2 else ''}.png"
                px = points * scale
                if px == SIZE:
                    shutil.copy(source, iconset / name)
                else:
                    subprocess.run(["sips", "-z", str(px), str(px), str(source), "--out", str(iconset / name)], check=True, stdout=subprocess.DEVNULL)
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(out)], check=True)


def main():
    draw()
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(tmp) / "icon.png"
        png(source)
        icns(source, ASSETS / "icon.icns")
    print(f"wrote {ASSETS / 'icon.icns'}")


if __name__ == "__main__":
    main()
