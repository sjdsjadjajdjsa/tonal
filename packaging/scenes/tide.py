"""Draws the Low tide scene: a still sea at night under a small moon, a far
headland, and the wet sand of a low-tide beach in front.

    python3 packaging/scenes/tide.py
    (needs rsvg-convert, `brew install librsvg`, and macOS's sips)

Writes:
  packaging/scenes/tide.svg  the drawing
  src/scenes/tide.jpg        2560x1600, what the app shows

The water is built from thousands of small ripples laid out in perspective:
short and fine at the horizon, long and loose near the shore, and silver where
they fall under the moon. The sand is a mirror for the same sky: a sheen where
the last wave drew back, tide pools, and the moon's light smeared down it. The
seed is fixed, so the output is always the same.

The app draws glints on the water and sparkles over this, and its sidebar,
cards and player bar cover the left, top and bottom, so the sky is left clean
and the bottom dark.
"""

import math
import random
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
W, H = 2560, 1600
SEED = 428
HORIZON = 800
BLEED = 128  # drawn past every edge and cropped off, so blurs don't fade out at the frame
MOON_X, MOON_Y, MOON_R = 1490, 566, 15

INK = (3, 9, 18)
SILVER = (214, 232, 242)
# The sky from the top of the picture down to the horizon.
SKY = [(0, (4, 9, 22)), (0.22, (5, 15, 35)), (0.45, (8, 26, 52)), (0.66, (12, 42, 72)),
       (0.84, (22, 66, 96)), (0.95, (38, 92, 118)), (1, (52, 110, 132))]
# The sea from the horizon down to the bottom of the picture: bright where it
# mirrors the low sky, dark where we look down into it, teal in the shallows.
SEA = [(0, (50, 104, 126)), (0.025, (36, 84, 108)), (0.09, (20, 58, 84)), (0.22, (12, 42, 66)),
       (0.36, (11, 44, 66)), (0.48, (14, 54, 72)), (0.7, (14, 50, 66)), (1, (10, 36, 50))]
SAND = [(0, (23, 43, 57)), (0.3, (17, 33, 46)), (0.6, (10, 21, 31)), (1, (4, 10, 18))]


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def rgb(c):
    return "#%02x%02x%02x" % tuple(max(0, min(255, round(v))) for v in c)


def lerp(a, b, t):
    return a + (b - a) * t


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


def ease(t):
    t = clamp(t, 0, 1)
    return t * t * (3 - 2 * t)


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


def poly(pts):
    return "M" + "L".join("%.1f,%.1f" % p for p in pts) + "Z"


def smooth(pts):
    """A closed Catmull-Rom curve through pts, as cubic beziers."""
    n = len(pts)
    d = ["M%.1f,%.1f" % pts[0]]
    for i in range(n):
        p0, p1, p2, p3 = pts[i - 1], pts[i], pts[(i + 1) % n], pts[(i + 2) % n]
        c1 = (p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6)
        c2 = (p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6)
        d.append("C%.1f,%.1f %.1f,%.1f %.1f,%.1f" % (c1 + c2 + p2))
    return "".join(d) + "Z"


def lens(x, y, half, thick):
    """A ripple: a sliver pointed at both ends."""
    return "M%.1f,%.1fQ%.1f,%.1f %.1f,%.1fQ%.1f,%.1f %.1f,%.1fZ" % (
        x - half, y, x, y - thick, x + half, y, x, y + thick, x - half, y)


class Noise:
    """Smooth 1-D noise, a few octaves deep."""

    def __init__(self, rng, octaves=4):
        self.tables = [[rng.uniform(-1, 1) for _ in range(257)] for _ in range(octaves)]

    def __call__(self, x):
        total, amp = 0.0, 1.0
        for table in self.tables:
            i = math.floor(x)
            f = ease(x - i)
            total += amp * lerp(table[i % 257], table[(i + 1) % 257], f)
            x, amp = x * 2.07, amp * 0.5
        return total


def shore(x):
    """Where the sea ends and the sand begins: nearer us on the left, with the
    shallow scallops a small wave leaves."""
    return (1088 + 150 * math.exp(-x / 1100) + 15 * math.sin(x / 310 + 1.0) + 7 * math.sin(x / 127 + 2.2)
            + 3 * math.sin(x / 53 + 0.4))


