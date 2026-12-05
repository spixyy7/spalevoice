#!/usr/bin/env python3
"""Draw src-tauri/icons/icon.ico and icon.png — the application icon.

THE ICON IS A GRAPHITE TILE WITH THE BRAND MARK KNOCKED OUT OF IT. The tray icon
is a bare silhouette (tray.rs rasterises it at runtime) because it sits in a
shell that supplies its own ground; a taskbar icon does not, and among colourful
neighbours a plain glyph disappears. So this one keeps a ground: --sv-panel
graphite, a --sv-rule hairline set in from the edge like a machined bevel, and
the mark in --sv-ink. No gradient, no glow, no amber — amber means live capture,
and an app icon is a static frame.

WHY THIS REPLACES THE OLD NODE SCRIPT. The old one drew ONE 512x512 image and
let the packager derive every size from it. Measuring what that produced found
two faults, neither visible in the source:

  * the tile filled 87.5% of the canvas at 32 px and up but 100% at 16 and 24 —
    so the icon changed size depending on which slot Windows pulled it from;
  * it was never vertically centred. Top and bottom margins came out 1/3 at
    32 px, 2/6 at 64, 10/25 at 256 — the artwork sat high in its own tile at
    every size, which is what reads as "not placed properly".

Both come from downsampling a single master and rounding the result. This script
draws EVERY SIZE AT ITS OWN SIZE instead, from the same geometry, and centres by
construction rather than by arithmetic that can round the wrong way.

Run: python scripts/gen-icon.py
"""

import io
import os
import re
import struct

from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ICONS = os.path.join(ROOT, 'src-tauri', 'icons')

# ── Geometry ─────────────────────────────────────────────────────────────────
# Fractions of the tile, so every size is the same picture rather than the same
# picture scaled and rounded.
TILE_FILL = 0.875          # the plate, as a fraction of the canvas
CORNER = 0.18              # machined, not pill-shaped — of the PLATE
RULE_INSET = 0.016         # the hairline, in from the plate's edge
RULE_WIDTH = 0.008
MARK_HEIGHT = 0.625        # of the PLATE — i.e. 54.7% of the canvas, which is
                           # what the icon already had. Measured off the file
                           # rather than chosen, so the letter does not change
                           # weight when the geometry around it is fixed.

# Straight from src/renderer/styles/global.css (dark theme).
TILE_RGB = (0x1E, 0x21, 0x26)      # --sv-panel
RULE_RGB = (0x31, 0x35, 0x3C)      # --sv-rule
INK_RGB = (0xE9, 0xEA, 0xEC)       # --sv-ink

# The sizes Windows actually asks for. Each is DRAWN, never derived.
SIZES = [16, 24, 32, 48, 64, 128, 256]

# Supersampling factor. The mark is a curve; at 16 px a single-pass fill is a
# staircase, and Windows does not antialias an icon for you.
SS = 8

# THE PATH IS READ, NOT COPIED. The old Node generator kept its own duplicate
# of the outline and the two drifted: it still held SpaleLogo's calligraphic S
# long after the icon had been redrawn with SpaleMark's blocky one, so
# regenerating from that script would silently have changed the logo. The mark
# has exactly one home, and this reads it from there every run.
MARK_TSX = os.path.join(ROOT, 'src', 'renderer', 'components', 'SpaleMark.tsx')


def read_mark():
    src = io.open(MARK_TSX, encoding='utf-8').read()
    m = re.search(r"const MARK = '([^']+)'", src)
    if not m:
        raise SystemExit(f'could not find the MARK path in {MARK_TSX}')
    return m.group(1)


MARK = read_mark()


def flatten(path, steps=48):
    """The path, as one closed polygon in its own 100x100 space."""
    nums = re.compile(r'-?\d+(?:\.\d+)?')
    pts, cur, start = [], (0.0, 0.0), (0.0, 0.0)
    for cmd in re.finditer(r'([MLCZ])([^MLCZ]*)', path):
        op, args = cmd.group(1), [float(v) for v in nums.findall(cmd.group(2))]
        if op == 'M':
            cur = start = (args[0], args[1])
            pts.append(cur)
        elif op == 'L':
            # SpaleMark is authored as straight segments; SpaleLogo's variant is
            # cubics. Both are handled so this script does not care which mark
            # the component ends up holding.
            for i in range(0, len(args), 2):
                cur = (args[i], args[i + 1])
                pts.append(cur)
        elif op == 'C':
            for i in range(0, len(args), 6):
                p1 = (args[i], args[i + 1])
                p2 = (args[i + 2], args[i + 3])
                p3 = (args[i + 4], args[i + 5])
                for s in range(1, steps + 1):
                    t = s / steps
                    u = 1 - t
                    x = (u ** 3 * cur[0] + 3 * u * u * t * p1[0]
                         + 3 * u * t * t * p2[0] + t ** 3 * p3[0])
                    y = (u ** 3 * cur[1] + 3 * u * u * t * p1[1]
                         + 3 * u * t * t * p2[1] + t ** 3 * p3[1])
                    pts.append((x, y))
                cur = p3
        elif op == 'Z':
            pts.append(start)
            cur = start
    return pts


