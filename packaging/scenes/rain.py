"""Draws the city rain scene: a city at night in the rain, seen from just above
a wet street, its towers receding into coloured haze.

    python3 packaging/scenes/rain.py
    (needs rsvg-convert, `brew install librsvg`, and macOS's sips)

Writes:
  packaging/scenes/rain.svg  the drawing
  src/scenes/rain.jpg        2560x1600, what the app shows

The city is rows of buildings, far to near, with haze lit by the streets
hanging between the rows. Every building lights its own windows: floor by
floor, in runs, the way rooms are really lit, and all the windows of a row that
share a colour go into one path. The street is the city mirrored, smeared
downwards and broken up, as wet asphalt does. The seed is fixed, so the output
is always the same.

The app draws falling rain and out-of-focus lights over this, and its sidebar,
cards and player bar cover the left, top and bottom, so the sky is left calm
and the bottom dark.
"""

import math
import random
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
W, H = 2560, 1600
SEED = 2049
STREET = 1182  # where the buildings meet the pavement
KERB = 1196  # where the pavement meets the wet road
AVENUE = 1330  # a street leading away from us: the brightest haze

INK = (7, 7, 16)  # the nearest walls
HAZE = (56, 38, 104)  # what the far city dissolves into, away from any light
# The lights that colour the haze, left to right: (x, reach, colour).
LIGHTS = [(330, 380, (26, 150, 196)), (900, 300, (124, 70, 214)), (1330, 330, (236, 62, 140)),
          (1800, 300, (236, 122, 84)), (2270, 360, (40, 132, 226))]
SKY = [(0, (6, 6, 17)), (0.14, (10, 9, 28)), (0.26, (19, 15, 46)), (0.38, (34, 24, 68)),
       (0.5, (50, 32, 90)), (0.62, (66, 38, 104)), (1, (66, 38, 104))]
# Window light: warm white, amber, cool white, teal, magenta, sodium, blue.
LAMPS = [(255, 216, 164), (255, 178, 98), (200, 228, 242), (128, 216, 232), (255, 112, 184),
         (255, 142, 62), (116, 152, 255)]
NEON = [(255, 56, 150), (60, 226, 255), (255, 170, 60), (255, 62, 74), (255, 190, 226),
        (84, 255, 196), (168, 112, 255)]
LEVELS = (1.0, 0.72, 0.46, 0.28)


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def rgb(c):
    return "#%02x%02x%02x" % tuple(max(0, min(255, round(v))) for v in c)


def lerp(a, b, t):
    return a + (b - a) * t


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


def ramp(keys, t, soft=0.05):
    """The colour at t along `keys` [(offset, colour)], with the corners
    between keys rounded off: a kink in a gradient shows up as a band."""
    def at(u):
        u = clamp(u, 0, 1)
        for (a, ca), (b, cb) in zip(keys, keys[1:]):
            if u <= b:
                return mix(ca, cb, (u - a) / (b - a))
        return keys[-1][1]
    taps = [at(t + soft * k / 4) for k in range(-4, 5)]
    return tuple(sum(c[i] for c in taps) / len(taps) for i in range(3))


def stops(colour, alpha=lambda t: 1, n=48):
    """n gradient stops sampling colour(t) and alpha(t)."""
    return "".join(
        '<stop offset="%.4f" stop-color="%s" stop-opacity="%.4f"/>' % (i / n, rgb(colour(i / n)), alpha(i / n))
        for i in range(n + 1)
    )


def bell(t, width):
    return math.exp(-((t / width) ** 2))


def ease(t):
    t = clamp(t, 0, 1)
    return t * t * (3 - 2 * t)


def box(x, y, w, h):
    return "M%.1f,%.1fh%.1fv%.1fh%.1fz" % (x, y, w, h, -w)


def haze_at(x):
    """The colour of the haze above x: each light tints what is near it."""
    c, total = HAZE, 1.0
    out = [c[0], c[1], c[2]]
    for lx, reach, col in LIGHTS:
        k = 1.6 * bell(x - lx, reach)
        total += k
        for i in range(3):
            out[i] += col[i] * k
    return tuple(v / total for v in out)


class Row:
    """One row of buildings, and everything that is drawn for it."""

    def __init__(self, n, depth, tops, widths, floor, blur, gap=None, lit=0.16):
        self.n, self.depth, self.tops, self.widths = n, depth, tops, widths
        self.floor, self.bay, self.blur, self.gap, self.litness = floor, floor * 0.86, blur, gap, lit
        self.scale = floor / 22
        self.walls = []  # silhouettes
        self.windows = {}  # colour -> the lit windows of that colour
        self.dark = []  # unlit windows: glass, a touch lighter than the wall
        self.signs = []  # neon and screens
        self.glows = []  # the light they throw into the rain
        self.seen = 0.34 + 0.66 * depth  # how much of a window's light gets through the haze

    def wall(self, x):
        return mix(mix(haze_at(x), HAZE, 0.4), INK, clamp(0.66 + 0.32 * self.depth, 0, 1))

    def light(self, lamp, level, d):
        key = rgb(mix(self.wall(AVENUE), LAMPS[lamp], level * self.seen))
        self.windows.setdefault(key, []).append(d)