def depth(x, y):
    """0 at the horizon, 1 at the shore."""
    return clamp((y - HORIZON) / (shore(x) - HORIZON), 0, 1)


def band(lo, hi, step=16):
    """The strip of the picture between shore+lo and shore+hi."""
    xs = range(-240, W + 241, step)
    return poly([(x, shore(x) + lo) for x in xs] + [(x, shore(x) + hi) for x in reversed(xs)])


def headland(rng, tip, edge, height, base, ink, haze, name, stacks=()):
    """A cliffed headland running from its tip out of the side of the picture,
    with a sea stack or two standing off it. It pales into haze at the water."""
    noise = Noise(rng, 5)
    side = 1 if edge > tip else -1
    span = abs(edge - tip)
    pts = [(tip - side * 6, base)]
    n = int(span / 5)
    for i in range(n + 1):
        u = i / n
        x = tip + side * span * u
        # A steep seaward face, then the top rolling back inland.
        face = ease(u / 0.09) ** 0.8
        top = 0.62 + 0.38 * ease((u - 0.1) / 0.75) + 0.1 * noise(u * 3.1 + 5)
        crag = 0.035 * noise(u * 26) + 0.012 * noise(u * 90)
        pts.append((x, base - height * max(0, face * (top + crag))))
    pts.append((edge + side * 260, base - height * 1.0))
    pts.append((edge + side * 260, base))
    d = [poly(pts)]
    for off, tall, wide in stacks:
        cx = tip - side * off
        rock = [(cx - wide * 0.62, base)]
        for i in range(9):
            u = i / 8
            lean = 0.12 * wide
            rock.append((cx - wide * 0.5 + wide * u + lean * (1 - abs(u * 2 - 1)),
                         base - tall * (math.sin(math.pi * clamp(u * 1.08, 0, 1)) ** 0.45)
                         * (1 + 0.1 * noise(u * 5 + off))))
        rock.append((cx + wide * 0.62, base))
        d.append(poly(rock))
    grad = (
        '<linearGradient id="%s" gradientUnits="userSpaceOnUse" x1="0" y1="%.0f" x2="0" y2="%.0f">'
        '<stop offset="0" stop-color="%s"/><stop offset=".55" stop-color="%s"/><stop offset="1" stop-color="%s"/>'
        '</linearGradient>' % (name, base - height, base, rgb(ink), rgb(mix(ink, haze, 0.18)),
                               rgb(mix(ink, haze, 0.5)))
    )
    return grad, "".join(d), pts


def sea(rng):
    """The surface of the water: long swells, then ripples in perspective."""
    out = []
    # Swells: long, low bands of lighter and darker water.
    swells = []
    for _ in range(46):
        t = rng.random() ** 1.5
        x = rng.uniform(-200, W + 200)
        y = lerp(HORIZON + 6, shore(clamp(x, 0, W)) - 10, t)
        rx = rng.uniform(260, 900) * (0.45 + 0.8 * t)
        ry = 1.2 + 9 * t * rng.uniform(0.6, 1.3)
        if rng.random() < 0.5:
            swells.append('<ellipse cx="%.0f" cy="%.1f" rx="%.0f" ry="%.1f" fill="#04101e" opacity="%.2f"/>'
                          % (x, y, rx, ry, rng.uniform(0.12, 0.3)))
        else:
            swells.append('<ellipse cx="%.0f" cy="%.1f" rx="%.0f" ry="%.1f" fill="#5c9cb4" opacity="%.2f"/>'
                          % (x, y, rx, ry, rng.uniform(0.05, 0.13)))
    out.append('<g filter="url(#b3)">%s</g>' % "".join(swells))

    # Ripples: each a dark trough with a lighter crest riding above it.
    dark, light = [], []
    for _ in range(6000):
        t = rng.random() ** 1.9  # crowded towards the horizon, as perspective has it
        x = rng.uniform(-200, W + 200)
        y = lerp(HORIZON + 2, shore(clamp(x, 0, W)) - 4, t)
        half = (5 + 70 * t) * rng.uniform(0.5, 1.6)
        thick = (0.35 + 2.3 * t) * rng.uniform(0.6, 1.3)
        dark.append((t, lens(x, y, half, thick)))
        if rng.random() < 0.6:
            light.append((t, lens(x + rng.uniform(-0.3, 0.3) * half, y - thick * 1.5, half * 0.8, thick * 0.6)))
    for k in range(4):
        lo, hi = k / 4, (k + 1) / 4
        out.append('<path d="%s" fill="#030d1a" opacity="%.2f"/>'
                   % ("".join(p for t, p in dark if lo <= t < hi), 0.2 + 0.07 * k))
        out.append('<path d="%s" fill="#78b4c8" opacity="%.2f"/>'
                   % ("".join(p for t, p in light if lo <= t < hi), 0.11 + 0.03 * k))
    return "".join(out)