POLY = flatten(MARK)
# The mark's OWN bounding box. Centring on the viewBox instead is precisely the
# mistake that left the old icon sitting high: the glyph is not centred inside
# its own 100x100 box.
MX0 = min(p[0] for p in POLY)
MX1 = max(p[0] for p in POLY)
MY0 = min(p[1] for p in POLY)
MY1 = max(p[1] for p in POLY)


def draw(size):
    """One icon, drawn at `size`, supersampled and reduced."""
    n = size * SS
    img = Image.new('RGBA', (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    # ── The plate, centred by construction ──────────────────────────────────
    plate = TILE_FILL * n
    # The leftover split EXACTLY in two. Any rounding here is the vertical
    # offset this script exists to remove, so it stays in float until the
    # supersampled image is reduced.
    off = (n - plate) / 2
    box = (off, off, off + plate - 1, off + plate - 1)
    d.rounded_rectangle(box, radius=CORNER * plate, fill=TILE_RGB + (255,))

    # ── The hairline, set in from the plate like a machined bevel ───────────
    inset = RULE_INSET * plate
    rule = (box[0] + inset, box[1] + inset, box[2] - inset, box[3] - inset)
    d.rounded_rectangle(
        rule,
        radius=CORNER * plate - inset,
        outline=RULE_RGB + (255,),
        width=max(1, round(RULE_WIDTH * plate)),
    )

    # ── The mark, centred on ITS OWN box inside the plate ───────────────────
    target_h = MARK_HEIGHT * plate
    scale = target_h / (MY1 - MY0)
    mark_w = (MX1 - MX0) * scale
    cx = off + plate / 2
    cy = off + plate / 2
    x0 = cx - mark_w / 2 - MX0 * scale
    y0 = cy - target_h / 2 - MY0 * scale
    d.polygon([(x0 + x * scale, y0 + y * scale) for x, y in POLY], fill=INK_RGB + (255,))

    return img.resize((size, size), Image.LANCZOS)


def bmp_entry(img):
    """A 32bpp BGRA DIB with the AND mask an ICO directory still expects."""
    w, h = img.size
    px = img.load()
    hdr = struct.pack('<IiiHHIIiiII', 40, w, h * 2, 1, 32, 0, w * h * 4, 0, 0, 0, 0)
    body = bytearray()
    for y in range(h - 1, -1, -1):          # DIBs are bottom-up
        for x in range(w):
            r, g, b, a = px[x, y]
            body += bytes((b, g, r, a))
    # The AND mask is unused for 32bpp but must be present and 4-byte aligned.
    stride = ((w + 31) // 32) * 4
    return bytes(hdr) + bytes(body) + b'\x00' * (stride * h)


def main():
    os.makedirs(ICONS, exist_ok=True)
    images = [(s, draw(s)) for s in SIZES]

    # 256 goes in as PNG (every Windows since Vista reads it, and a 256 DIB is
    # 256 KB); everything smaller goes in as a DIB, which is what the older
    # shell paths reach for.
    entries = []
    for size, img in images:
        if size >= 256:
            import io as _io
            buf = _io.BytesIO()
            img.save(buf, format='PNG', optimize=True)
            entries.append((size, buf.getvalue()))
        else:
            entries.append((size, bmp_entry(img)))

    out = bytearray(struct.pack('<HHH', 0, 1, len(entries)))
    offset = 6 + 16 * len(entries)
    for size, blob in entries:
        out += struct.pack(
            '<BBBBHHII',
            0 if size >= 256 else size,
            0 if size >= 256 else size,
            0, 0, 1, 32, len(blob), offset,
        )
        offset += len(blob)
    for _, blob in entries:
        out += blob

    ico = os.path.join(ICONS, 'icon.ico')
    open(ico, 'wb').write(bytes(out))
    png = os.path.join(ICONS, 'icon.png')
    draw(512).save(png, format='PNG', optimize=True)

    print(f'icon.ico  {len(out):>7} bytes  {len(entries)} sizes: '
          + ', '.join(str(s) for s, _ in entries))
    print(f'icon.png  {os.path.getsize(png):>7} bytes  512x512')


if __name__ == '__main__':
    main()