def face(rng, row, x, y, w, h, kind, lamp, lit, squeeze=1.0):
    """The windows of one wall. Rooms are lit in runs along a floor, a floor
    can be all lit or all dark, and most of a building shares one kind of
    lamp. `squeeze` narrows the bays of a wall seen from the side."""
    fh = row.floor
    floors = int((h - fh * 0.3) / fh)
    if floors < 1 or w < row.bay * squeeze * 1.5:
        return
    wh = fh * rng.uniform(0.46, 0.62)
    stay = rng.uniform(0.45, 0.82)  # how likely the next room is lit like this one
    weights = (2, 4, 4, 3)
    if kind == "tall":
        bw = row.bay * squeeze * rng.uniform(0.62, 0.8)
        ww, wh = bw * 0.42, fh * 0.8
    else:
        bw = row.bay * squeeze * rng.uniform(0.9, 1.5)
        ww = bw * rng.uniform(0.5, 0.74)
    bays = max(1, int((w - bw * 0.4) / bw))
    ox = x + (w - bays * bw) / 2 + (bw - ww) / 2
    column = [rng.choice((0.25, 1, 1, 1, 1.8)) for _ in range(bays)]
    for i in range(floors):
        fy = y + fh * 0.45 + i * fh
        r = rng.random()
        p = lit * (0.06 if r < 0.2 else 4 if r > 0.93 else 1)
        # Shops and offices near the street keep their lights on.
        p *= 1 + 1.2 * ease((fy - (STREET - 9 * fh)) / (6 * fh)) * row.depth
        p = min(p, 0.94)
        if kind == "ribbon":
            cx = x + bw * 0.3
            while cx < x + w - bw * 0.8:
                seg = min(bw * rng.choice((1, 1, 2, 2, 3, 5)), x + w - bw * 0.3 - cx)
                if rng.random() < p:
                    c = lamp if rng.random() < 0.9 else rng.randrange(len(LAMPS))
                    row.light(c, rng.choices(LEVELS, weights)[0], box(cx, fy, seg - max(1, bw * 0.12), wh))
                elif row.depth > 0.55:
                    row.dark.append(box(cx, fy, seg - max(1, bw * 0.12), wh))
                cx += seg
            continue
        on = rng.random() < p
        for j in range(bays):
            if rng.random() > stay:
                on = rng.random() < min(0.95, p * column[j])
            d = box(ox + j * bw, fy, ww, wh)
            if on and row.depth > 0.7 and rng.random() < 0.3:
                d = box(ox + j * bw, fy + wh * rng.uniform(0.3, 0.6), ww, wh * 0.4)  # a blind half down
            if on:
                c = lamp if rng.random() < 0.86 else rng.randrange(len(LAMPS))
                row.light(c, rng.choices(LEVELS, weights)[0], d)
            elif row.depth > 0.55:
                row.dark.append(d)


GLOWS = {}  # the colours that glow: each gets a gradient that falls off softly


def soft(colour):
    key = rgb(colour)[1:]
    GLOWS[key] = colour
    return "url(#g%s)" % key


def glow(row, x, y, rx, ry, colour, strength):
    row.glows.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="%s" opacity="%.2f"/>'
                     % (x, y, rx * 1.5, ry * 1.5, soft(colour), strength))


def blade(rng, row, x, y, w, h):
    """A sign hung down the side of a building: a lit box, with a column of
    shapes on it where the writing would be."""
    col = rng.choice(NEON)
    hot = mix(col, (255, 255, 255), 0.25)
    out = ['<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" rx="%.1f" fill="%s"/>' % (x, y, w, h, w * 0.12, rgb(hot))]
    ink = rgb(mix(col, INK, 0.82)) if rng.random() < 0.6 else "#ffffff"
    cell = w * 1.12
    cy = y + w * 0.35
    while cy + cell < y + h - w * 0.2:
        s = w * 0.62
        cx, k = x + w / 2, rng.randrange(5)
        if k == 0:
            out.append('<circle cx="%.1f" cy="%.1f" r="%.1f" fill="%s"/>' % (cx, cy + s / 2, s / 2, ink))
        elif k == 1:
            out.append('<circle cx="%.1f" cy="%.1f" r="%.1f" fill="none" stroke="%s" stroke-width="%.1f"/>'
                       % (cx, cy + s / 2, s * 0.4, ink, s * 0.2))
        elif k == 2:
            out.append('<path d="%s%s" fill="%s"/>' % (box(cx - s / 2, cy, s, s * 0.34), box(cx - s / 2, cy + s * 0.6, s, s * 0.34), ink))
        elif k == 3:
            out.append('<path d="%s%s" fill="%s"/>' % (box(cx - s / 2, cy, s * 0.36, s), box(cx - s * 0.05, cy, s * 0.55, s), ink))
        else:
            out.append('<path d="M%.1f,%.1fl%.1f,%.1fh%.1fz" fill="%s"/>' % (cx, cy, s / 2, s, -s, ink))
        cy += cell
    row.signs.append("".join(out))
    glow(row, x + w / 2, y + h / 2, w * 3.2 + 26, h * 0.6 + 26, col, 0.3)
    return col