def moonpath(rng):
    """The moon's road on the water: a narrow bright seam at the horizon,
    breaking into loose silver ripples as it comes towards us."""
    foot = shore(MOON_X)
    out = []
    # The light under the ripples.
    glow = []
    for i in range(40):
        t = (i + 0.5) / 40
        y = lerp(HORIZON, foot, t)
        glow.append('<ellipse cx="%d" cy="%.1f" rx="%.0f" ry="%.1f" fill="#9cc8d8" opacity="%.3f"/>'
                    % (MOON_X, y, 40 + 130 * t, 7 + 6 * t, 0.26 * (1 - 0.5 * t)))
    out.append('<g filter="url(#b60)">%s</g>' % "".join(glow))
    out.append('<ellipse cx="%d" cy="%d" rx="250" ry="5" fill="#c6e4ee" opacity=".5" filter="url(#b8)"/>'
               % (MOON_X, HORIZON + 5))
    # The swell breaks the road into brighter and dimmer stretches.
    swell = Noise(rng, 3)
    groups = {}
    for _ in range(3400):
        t = rng.random() ** 1.45
        y = lerp(HORIZON + 1.5, foot - 3, t)
        spread = 14 + 120 * t**0.9
        off = rng.gauss(0, 1)
        if abs(off) > 2.6:
            continue
        x = MOON_X + off * spread
        lit = bell(off, 1.25) * (0.5 + 0.5 * clamp(0.55 + 1.1 * swell(t * 13), 0, 1))
        if rng.random() > 0.3 + 0.7 * lit:
            continue
        half = (3 + 34 * t) * rng.uniform(0.45, 1.5)
        thick = (0.45 + 2.0 * t) * rng.uniform(0.6, 1.25)
        level = min(4, int(lit * 5))
        groups.setdefault(level, []).append(lens(x, y, half, thick))
    for level, paths in sorted(groups.items()):
        out.append('<path d="%s" fill="%s" opacity="%.2f"/>'
                   % ("".join(paths), rgb(mix((130, 184, 204), (236, 246, 250), level / 4)), 0.26 + 0.16 * level))
    return "".join(out)


def pool(rng, x, y, rx, sky, lit):
    """A tide pool: still water lying in a runnel of the sand, a few long
    slivers run together, mirroring the sky. Under it, the shadow of its
    near bank; on it, if the moon stands over it, a little of the moon."""
    ry = rx * rng.uniform(0.032, 0.05)
    water, bank, shine = [], [], []
    for _ in range(rng.randint(4, 7)):
        px = x + rng.uniform(-0.55, 0.55) * rx
        py = y + rng.uniform(-0.7, 0.7) * ry
        half = rx * rng.uniform(0.35, 0.75)
        thick = ry * rng.uniform(0.7, 1.5)
        water.append(lens(px, py, half, thick))
        bank.append(lens(px, py + thick * 0.5 + 1, half * 1.02, thick))
    for _ in range(int(9 * lit)):
        shine.append(lens(x + rng.uniform(-0.4, 0.4) * rx, y + rng.uniform(-0.6, 0.6) * ry,
                          rx * rng.uniform(0.08, 0.22), rng.uniform(0.6, 1.4)))
    return (
        '<path d="%s" fill="#02070f" opacity=".45" filter="url(#b1_5)"/>' % "".join(bank)
        + '<path d="%s" fill="%s" opacity=".8" filter="url(#b0_8)"/>' % ("".join(water), rgb(sky))
        + ('<path d="%s" fill="#d6ecf2" opacity=".5"/>' % "".join(shine) if shine else "")
    )