def tube(rng, row, x, y, s):
    """A neon tube bent into a simple figure: a coloured line with a hot core."""
    col = rng.choice(NEON)
    k = rng.choice((0, 0, 1, 1, 3, 4))
    if k == 0:
        d = '<circle cx="%.1f" cy="%.1f" r="%.1f"' % (x, y, s * 0.5)
    elif k == 1:
        d = '<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" rx="%.1f"' % (x - s * 0.8, y - s * 0.4, s * 1.6, s * 0.8, s * 0.2)
    elif k == 2:
        d = '<path d="M%.1f,%.1fl%.1f,%.1fl%.1f,%.1fl%.1f,%.1fl%.1f,%.1f"' % (
            x - s, y + s * 0.3, s * 0.5, -s * 0.6, s * 0.5, s * 0.6, s * 0.5, -s * 0.6, s * 0.5, s * 0.6)
    elif k == 3:
        d = '<path d="M%.1f,%.1fa%.1f,%.1f 0 0 1 %.1f,0M%.1f,%.1fh%.1f"' % (
            x - s * 0.6, y + s * 0.3, s * 0.6, s * 0.6, s * 1.2, x - s * 0.8, y + s * 0.5, s * 1.6)
    else:
        d = '<path d="M%.1f,%.1fh%.1fM%.1f,%.1fh%.1f"' % (x - s, y - s * 0.16, s * 2, x - s, y + s * 0.16, s * 2)
    width = max(1.6, s * 0.11)
    row.signs.append('%s fill="none" stroke="%s" stroke-width="%.1f" stroke-linecap="round" stroke-linejoin="round"/>'
                     '%s fill="none" stroke="%s" stroke-width="%.1f" stroke-linecap="round" stroke-linejoin="round"/>'
                     % (d, rgb(col), width, d, rgb(mix(col, (255, 255, 255), 0.7)), width * 0.4))
    glow(row, x, y, s * 2 + 20, s * 1.4 + 20, col, 0.3)


def screen(rng, row, x, y, w, h):
    """A big screen: two colours running into each other, and a shape or two."""
    k = rng.randrange(5)
    col = ((255, 60, 150), (60, 220, 255), (255, 150, 60), (90, 150, 255), (255, 120, 190))[k]
    out = ['<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" fill="url(#led%d)"/>' % (x, y, w, h, k)]
    pale = rgb(mix(col, (255, 255, 255), 0.75))
    m = rng.randrange(7)
    if m == 0:
        out.append('<circle cx="%.1f" cy="%.1f" r="%.1f" fill="%s" opacity=".4"/>' % (x + w * rng.uniform(0.3, 0.7), y + h * 0.5, h * 0.28, pale))
    elif m == 1:
        out.append('<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" fill="%s" opacity=".45"/>' % (x, y + h * 0.62, w, h * 0.38, pale))
    elif m == 2:
        out.append('<path d="M%.1f,%.1fL%.1f,%.1fL%.1f,%.1fL%.1f,%.1fz" fill="%s" opacity=".5"/>' % (
            x + w * 0.45, y, x + w, y, x + w, y + h, x + w * 0.75, y + h, pale))
    out.append('<ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.1f" fill="%s" opacity=".55"/>' % (
        x + w * rng.uniform(0.35, 0.65), y + h * 0.5, w * 0.5, h * 0.5, soft((255, 255, 255))))
    seams = "".join(box(x + w * i / 4, y, 0.7, h) for i in range(1, 4)) + box(x, y + h / 2, w, 0.7)
    out.append('<path d="%s" fill="%s" opacity=".22"/>' % (seams, rgb(mix(col, INK, 0.7))))
    row.signs.append("".join(out))
    glow(row, x + w / 2, y + h / 2, w * 0.9 + 20, h * 1.1 + 20, col, 0.4)
    glow(row, x + w / 2, y, w * 1.5 + 50, h * 2.2 + 50, col, 0.16)


def roof(rng, row, x, top, w, wall, tall=False):
    """What stands on a roof: plant rooms, water tanks, masts."""
    s = row.scale
    out = []
    if rng.random() < 0.7:
        pw, ph = w * rng.uniform(0.25, 0.6), row.floor * rng.uniform(0.7, 1.9)
        px = x + rng.uniform(0.05, 0.9) * (w - pw)
        out.append(box(px, top - ph, pw, ph + 1))
        if rng.random() < 0.4:
            out.append(box(px + pw * rng.uniform(0.1, 0.6), top - ph - row.floor * 0.6, pw * 0.3, row.floor * 0.7))
    if rng.random() < 0.3:  # a water tank on legs
        tw = 16 * s * rng.uniform(0.8, 1.3)
        tx = x + rng.uniform(0.05, 0.9) * (w - tw)
        out.append(box(tx, top - tw * 1.5, tw, tw * 1.05) + box(tx + tw * 0.1, top - tw * 0.5, tw * 0.1, tw * 0.5)
                   + box(tx + tw * 0.8, top - tw * 0.5, tw * 0.1, tw * 0.5))
    for _ in range(rng.choice((0, 0, 1, 1, 2, 3))):
        mh = rng.uniform(14, 62) * s * (1.7 if tall else 1)
        mx = x + rng.uniform(0.08, 0.92) * w
        out.append(box(mx, top - mh, max(0.9, 1.5 * s), mh))
        if rng.random() < 0.4:
            out.append(box(mx - 4 * s, top - mh * 0.7, 8 * s + 1.5 * s, max(0.8, 1.2 * s)))
    if rng.random() < 0.35:  # a railing along the edge
        out.append(box(x + 1, top - 3.5 * s, w - 2, max(0.7, s)))
        out.append("".join(box(x + 1 + i * 7 * s, top - 3.5 * s, max(0.6, 0.8 * s), 3.5 * s) for i in range(int((w - 2) / (7 * s)) + 1)))
    if out:
        row.walls.append('<path d="%s" fill="%s"/>' % ("".join(out), rgb(wall)))


def beacon(row, x, y, s=1.0):
    """The red light on top of anything tall."""
    row.signs.append('<circle cx="%.1f" cy="%.1f" r="%.1f" fill="#ff5a4a"/>' % (x, y, 2.2 * s))
    glow(row, x, y, 13 * s, 13 * s, (255, 60, 50), 0.45)


def building(rng, row, x, w, top, hero=False):
    """One building: its walls, roof, windows and signs."""
    s = row.scale
    h = STREET - top
    mid = x + w / 2
    wall = mix(row.wall(mid), haze_at(mid), rng.uniform(-0.03, 0.07))
    lamp = rng.choices(range(7), (5, 5, 5, 3, 0.5, 1.5, 0.7))[0]
    lit = row.litness * rng.choice((0.15, 0.5, 0.8, 1, 1, 1.4, 2.2, 3.4 if row.depth < 0.7 else 2.4))
    kind = rng.choices(("grid", "ribbon", "tall"), (5, 3, 2))[0]
    # The parts of the front, top down: (x, y, w, h). Taller ones step back.
    parts = [(x, top, w, h)]
    if hero:
        # A tower: a slab, or one that steps in as it rises, evenly or to one side.
        tiers = rng.choice((1, 2, 2, 3, 4))
        lean = rng.choice((0, 0.5, 0.5, 1))
        parts, inset, y0 = [], 0.0, top
        cuts = sorted(rng.uniform(0.06, 0.5) for _ in range(tiers - 1))
        widths = sorted((rng.uniform(0.08, 0.2) for _ in range(tiers - 1)), reverse=True)
        total = sum(widths)
        for k in range(tiers):
            y1 = top + h * cuts[k] if k < tiers - 1 else STREET
            parts.append((x + w * total * lean, y0, w * (1 - total), y1 - y0))
            y0 = y1
            if k < tiers - 1:
                total -= widths[k]
    elif h > 12 * row.floor and rng.random() < 0.4:
        inset, th = w * rng.uniform(0.1, 0.26), row.floor * rng.randint(2, 7)
        side = rng.choice((0, 0.5, 1))
        parts = [(x + inset * 2 * side, top, w - inset * 2, th), (x, top + th, w, h - th)]
    # A wall seen from the side, on the side that faces the middle of the view.
    side_w = 0
    if row.depth >= 0.3 and rng.random() < 0.75:
        side_w = w * rng.uniform(0.14, 0.3)
    turn = 1 if mid < AVENUE else -1
    glass = len(row.dark)
    for k, (px, py, pw, ph) in enumerate(parts):
        row.walls.append('<path d="%s" fill="%s"/>' % (box(px, py, pw, ph + 2), rgb(wall)))
        sw = side_w * pw / w
        fx, fw = (px, pw - sw) if turn > 0 else (px + sw, pw - sw)
        if sw:
            sx = px + pw - sw if turn > 0 else px
            # The side wall looks down the street, towards the light, so it is the paler one.
            row.walls.append('<path d="%s" fill="%s"/>' % (box(sx, py, sw, ph + 2), rgb(mix(wall, haze_at(mid), 0.07 + 0.05 * row.depth))))
            face(rng, row, sx, py, sw, ph, "tall" if kind == "tall" else "grid", lamp, lit * 0.8, 0.55)
        face(rng, row, fx, py, fw, ph, kind, lamp, lit)
        if k == 0:
            roof(rng, row, px, py, pw, wall, hero)
    if row.dark[glass:]:
        # Unlit glass picks up a little of whatever colour hangs in the air.
        row.walls.append('<path d="%s" fill="%s"/>' % ("".join(row.dark[glass:]), rgb(mix(wall, mix(haze_at(mid), (150, 160, 220), 0.4), rng.uniform(0.05, 0.15)))))
        del row.dark[glass:]
    px, py, pw, _ = parts[0]
    if hero or (h > 420 and rng.random() < 0.16):
        mast = rng.uniform(24, 70) * (1 if hero else 0.4)
        mx = px + pw * rng.choice((0.2, 0.5, 0.5, 0.8))
        row.walls.append('<path d="%s" fill="%s"/>' % (box(mx - 1, py - mast, 2, mast), rgb(wall)))
        beacon(row, mx, py - mast, 0.8 if hero else 0.6)
    if hero:
        if rng.random() < 0.4:  # light along the crown
            col = rng.choice(NEON)
            qx, qy, qw, qh = parts[0]
            row.signs.append('<rect x="%.1f" y="%.1f" width="%.1f" height="1.8" fill="%s" opacity=".8"/>' % (qx, qy + 1, qw, rgb(col)))
            glow(row, qx + qw / 2, qy, qw * 0.7, 20, col, 0.3)
        return
    if row.depth < 0.42:
        return
    # Signs: fewer and smaller the further away.
    chance = (row.depth - 0.3) * 1.25
    if rng.random() < 0.55 * chance and h > 120 * s:
        bw_, bh = rng.uniform(13, 22) * s, min(h * 0.6, rng.uniform(70, 210) * s)
        bx = x - bw_ * rng.uniform(0.2, 1) if rng.random() < 0.5 else x + w - bw_ * rng.uniform(0, 0.8)
        blade(rng, row, bx, top + rng.uniform(0.12, 0.4) * h, bw_, bh)
    if rng.random() < 0.34 * chance:
        tube(rng, row, x + w * rng.uniform(0.25, 0.75), top + rng.uniform(0.1, 0.45) * h + 20 * s, rng.uniform(14, 30) * s)
    if rng.random() < 0.17 * chance and w > 70 * s:
        sw_, sh = w * rng.uniform(0.3, 0.6), rng.uniform(26, 52) * s
        sx = x + (w - sw_) * rng.uniform(0.2, 0.8)
        if rng.random() < 0.5:  # on the roof, on a frame
            sy = top - sh - 9 * s
            row.walls.append('<path d="%s%s" fill="%s"/>' % (box(sx + sw_ * 0.15, sy, 2 * s, sh + 9 * s), box(sx + sw_ * 0.83, sy, 2 * s, sh + 9 * s), rgb(wall)))
        else:
            sy = top + rng.uniform(0.06, 0.3) * h
        screen(rng, row, sx, sy, sw_, sh)
    if rng.random() < 0.22 * chance:
        col = rng.choice(NEON)
        row.signs.append('<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" fill="%s" opacity=".9"/>' % (x + 1, top + 2 * s, w - 2, 2.2 * s, rgb(col)))
        glow(row, mid, top, w * 0.7, 30 * s, col, 0.25)
    if row.depth > 0.95:
        shops(rng, row, x, w, wall)