def beach(rng):
    """The wet sand: its sheen, ripple marks, pools, a few stones, and the
    moon's light smeared down it."""
    out = []
    xs = range(-240, W + 241, 16)
    out.append('<path d="%s" fill="url(#sand)"/>'
               % poly([(x, shore(x)) for x in xs] + [(W + 240, H + 200), (-240, H + 200)]))
    # The film of water the last wave left: a mirror for the low sky.
    out.append('<g filter="url(#b30)"><path d="%s" fill="#4a8ea6" opacity=".55"/>'
               '<path d="%s" fill="#3c7c94" opacity=".35"/></g>' % (band(0, 46), band(30, 150)))
    out.append('<path d="%s" fill="#66a8bc" opacity=".3" filter="url(#b8)"/>' % band(2, 22))

    # The moon on the wet sand.
    foot = shore(MOON_X)
    smear = []
    for i in range(24):
        t = (i + 0.5) / 24
        smear.append('<ellipse cx="%d" cy="%.0f" rx="%.0f" ry="16" fill="#a8d0de" opacity="%.3f"/>'
                     % (MOON_X, foot + 6 + 300 * t, 120 + 90 * t, 0.2 * (1 - t) ** 1.3))
    out.append('<g filter="url(#b30)">%s</g>' % "".join(smear))

    # Standing water too thin to have an edge: broad, soft patches of shine.
    sheets = []
    for _ in range(14):
        x = rng.uniform(300, W)
        t = rng.random()
        sheets.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="#3a7c96" opacity="%.2f"/>'
                      % (x, shore(x) + 50 + 260 * t, rng.uniform(180, 520) * (0.6 + 0.6 * t), 5 + 16 * t,
                         rng.uniform(0.1, 0.24) * (1 - 0.5 * t)))
    out.append('<g filter="url(#b8)">%s</g>' % "".join(sheets))

    # Ripple marks, running along the shore.
    dark, light = [], []
    for _ in range(1120):
        x = rng.uniform(-300, W + 300)
        t = rng.random() ** 1.2
        y = shore(clamp(x, 0, W)) + 10 + 330 * t
        half = (30 + 150 * t) * rng.uniform(0.5, 1.5)
        thick = (0.8 + 2.6 * t) * rng.uniform(0.6, 1.2)
        dark.append(lens(x, y, half, thick))
        near = bell((x - MOON_X) / (240 + 120 * t), 1)
        if rng.random() < 0.35 + 0.5 * near:
            light.append((near, lens(x + rng.uniform(-10, 10), y - thick * 1.6, half * 0.8, thick * 0.55)))
    out.append('<path d="%s" fill="#02070f" opacity=".22"/>' % "".join(dark))
    out.append('<path d="%s" fill="#5a98b0" opacity=".13"/>' % "".join(p for n, p in light if n < 0.5))
    out.append('<path d="%s" fill="#b4d8e4" opacity=".24"/>' % "".join(p for n, p in light if n >= 0.5))

    # Tide pools, larger the nearer they lie.
    spots = [(890, 118, 200), (1430, 92, 150), (1650, 186, 270), (2030, 116, 190), (1130, 214, 250),
             (2300, 66, 100), (640, 72, 110), (1255, 46, 76), (1850, 44, 64), (2330, 205, 240)]
    for n, (x, off, rx) in enumerate(spots):
        y = shore(x) + off
        lit = bell((x - MOON_X) / 300, 1)
        fade = 1 - 0.55 * clamp(off / 280, 0, 1)
        sky = mix(mix((50, 104, 126), (18, 46, 64), 1 - fade), (120, 176, 196), 0.45 * lit * fade)
        out.append(pool(rng, x, y, rx, sky, lit * fade))

    # A few stones, each with its reflection in the wet sand.
    for x, off, size in [(1010, 96, 12), (1046, 102, 6), (1810, 150, 15), (1846, 158, 7), (2180, 44, 7),
                         (745, 128, 9)]:
        y = shore(x) + off
        k = 9
        pts = []
        for i in range(k):
            a = math.pi + math.pi * i / (k - 1)
            r = size * (1 + rng.uniform(-0.14, 0.14))
            pts.append((x + r * 1.5 * math.cos(a), y + r * 0.72 * math.sin(a)))
        mirror = [(px, y + (y - py) * 0.75) for px, py in pts]
        out.append('<path d="%s" fill="#02060d" opacity=".45" filter="url(#b1_5)"/>' % smooth(mirror + [(x, y)]))
        out.append('<path d="%s" fill="#040b15"/>' % smooth(pts + [(x + size * 1.3, y + size * 0.12),
                                                                    (x - size * 1.3, y + size * 0.12)]))
        out.append('<path d="%s" fill="#7fb0c4" opacity=".4"/>' % lens(
            x + (MOON_X - x) / 1200 * size, y - size * 0.6, size * 0.6, size * 0.09))
    return "".join(out)