def shops(rng, row, x, w, wall):
    """The street level of the nearest row: lit shop windows under a fascia."""
    sh = row.floor * rng.uniform(1.5, 2.1)
    y = STREET - sh
    cx = x + 2
    out = []
    while cx < x + w - 9:
        seg = min(rng.uniform(16, 64), x + w - 2 - cx)
        r = rng.random()
        if r < 0.6:
            col = mix(rng.choice(LAMPS[:4] + NEON[:3]), (255, 255, 255), rng.uniform(0.1, 0.5))
            dim = rng.choice((0.3, 0.5, 0.7, 1))
            out.append('<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" fill="%s" opacity="%.2f"/>' % (cx, y + 5, seg - 2, sh - 6, rgb(col), dim))
            # Mullions, and whatever stands in the window.
            bars = "".join(box(cx + seg * t, y + 5, 1, sh - 6) for t in (rng.uniform(0.25, 0.4), rng.uniform(0.6, 0.75)))
            clutter = "".join(box(cx + rng.uniform(0.05, 0.85) * seg, STREET - 1 - hh, rng.uniform(2, 7), hh)
                              for hh in (rng.uniform(5, sh * 0.55) for _ in range(rng.randint(1, 5))))
            out.append('<path d="%s%s" fill="%s" opacity=".72"/>' % (bars, clutter, rgb(mix(wall, col, 0.12))))
            if rng.random() < 0.6:  # the fascia over it
                fc = rng.choice(NEON)
                out.append('<rect x="%.1f" y="%.1f" width="%.1f" height="3" fill="%s" opacity="%.2f"/>' % (cx, y, seg - 2, rgb(mix(fc, (255, 255, 255), 0.2)), rng.uniform(0.6, 1)))
                glow(row, cx + seg / 2, y, seg * 0.7, 14, fc, 0.3)
            glow(row, cx + seg / 2, STREET - sh * 0.3, seg * 0.75 + 14, sh * 0.9, col, 0.3 * dim)
        cx += seg
    row.signs.append("".join(out))


def lamps(rng, row):
    """Sodium street lamps along the pavement."""
    x = rng.uniform(40, 200)
    while x < W:
        if abs(x - AVENUE) > 60:
            hgt = rng.uniform(50, 58)
            row.walls.append('<path d="%s%s" fill="#06060c"/>' % (box(x, STREET - hgt, 1.6, hgt), box(x - 9, STREET - hgt, 10, 1.4)))
            row.signs.append('<ellipse cx="%.1f" cy="%.1f" rx="3.4" ry="1.5" fill="#ffe2b0"/>' % (x - 7, STREET - hgt + 2.2))
            glow(row, x - 7, STREET - hgt + 8, 36, 32, (255, 160, 70), 0.6)
            glow(row, x - 7, STREET - 2, 44, 8, (255, 150, 70), 0.45)
        x += rng.uniform(130, 230)


def people(rng):
    """People on the pavement under umbrellas, dark against the shop windows."""
    d = []
    x = rng.uniform(0, 40)
    while x < W:
        if abs(x - AVENUE) > 50 or rng.random() < 0.3:
            tall = rng.uniform(7.5, 9.5)
            y = STREET + rng.uniform(3, 9)
            d.append(box(x - 1.1, y - tall * 0.7, 2.2, tall * 0.7))
            d.append("M%.1f,%.1fa%.1f,%.1f 0 0 1 %.1f,0z" % (x - 3.4, y - tall * 0.72, 3.4, 2.4, 6.8))
        x += rng.choice((7, 12, 30, 60, 90, 150)) * rng.uniform(0.6, 1.4)
    return '<path d="%s" fill="#06060d"/>' % "".join(d)


def cars(rng):
    """A few cars at the far kerb: tail lights or headlights, and the streaks
    they lay on the road."""
    out, lights = [], []
    x = rng.uniform(100, 300)
    while x < W - 60:
        y = KERB + rng.uniform(5, 9)
        wide = rng.uniform(21, 25)
        out.append('<path d="M%.1f,%.1fh%.1fv-4q0,-1.6 -2.4,-1.9l-2.4,-3q-0.5,-0.7 -1.6,-0.7h%.1fq-1.1,0 -1.6,0.7l-2.4,3q-2.4,0.3 -2.4,1.9z" fill="#05050b"/>'
                   % (x, y, wide, -(wide - 12.8)))
        col, hot = ((255, 40, 40), "#ff8a70") if rng.random() < 0.6 else ((255, 236, 200), "#fff6e4")
        for lx in (x + 2.2, x + wide - 2.2):
            out.append('<ellipse cx="%.1f" cy="%.1f" rx="1.7" ry="1.1" fill="%s"/>' % (lx, y - 3.3, hot))
            lights.append('<ellipse cx="%.1f" cy="%.1f" rx="12" ry="9" fill="%s" opacity=".6"/>' % (lx, y - 3.3, soft(col)))
        reach = rng.uniform(60, 110)
        lights.append('<ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.0f" fill="%s" opacity=".34"/>' % (x + wide / 2, y + reach * 0.45, wide * 0.8, reach, soft(col)))
        x += rng.choice((60, 150, 260, 420, 520)) * rng.uniform(0.7, 1.3)
    return '<g filter="url(#b0_4)">%s</g><g style="mix-blend-mode:screen">%s</g>' % ("".join(out), "".join(lights))


def markings():
    """Lane lines, seen almost edge on."""
    d = []
    for y, dash, gap, thick in ((KERB + 30, 46, 70, 1.6), (KERB + 78, 110, 170, 2.6)):
        x = -30.0
        while x < W:
            d.append(box(x, y, dash, thick))
            x += dash + gap
    return '<path d="%s%s" fill="#b8a8d8" opacity=".13" filter="url(#b0_7)"/>' % ("".join(d), box(0, KERB + 4, W, 1.2))


def skyline(rng):
    """How tall a row stands along its length, 0..1: a few slow waves, so tall
    buildings come in clusters."""
    parts = [(rng.uniform(0.5, 1) / (k + 1), rng.uniform(260, 520) / (k + 1), rng.uniform(0, 6.3)) for k in range(3)]
    return lambda x: 0.5 + 0.3 * sum(a * math.sin(x / f + p) for a, f, p in parts)


def build(rng, row):
    line = skyline(rng)
    lo, hi = row.widths
    x = -80 - rng.uniform(0, hi)
    while x < W + 80:
        w = rng.uniform(lo, hi)
        if row.gap and x < row.gap[1] and x + w > row.gap[0]:
            if row.gap[0] - x > lo * 0.6:
                w = row.gap[0] - x  # fit up to the corner of the avenue
            else:
                x = row.gap[1]
                continue
        t = clamp(line(x + w / 2) + rng.uniform(-0.3, 0.3), 0, 1)
        # Lower towards the avenue, so the light down it shows.
        t *= 0.45 + 0.55 * ease(abs(x + w / 2 - AVENUE) / 420) if row.depth > 0.4 else 1
        top = lerp(row.tops[1], row.tops[0], t**1.3)
        top = STREET - round((STREET - top) / row.floor) * row.floor
        building(rng, row, x, w, top)
        x += w + (rng.uniform(3, 26) * row.scale if rng.random() < 0.3 else -rng.uniform(0, 3))


def draw(row):
    """The row as SVG: walls, dark glass, lit windows and their bloom, signs."""
    n = row.n
    lit = "".join('<path d="%s" fill="%s"/>' % ("".join(ds), c) for c, ds in sorted(row.windows.items()))
    out = "".join(row.walls)
    bloom = 2.5 if row.depth < 0.5 else 5
    out += '<g id="w%d">%s%s</g>' % (n, lit, "".join(row.signs))
    out += '<use xlink:href="#w%d" filter="url(#b%s)" opacity=".75" style="mix-blend-mode:screen"/>' % (n, str(bloom).replace(".", "_"))
    if row.depth > 0.4:
        out += '<use xlink:href="#w%d" filter="url(#b14)" opacity=".5" style="mix-blend-mode:screen"/>' % n
    if row.blur:
        out = '<g filter="url(#b%s)">%s</g>' % (str(row.blur).replace(".", "_"), out)
    if row.glows:
        out += '<g style="mix-blend-mode:screen">%s</g>' % "".join(row.glows)
    return out


def fog(n, strength, top):
    """Haze between two rows: thickest at street level, coloured by the lights
    under it."""
    return ('<mask id="fm%d" maskUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d"><rect width="%d" height="%d" '
            'fill="url(#fv%d)"/></mask><linearGradient id="fv%d" gradientUnits="userSpaceOnUse" x1="0" y1="%d" x2="0" y2="%d">%s'
            '</linearGradient><rect width="%d" height="%d" fill="url(#fogx)" mask="url(#fm%d)"/>'
            % (n, W, H, W, H, n, n, top, STREET, stops(lambda t: (255, 255, 255), lambda t: strength * ease(t) ** 1.4, 24), W, H, n))


def mist(rng, y0, y1, count, strength):
    """Rain hanging in the air between two rows: long, low banks of it."""
    out = []
    for _ in range(count):
        x = rng.uniform(-200, W + 200)
        tint = min(LIGHTS, key=lambda l: abs(l[0] - x))[2]
        out.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="%s" opacity="%.3f"/>' % (
            x, rng.uniform(y0, y1), rng.uniform(260, 700), rng.uniform(30, 90), soft(mix(mix(tint, HAZE, 0.45), (255, 255, 255), 0.12)),
            strength * rng.uniform(0.4, 1)))
    return "".join(out)


def wires():
    """A utility pole on our side of the road, out of focus, and its wires
    sagging away across the view."""
    px = 2366
    d = [box(px - 7, 548, 14, H), box(px - 66, 590, 132, 7), box(px - 52, 640, 104, 6), box(px - 5, 520, 10, 30)]
    for dx in (-60, -34, 34, 60):
        d.append(box(px + dx - 3, 578, 6, 12))
    for dx in (-46, 46):
        d.append(box(px + dx - 3, 629, 6, 11))
    d.append('M%d,700h26v64h-26z' % (px + 12))  # a transformer
    d.append(box(px + 7, 716, 6, 4) + box(px + 7, 748, 6, 4))
    lines = []
    for x0, y0, x1, y1, sag, wd in ((px - 60, 580, -40, 706, 96, 1.9), (px - 34, 580, -40, 742, 90, 1.9), (px - 46, 631, -40, 800, 84, 1.7),
                                    (px + 34, 580, W + 40, 600, 12, 1.9), (px + 60, 580, W + 40, 622, 12, 1.9), (px + 46, 631, W + 40, 664, 10, 1.7),
                                    (px, 690, -40, 874, 70, 3.0), (px, 690, W + 40, 716, 8, 3.0)):
        mx, my = (x0 + x1) / 2, (y0 + y1) / 2 + sag * 2 * abs(x1 - x0) / 2400
        lines.append('<path d="M%d,%d Q%.0f,%.0f %d,%d" stroke-width="%.1f"/>' % (x0, y0, mx, my, x1, y1, wd))
    return ('<g filter="url(#b1_1)"><path d="%s" fill="#05050c"/><g fill="none" stroke="#05050c">%s</g></g>' % ("".join(d), "".join(lines)))