def foam(rng):
    """The edge of the sea: a small wave spending itself on the sand, the lace
    of foam it pushes ahead, and the line of the one before."""
    out = []
    noise = Noise(rng, 4)
    xs = range(-240, W + 241, 6)
    # A low wave a little way out: a dark face under a thin bright crest.
    def crest(x):
        return shore(x) - 44 - 12 * math.exp(-x / 900) + 5 * math.sin(x / 170 + 2)

    out.append('<path d="%s" fill="#051424" opacity=".5" filter="url(#b3)"/>' % poly(
        [(x, crest(x) + 1) for x in xs] + [(x, crest(x) + 9 + 3 * noise(x / 90)) for x in reversed(xs)]))
    out.append('<path d="%s" fill="#a8d0de" opacity=".5" filter="url(#b0_8)"/>' % poly(
        [(x, crest(x) - 0.1 - 2.6 * max(0, 0.15 + noise(x / 210 + 9))) for x in xs]
        + [(x, crest(x) + 0.3) for x in reversed(xs)]))
    # The foam line itself: a hairline that swells into foam here and there.
    def body(x):
        return clamp(0.5 + 1.1 * noise(x / 260 + 20), 0.04, 1)

    top = [(x, shore(x) - 0.5 - 2.3 * body(x) * max(0, 0.3 + noise(x / 23 + 3))) for x in xs]
    low = [(x, shore(x) + 0.4 + 2.2 * body(x) * max(0, 0.3 + noise(x / 31 + 40))) for x in reversed(xs)]
    out.append('<path d="%s" fill="#bfe0ea" opacity=".3" filter="url(#b3)"/>' % poly(top + low))
    out.append('<path d="%s" fill="#e2f1f5" opacity=".74" filter="url(#b0_6)"/>' % poly(top + low))
    # Lace trailing back into the water behind it.
    lace = []
    for _ in range(520):
        x = rng.uniform(-100, W + 100)
        back = rng.random() ** 1.6 * 26
        lace.append(lens(x, shore(x) - 5 - back, rng.uniform(8, 34), rng.uniform(0.5, 1.3)))
    out.append('<path d="%s" fill="#cfe8ee" opacity=".3"/>' % "".join(lace))
    # Where the wave before reached: a faint line further up the sand.
    old = [(x, shore(x) + 30 + 9 * noise(x / 330 + 70)) for x in xs]
    out.append('<path d="%s" fill="#8fc0d0" opacity=".2" filter="url(#b0_8)"/>' % poly(
        old + [(x, y + 1.6) for x, y in reversed(old)]))
    return "".join(out)


def scene():
    rng = random.Random(SEED)
    blurs = (0.6, 0.8, 1.5, 3, 8, 30, 60)
    defs = "".join(
        '<filter id="b%s" filterUnits="userSpaceOnUse" x="-300" y="-300" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="%s"/></filter>'
        % (str(b).replace(".", "_"), W + 600, H + 600, b)
        for b in blurs
    )
    defs += (
        '<linearGradient id="sky" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="%d">%s</linearGradient>'
        '<linearGradient id="sea" gradientUnits="userSpaceOnUse" x1="0" y1="%d" x2="0" y2="%d">%s</linearGradient>'
        '<linearGradient id="sand" gradientUnits="userSpaceOnUse" x1="0" y1="1090" x2="0" y2="1560">%s'
        '</linearGradient>'
        '<radialGradient id="halo">%s</radialGradient>'
        '<radialGradient id="corona">%s</radialGradient>'
        '<radialGradient id="moon" cx=".44" cy=".42" r=".62">%s</radialGradient>'
        '<linearGradient id="floor" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="sides" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        % (
            HORIZON, stops(lambda t: ramp(SKY, t, 0.08), n=64),
            HORIZON, H, stops(lambda t: ramp(SEA, t, 0.03), n=64),
            stops(lambda t: ramp(SAND, t, 0.08)),
            stops(lambda t: (84, 146, 180), lambda t: (0.24 * bell(t, 0.3) + 0.12 * bell(t, 0.62)) * (1 - t) ** 1.5, 96),
            stops(lambda t: mix((226, 240, 248), (128, 182, 208), t**0.5),
                  lambda t: (0.7 * bell(t, 0.1) + 0.22 * bell(t, 0.36)) * (1 - t) ** 1.5, 96),
            stops(lambda t: mix((252, 252, 246), (206, 222, 230), t**2.2), n=12),
            stops(lambda t: (2, 6, 13), lambda t: 0.94 * ease(t) ** 0.85),
            stops(lambda t: (2, 6, 13), lambda t: 0.5 * max(0, 1 - t / 0.28) ** 2 + 0.3 * max(0, (t - 0.8) / 0.2) ** 2),
        )
    ) + "".join(
        # Fine noise, added and subtracted in equal measure, so the dark
        # gradients don't band once they are 8-bit.
        '<filter id="grain%d" filterUnits="userSpaceOnUse" x="%d" y="%d" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="0.9" '
        'numOctaves="2" seed="%d" result="n"/><feColorMatrix in="n" type="matrix" values="1 0 0 0 0 1 0 0 0 0 '
        '1 0 0 0 0 0 0 0 0 1" result="g"/><feComposite in="SourceGraphic" in2="g" operator="arithmetic" '
        'k1="0" k2="1" k3="%.3f" k4="%.4f"/></filter>'
        % (i, -BLEED, -BLEED, W + 2 * BLEED, H + 2 * BLEED, 7 + i, k, -k / 2)
        for i, k in enumerate((0.03, 0.011))
    )

    body = []
    # The sky, and the moon's light in it.
    sky = ['<rect x="-200" y="-200" width="%d" height="%d" fill="url(#sky)"/>' % (W + 400, HORIZON + 204)]
    sky.append('<ellipse cx="%d" cy="%d" rx="1500" ry="1000" fill="url(#halo)"/>' % (MOON_X, MOON_Y + 60))
    sky.append('<ellipse cx="%d" cy="%d" rx="2100" ry="150" fill="url(#halo)" opacity=".6"/>' % (MOON_X, HORIZON))
    # Thin cloud low over the sea, silvered where it passes near the moon.
    cloud = []
    for _ in range(12):
        x = rng.uniform(300, W + 100)
        y = rng.uniform(660, 778)
        rx = rng.uniform(260, 700)
        near = bell(math.hypot((x - MOON_X) / 700, (y - MOON_Y) / 260), 1)
        cloud.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.1f" fill="%s" opacity="%.3f"/>'
                     % (x, y, rx, rng.uniform(2.5, 8), rgb(mix((70, 124, 150), (170, 208, 224), near)),
                        rng.uniform(0.04, 0.09) * (0.5 + near)))
    sky.append('<g filter="url(#b8)">%s</g>' % "".join(cloud))
    sky.append('<circle cx="%d" cy="%d" r="230" fill="url(#corona)"/>' % (MOON_X, MOON_Y))
    body.append('<g filter="url(#grain0)">%s</g>' % "".join(sky))
    seas = "".join(
        '<ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.1f" fill="#9fb4c4" opacity="%.2f"/>'
        % (MOON_X + MOON_R * dx, MOON_Y + MOON_R * dy, MOON_R * rx, MOON_R * ry, a)
        for dx, dy, rx, ry, a in ((-0.34, -0.3, 0.36, 0.26, 0.3), (0.12, -0.42, 0.26, 0.16, 0.22),
                                  (0.36, 0.2, 0.2, 0.34, 0.2), (-0.1, 0.44, 0.3, 0.14, 0.14))
    )
    body.append(
        '<clipPath id="disc"><circle cx="%d" cy="%d" r="%d"/></clipPath>'
        '<g filter="url(#b0_8)"><circle cx="%d" cy="%d" r="%d" fill="url(#moon)"/>'
        '<g clip-path="url(#disc)"><g filter="url(#b1_5)">%s</g></g></g>'
        % (MOON_X, MOON_Y, MOON_R, MOON_X, MOON_Y, MOON_R, seas))

    # The sea.
    body.append('<rect x="-200" y="%d" width="%d" height="%d" fill="url(#sea)"/>' % (HORIZON, W + 400, H - HORIZON + 200))

    # Headlands, paler the further off they lie, and what the water shows of them.
    haze = (52, 108, 130)
    lands = [
        (1560, W, 26, HORIZON + 1, mix(haze, INK, 0.3), "h0", 0.8, ()),
        (130, -40, 16, HORIZON + 1, mix(haze, INK, 0.26), "h1", 0.8, ()),
        (1905, W, 74, HORIZON + 3, mix(haze, INK, 0.6), "h2", 0.8, ((46, 17, 15),)),
        (2180, W, 150, HORIZON + 7, mix(haze, INK, 0.86), "h3", 0.6, ((70, 40, 30), (128, 15, 17))),
    ]
    for tip, edge, tall, base, ink, name, blur, stacks in lands:
        grad, d, pts = headland(rng, tip, edge, tall, base, ink, haze, name, stacks)
        # The reflection: drawn out longer than the cliff by the ripples, and fading.
        mirror = poly([(x, base + (base - y) * 1.15) for x, y in pts])
        body.append(
            '<linearGradient id="%sm" gradientUnits="userSpaceOnUse" x1="0" y1="%.0f" x2="0" y2="%.0f">'
            '<stop offset="0" stop-color="%s" stop-opacity=".6"/><stop offset=".5" stop-color="%s" stop-opacity=".25"/>'
            '<stop offset="1" stop-color="%s" stop-opacity="0"/></linearGradient>'
            '<path d="%s" fill="url(#%sm)" filter="url(#b8)"/>'
            % (name, base, base + tall * 1.15, rgb(mix(ink, INK, 0.3)), rgb(mix(ink, INK, 0.3)),
               rgb(mix(ink, INK, 0.3)), mirror, name))
        body.append('%s<path d="%s" fill="url(#%s)" filter="url(#b%s)"/>'
                    % (grad, d, name, str(blur).replace(".", "_")))
    # Haze lying on the horizon, which softens the line where sea meets sky.
    body.append('<rect x="-200" y="%d" width="%d" height="9" fill="#4c94ac" opacity=".3" filter="url(#b3)"/>'
                % (HORIZON - 4, W + 400))

    body.append(sea(rng))
    body.append(moonpath(rng))
    # The shallows: paler, greener water over the sand.
    body.append('<g filter="url(#b30)"><path d="%s" fill="#2c8090" opacity=".34"/>'
                '<path d="%s" fill="#48a0a8" opacity=".26"/></g>' % (band(-150, 10), band(-60, 10)))
    body.append(beach(rng))
    body.append(foam(rng))

    body.append('<rect x="-200" y="1180" width="%d" height="420" fill="url(#floor)"/>' % (W + 400))
    body.append('<rect width="%d" height="%d" fill="url(#sides)"/>' % (W, H))
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="%d %d %d %d"><defs>%s</defs>'
        '<g filter="url(#grain1)">%s</g></svg>'
        % (W + 2 * BLEED, H + 2 * BLEED, -BLEED, -BLEED, W + 2 * BLEED, H + 2 * BLEED, defs, "".join(body))
    )


def main():
    svg = Path(__file__).resolve().parent / "tide.svg"
    svg.write_text(scene())
    jpg = ROOT / "src" / "scenes" / "tide.jpg"
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "tide.png"
        subprocess.run(["rsvg-convert", "-w", str(W + 2 * BLEED), "-h", str(H + 2 * BLEED), "-o", str(png),
                        str(svg)], check=True)
        # Crop the bleed off, then convert.
        subprocess.run(["sips", "-c", str(H), str(W), str(png)], check=True, stdout=subprocess.DEVNULL)
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", str(png), "--out", str(jpg)],
            check=True, stdout=subprocess.DEVNULL,
        )
    print("%s  %d KB" % (jpg.relative_to(ROOT), jpg.stat().st_size // 1024))


if __name__ == "__main__":
    main()