def scene():
    rng = random.Random(SEED)
    blurs = (0.4, 0.7, 1.1, 1.6, 2.5, 5, 14, 30, 60, 90)
    defs = "".join(
        '<filter id="b%s" filterUnits="userSpaceOnUse" x="-100" y="-100" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="%s"/></filter>'
        % (str(b).replace(".", "_"), W + 200, H + 200, b)
        for b in blurs
    )
    defs += (
        '<linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="fogx" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        '<linearGradient id="lid" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="floor" gradientUnits="userSpaceOnUse" x1="0" y1="%d" x2="0" y2="%d">%s</linearGradient>'
        '<linearGradient id="sides" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        % (
            stops(lambda t: ramp(SKY, t, 0.08)),
            stops(lambda t: mix(haze_at(t * W), (255, 255, 255), 0.06), n=64),
            # Cloud over the tops of the towers.
            stops(lambda t: ramp(SKY, t, 0.08), lambda t: 1 - ease((t - 0.19) / 0.24) ** 0.8),
            KERB, H,
            stops(lambda t: (4, 4, 11), lambda t: 0.2 + 0.78 * ease(t / 0.52) ** 0.8),
            stops(lambda t: (3, 3, 10), lambda t: 0.5 * max(0, 1 - t / 0.25) ** 2 + 0.4 * max(0, (t - 0.82) / 0.18) ** 2),
        )
    )
    leds = (((255, 70, 150), (150, 70, 255)), ((70, 230, 255), (60, 110, 255)), ((255, 190, 90), (255, 70, 90)),
            ((150, 226, 255), (70, 90, 240)), ((255, 150, 200), (255, 180, 90)))
    defs += "".join('<linearGradient id="led%d" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="%s"/>'
                    '<stop offset="1" stop-color="%s"/></linearGradient>' % (i, rgb(a), rgb(b)) for i, (a, b) in enumerate(leds))
    defs += "".join(
        '<filter id="grain%d" filterUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="0.9" '
        'numOctaves="2" seed="%d" result="n"/><feColorMatrix in="n" type="matrix" values="1 0 0 0 0 1 0 0 0 0 '
        '1 0 0 0 0 0 0 0 0 1" result="g"/><feComposite in="SourceGraphic" in2="g" operator="arithmetic" '
        'k1="0" k2="1" k3="%.3f" k4="%.4f"/></filter>' % (i, W, H, 7 + i, k, -k / 2)
        for i, k in enumerate((0.026, 0.011))
    )
    # The wet road: what it mirrors is pushed sideways by a streaky noise, then
    # smeared downwards.
    defs += (
        '<filter id="wet" filterUnits="userSpaceOnUse" x="0" y="%d" width="%d" height="%d" color-interpolation-filters="sRGB">'
        '<feTurbulence type="fractalNoise" baseFrequency="0.003 0.05" numOctaves="2" seed="3" result="n"/>'
        '<feDisplacementMap in="SourceGraphic" in2="n" scale="16" xChannelSelector="R" yChannelSelector="G" result="d"/>'
        '<feGaussianBlur in="d" stdDeviation="2 16"/></filter>'
        '<filter id="streak" filterUnits="userSpaceOnUse" x="0" y="%d" width="%d" height="%d" color-interpolation-filters="sRGB">'
        '<feTurbulence type="fractalNoise" baseFrequency="0.004 0.07" numOctaves="2" seed="5" result="n"/>'
        '<feDisplacementMap in="SourceGraphic" in2="n" scale="12" xChannelSelector="R" yChannelSelector="G" result="d"/>'
        '<feGaussianBlur in="d" stdDeviation="2 30"/></filter>'
        '<filter id="dull" filterUnits="userSpaceOnUse" x="0" y="%d" width="%d" height="%d" color-interpolation-filters="sRGB">'
        '<feTurbulence type="fractalNoise" baseFrequency="0.0025 0.08" numOctaves="3" seed="11"/>'
        '<feColorMatrix type="matrix" values="0 0 0 0 0.02 0 0 0 0 0.02 0 0 0 0 0.05 1.7 0 0 0 -0.72"/></filter>'
        '<clipPath id="road"><rect y="%d" width="%d" height="%d"/></clipPath>'
        % (KERB - 80, W, H - KERB + 80, KERB - 140, W, H - KERB + 140, KERB, W, H - KERB, KERB, W, H - KERB)
    )

    def blob(x, y, rx, ry, colour, a):
        return '<ellipse cx="%d" cy="%d" rx="%d" ry="%d" fill="%s" opacity="%.2f"/>' % (x, y, rx, ry, soft(colour), a)

    sky = '<g id="sky" filter="url(#grain0)"><rect width="%d" height="%d" fill="url(#sky)"/><g>%s</g></g>' % (
        W, H, "".join((
            blob(AVENUE, 1040, 2000, 560, (150, 50, 130), 0.55), blob(AVENUE + 60, 1080, 800, 380, (240, 110, 120), 0.4),
            blob(380, 1060, 900, 420, (30, 120, 180), 0.55), blob(2250, 1060, 850, 430, (40, 96, 190), 0.45),
            blob(1820, 1090, 640, 340, (220, 110, 80), 0.38), blob(900, 1050, 700, 420, (100, 60, 190), 0.35),
            # The cloud base, lit unevenly from below.
            blob(700, 560, 900, 150, (96, 52, 132), 0.16), blob(1700, 500, 1000, 140, (104, 50, 120), 0.14),
            blob(2300, 620, 700, 130, (44, 70, 150), 0.16), blob(1200, 430, 800, 110, (6, 6, 17), 0.3),
            blob(300, 660, 700, 120, (30, 90, 140), 0.16), blob(2000, 380, 700, 90, (6, 6, 17), 0.25))))

    # depth 0 far .. 1 near; tops are (highest, lowest) roof lines.
    rows = [
        Row(0, 0.0, (660, 880), (20, 60), 3.4, 1.6, lit=0.12),
        Row(1, 0.14, (620, 900), (26, 76), 4.2, 1.6, lit=0.13),
        Row(2, 0.28, (600, 920), (34, 96), 5.2, 1.1, lit=0.14),
        Row(3, 0.44, (660, 950), (44, 120), 6.6, 0.7, lit=0.15),
        Row(4, 0.6, (720, 990), (56, 150), 8.4, 0.7, gap=(1300, 1366), lit=0.15),
        Row(5, 0.8, (760, 1046), (70, 180), 10.6, 0.4, gap=(1282, 1384), lit=0.13),
        Row(6, 1.0, (836, 1098), (84, 210), 13.4, 0.4, gap=(1262, 1400), lit=0.1),
    ]
    # The towers that go up into the cloud: (row, x, width, top).
    heroes = [(1, 1030, 70, 540), (2, 650, 110, 430), (3, 1600, 128, 372), (1, 1840, 84, 470), (2, 2180, 104, 452),
              (1, 250, 80, 520), (0, 1408, 56, 560), (0, 820, 50, 590), (2, 1990, 90, 560), (0, 2420, 54, 580)]
    city = []
    for row in rows:
        build(rng, row)
        for n, x, w, top in heroes:
            if n == row.n:
                row.litness *= 1.6
                building(rng, row, x, w, top, hero=True)
                row.litness /= 1.6
        if row.n == 6:
            lamps(rng, row)
        city.append(draw(row))
        city.append(fog(row.n, 0.4 - 0.045 * row.n, 560 + 60 * row.n))
        if row.n < 5:
            city.append(mist(rng, 760 + 40 * row.n, 1000 + 30 * row.n, 7, 0.3 - 0.04 * row.n))
        if row.n == 3:
            city.append('<rect width="%d" height="%d" fill="url(#lid)"/>' % (W, H))
    # Light at the mouth of the avenue.
    city.append('<g style="mix-blend-mode:screen">%s%s</g>' % (
        blob(AVENUE, STREET - 60, 260, 240, (255, 110, 150), 0.5), blob(AVENUE, STREET - 14, 110, 60, (255, 196, 150), 0.6)))
    city.append(people(rng))
    # The pavement, catching the shop light.
    city.append('<rect y="%d" width="%d" height="%d" fill="#0b0a16"/>' % (STREET, W, KERB - STREET + 2))
    city.append('<rect y="%d" width="%d" height="%d" fill="url(#fogx)" opacity=".28"/>' % (STREET, W, KERB - STREET))

    # Mirrored and drawn out: on a wet road a light becomes a long streak.
    mirror = 'transform="translate(0,%d) scale(1,-2.2)"' % (3.2 * KERB)
    long = 'transform="translate(0,%d) scale(1,-3.6)"' % (4.6 * KERB)
    road = (
        '<g clip-path="url(#road)"><rect y="%d" width="%d" height="%d" fill="#07070f"/>'
        '<g filter="url(#wet)" opacity=".85"><use xlink:href="#city" %s/></g>'
        '<g filter="url(#streak)" style="mix-blend-mode:screen"><g %s><use xlink:href="#w6"/><use xlink:href="#w6"/><use xlink:href="#w6"/><use xlink:href="#w5"/><use xlink:href="#w5"/></g></g>'
        '<rect y="%d" width="%d" height="%d" filter="url(#dull)"/>'
        '%s<rect y="%d" width="%d" height="%d" fill="url(#floor)"/></g>'
        '<rect y="%d" width="%d" height="2" fill="#05050b" opacity=".8"/>'
        % (KERB, W, H - KERB, mirror, long, KERB, W, H - KERB, markings() + cars(rng), KERB, W, H - KERB, KERB - 1, W)
    )
    defs += "".join('<radialGradient id="g%s">%s</radialGradient>' % (
        k, stops(lambda t: c, lambda t: (0.7 * bell(t, 0.34) + 0.3 * bell(t, 0.62)) * (1 - t**4), 24)) for k, c in sorted(GLOWS.items()))
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="%d" height="%d" '
        'viewBox="0 0 %d %d"><defs>%s</defs><g filter="url(#grain1)"><g id="city">%s%s</g>%s%s'
        '<rect width="%d" height="%d" fill="url(#sides)"/></g></svg>'
        % (W, H, W, H, defs, sky, "".join(city), road, wires(), W, H)
    )


def main():
    svg = Path(__file__).resolve().parent / "rain.svg"
    svg.write_text(scene())
    jpg = ROOT / "src" / "scenes" / "rain.jpg"
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "rain.png"
        subprocess.run(["rsvg-convert", "-w", str(W), "-h", str(H), "-o", str(png), str(svg)], check=True)
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", str(png), "--out", str(jpg)],
            check=True, stdout=subprocess.DEVNULL,
        )
    print("%s  %d KB  (svg %d KB)" % (jpg.relative_to(ROOT), jpg.stat().st_size // 1024, svg.stat().st_size // 1024))


if __name__ == "__main__":
    main()
