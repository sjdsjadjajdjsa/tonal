"""Draws the Christmas scene: a snowy spruce forest at night, with a warm glow
low on the horizon.

    python3 packaging/scenes/christmas.py
    (needs rsvg-convert, `brew install librsvg`, and macOS's sips)

Writes:
  packaging/scenes/christmas.svg  the drawing
  src/scenes/christmas.jpg        2560x1600, what the app shows

Every tree is grown branch by branch: tiers of drooping boughs with ragged
undersides, and on the nearer trees a shelf of snow on each bough, lit from the
side that faces the glow. The seed is fixed, so the output is always the same.

The app draws falling snow, stars and fairy lights over this, and its sidebar,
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
SEED = 1225
GLOW_X, GLOW_Y = 1400, 965  # where the distant town sits

FOG = (66, 110, 136)  # the haze far trees dissolve into
INK = (4, 10, 18)  # the nearest silhouettes
# The sky from the top of the picture down to the horizon, and the glow from
# its heart outwards.
SKY = [(0, (5, 11, 25)), (0.16, (7, 20, 42)), (0.3, (11, 33, 56)), (0.4, (17, 53, 76)),
       (0.5, (28, 81, 102)), (0.58, (47, 109, 131)), (1, (47, 109, 131))]
EMBER = [(0, (255, 232, 196)), (0.1, (255, 204, 146)), (0.24, (246, 166, 104)), (0.42, (208, 122, 108)),
         (0.62, (142, 100, 140)), (0.82, (88, 100, 150)), (1, (70, 104, 150))]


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


class Wave:
    """A gently rolling line: the ground of one layer."""

    def __init__(self, rng, base, amp, bowl=0.0):
        self.base, self.bowl = base, bowl
        self.parts = [
            (amp * rng.uniform(0.5, 1.0) / (k + 1), rng.uniform(500, 900) / (k + 1), rng.uniform(0, 6.3))
            for k in range(3)
        ]

    def __call__(self, x):
        y = self.base + sum(a * math.sin(x / f + p) for a, f, p in self.parts)
        # A bowl lifts the sides, so the land opens towards the glow.
        return y - self.bowl * ((x - GLOW_X) / (W / 2)) ** 2


def bough(rng, x0, y0, side, length, slope, thick, steps, jag):
    """One bough as (upper edge, lower edge): it sags under its own weight,
    lifts again at the tip, and hangs ragged twigs from its underside."""
    sag = rng.uniform(0.06, 0.26)
    lift = rng.uniform(0.04, 0.2)
    up, lo = [], []
    for i in range(steps + 1):
        s = i / steps
        cx = x0 + side * length * s
        cy = y0 + length * (slope * s + sag * s * s - lift * s**4)
        th = thick * (0.45 + s**0.5) * (1 - s) ** 0.55 * 1.15
        tuft = rng.uniform(-0.14, 0.05) * thick if 0 < i < steps else 0
        up.append((cx, cy - 0.3 * th + tuft))
        hang = rng.random() ** 1.6 * jag * thick * (1 - 0.4 * s) if 0 < i < steps else 0
        lo.append((cx + side * rng.uniform(-0.4, 0.4) * length / steps, cy + 0.7 * th + hang))
    return up, lo


def tree(rng, x, yb, h, ink, snow=None, detail=1.0, girth=None):
    """One spruce standing on (x, yb), h tall. `snow` is (shade, lit, warm,
    amount) for the snow lying on the boughs, or None for a bare silhouette."""
    out = []
    half = h * (girth or rng.uniform(0.15, 0.24))
    lean = rng.uniform(-0.035, 0.035)
    bend = rng.uniform(-0.012, 0.012)
    crown = rng.uniform(0.92, 0.98) - 0.035  # how far down the trunk the boughs go
    power = rng.uniform(0.72, 1.05)  # a spire, or a fuller cone
    tiers = int(clamp(h / 8.5 * detail, 10, 70))
    steps = int(clamp(h / 24 * detail, 6, 22))
    scale = {-1: rng.uniform(0.82, 1.1), 1: rng.uniform(0.82, 1.1)}
    wob = {s: (rng.uniform(0.1, 0.26), rng.uniform(5, 12), rng.uniform(0, 6.3)) for s in (-1, 1)}
    sheen = snow[0] if snow else FOG
    toward = 1 if GLOW_X > x else -1
    near_glow = clamp(1 - abs(GLOW_X - x) / 1500, 0, 1)

    def trunk_x(t):
        return x + h * (lean * (1 - t) + bend * math.sin(t * 3.1))

    def profile(t):
        p = 0.03 + 0.97 * t**power
        return p * (1 - (t - 0.88) * 1.8) if t > 0.88 else p

    # The trunk, tapering into the leader above the crown.
    tw = h * 0.011 + 1
    left = [(trunk_x(t) - tw * (0.08 + t), yb - h * (1 - t)) for t in (0, 0.3, 0.6, 0.965)]
    right = [(trunk_x(t) + tw * (0.08 + t), yb - h * (1 - t)) for t in (0.965, 0.6, 0.3, 0)]
    left.append((x - tw * 2.3, yb))  # the root flare
    right.insert(0, (x + tw * 2.3, yb))
    floor = yb - h * 0.006  # the lowest boughs rest on the snow, they don't sink into it
    paths = [poly(left + right)]
    # The dense heart of the tree, which the boughs reach out from.
    m = max(6, tiers // 2)
    left, right = [], []
    for i in range(m + 1):
        t = i / m
        y = yb - h * 1.01 + t * crown * h
        wide = half * profile(t) * 0.45
        left.append((trunk_x(t * crown) - wide * rng.uniform(0.55, 1.1), y))
        right.append((trunk_x(t * crown) + wide * rng.uniform(0.55, 1.1), y))
    paths.append(poly(left + right[::-1]))
    out.append('<path d="%s" fill="%s"/>' % ("".join(paths), rgb(ink)))

    for i in reversed(range(tiers)):
        t = (i + rng.uniform(0.2, 0.8)) / tiers
        y0 = yb - h + t * crown * h
        slope = lerp(-0.5, 0.42, t**0.55) + rng.uniform(-0.08, 0.08)
        dark, front, caps = [], [], []
        sides = [-1, 1] + [rng.choice((-1, 1)) for _ in range(rng.choice((1, 2, 2, 3)) if detail >= 1 else 0)]
        for k, side in enumerate(sides):
            if k < 2:
                if rng.random() < 0.06 and t > 0.15:
                    continue  # a missing bough: a gap in the outline
                a, f, p = wob[side]
                reach = scale[side] * (1 + a * math.sin(t * f + p)) * rng.uniform(0.74, 1.14)
            else:
                reach = rng.uniform(0.15, 0.8)  # boughs that point towards us
            length = half * profile(t) * reach
            if length < 1.5:
                continue
            thick = length * rng.uniform(0.2, 0.3) + h * 0.006
            by = y0 + rng.uniform(-0.5, 0.5) * crown * h / tiers
            # Starting a little past the trunk, so the two sides don't meet in a seam.
            root = trunk_x(t * crown) - side * length * rng.uniform(0, 0.22)
            up, lo = bough(rng, root, by, side, length, slope, thick, steps, 0.8)
            up = [(px, min(py, floor)) for px, py in up]
            lo = [(px, min(py, floor)) for px, py in lo]
            pts = up + lo[-2::-1]
            (dark if k < 2 else front).append(poly(pts if side > 0 else pts[::-1]))
            if snow and length > 4 and rng.random() < snow[3]:
                a = int(steps * rng.uniform(0, 0.28))
                b = steps - int(steps * rng.choice((0, 0, 0.1)))
                stride = 2 if steps > 11 else 1
                if (b - a) // stride < 2:
                    continue
                deep = thick * rng.uniform(0.22, 0.5) + 0.5
                lump, phase = rng.uniform(4, 9), rng.uniform(0, 6.3)
                top, under = [], []
                for j in range(a, b + 1, stride):
                    u = (j - a) / (b - a)
                    px, py = up[j]
                    puff = deep * (0.15 + math.sin(math.pi * u) ** 0.6) * (1 + 0.22 * math.sin(u * lump + phase))
                    top.append((px, py - puff))
                    under.append((px, py + thick * (0.08 + 0.1 * u + rng.uniform(0, 0.1))))
                # Lit if it faces the glow, in shade if it faces away.
                facing = 0.5 + 0.5 * side * toward
                light = clamp(0.15 + 0.55 * facing + rng.uniform(-0.15, 0.3), 0, 1)
                col = mix(snow[0], snow[1], light)
                col = mix(col, snow[2], 0.7 * near_glow * facing * light)
                caps.append('<path d="%s" fill="%s"/>' % (smooth(top + under[::-1]), rgb(col)))
        if dark:
            out.append('<path d="%s" fill="%s"/>' % ("".join(dark), rgb(ink)))
        if front:
            out.append('<path d="%s" fill="%s"/>' % ("".join(front), rgb(mix(ink, sheen, rng.uniform(0.03, 0.13)))))
        out.extend(caps)
    return "".join(out)


def foot(g, n, k, x, yb, h, land, lit, warm):
    """What stands a tree on the snow: (shadow, mound). The shadow is a dark
    patch under the boughs and a longer one thrown away from the glow; the
    mound is the snow drifted up around the trunk."""
    here = land(yb)
    half = h * 0.19
    dark = rgb(mix(here, INK, 0.62))
    # Shadows fan out from the glow, and lie flatter the more they come towards us.
    dx, dy = x - GLOW_X, max(yb - GLOW_Y, 20)
    far = math.hypot(dx, dy)
    dx, dy = dx / far, dy / far
    reach = h * 0.5 * (0.3 + 0.7 * abs(dx))
    ex, ey = x + dx * reach, yb + dy * reach * 0.8 + 2
    px, py = -dy * half * 0.5, dx * half * 0.2
    shadow = '<ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.1f" fill="%s" opacity=".5"/>' % (
        x, yb + half * 0.05, half * 0.8, half * 0.13 + 1, dark)
    shadow += '<path d="%s" fill="%s" opacity=".32"/>' % (
        poly([(x - half * 0.6, yb), (x + half * 0.6, yb), (ex + px * 0.7, ey + py + half * 0.1),
              (ex - px * 0.7, ey - py + half * 0.1)]), dark)
    # The mound: lumpy on top, melting into the snowfield below.
    wide = half * g.uniform(0.55, 0.9)
    tall = h * g.uniform(0.012, 0.022) + 1.5
    shift = g.uniform(-0.1, 0.1) * wide
    lump, phase = g.uniform(3, 7), g.uniform(0, 6.3)
    top, under = [], []
    for i in range(11):
        u = i / 10
        px = x + shift + (u * 2 - 1) * wide
        swell = math.sin(math.pi * u) ** 0.8 * (1 + 0.25 * math.sin(u * lump + phase))
        top.append((px, yb - tall * swell))
        under.append((px, yb + tall * (0.5 + 1.2 * math.sin(math.pi * u))))
    glow_side = clamp(1 - abs(GLOW_X - x) / 1500, 0, 1)
    crown = mix(mix(here, lit, 0.34), warm, 0.08 * glow_side)
    name = "m%d_%d" % (n, k)
    mound = (
        '<linearGradient id="%s" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="%s"/>'
        '<stop offset=".4" stop-color="%s" stop-opacity=".85"/><stop offset="1" stop-color="%s" stop-opacity="0"/>'
        '</linearGradient><path d="%s" fill="url(#%s)"/>'
        % (name, rgb(crown), rgb(mix(here, lit, 0.14)), rgb(here), smooth(top + under[::-1]), name)
    )
    return shadow, mound


def layer(rng, g, n, ground, heights, gap, ink, snow, land, blur=0, detail=1.0, clearing=0, only_edges=None,
          young=0.2, room=8):
    """The snowy land of one row, then the trees standing on it. `land` is
    (crest, deep): the snow is lighter along its crest. The trees stand up to
    `room` below the crest, so the snow carries on behind them. `g` is a
    second random source, for what lies on the ground."""
    def colour(y):
        return mix(land[0], land[1], clamp((y - ground.base + 60) / 360, 0, 1))

    spots = []
    x = -120 + rng.uniform(0, gap)
    while x < W + 120:
        spots.append(x)
        # Trees stand in clumps: mostly close, now and then a wide gap.
        x += gap * (rng.uniform(0.3, 1.0) if rng.random() < 0.78 else rng.uniform(1.3, 2.6))
    out = []
    for x in spots:
        off = abs(x - GLOW_X)
        if off < clearing * rng.uniform(0.75, 1.25):
            continue
        if only_edges and only_edges[0] < x < only_edges[1]:
            continue
        h = rng.uniform(*heights)
        if rng.random() < young:
            h *= rng.uniform(0.4, 0.7)  # a young one
        if clearing:
            h *= clamp(0.6 + 0.4 * (off - clearing) / 500, 0.6, 1)
        shade = mix(ink, FOG, rng.uniform(0, 0.06))
        yb = ground(x) + 3 + rng.uniform(0, 1) * room
        out.append((yb, x, h, tree(rng, x, yb, h, shade, snow, detail)))
    # A huddle or two of saplings out in the open.
    for _ in range(int(clearing / 140)):
        middle = GLOW_X + rng.uniform(-1, 1) * clearing * 1.4
        for _ in range(rng.randint(1, 4)):
            x = middle + rng.uniform(-0.12, 0.12) * heights[1]
            h = rng.uniform(0.08, 0.26) * heights[1]
            yb = ground(x) + 3 + rng.uniform(0, 1) * room
            out.append((yb, x, h, tree(rng, x, yb, h, ink, snow, detail, rng.uniform(0.2, 0.28))))
    # Far ones first, so the near ones stand in front of them.
    out.sort(key=lambda p: p[0])
    trees, shadows = [], []
    for k, (yb, x, h, drawn) in enumerate(out):
        trees.append(drawn)
        if snow and n >= 3:
            shadow, mound = foot(g, n, k, x, yb, h, colour, snow[1], snow[2])
            shadows.append(shadow)
            trees.append(mound)
    pts = [(x, ground(x)) for x in range(-40, W + 41, 40)]
    grad = (
        '<linearGradient id="land%d" gradientUnits="userSpaceOnUse" x1="0" y1="%.0f" x2="0" y2="%.0f">'
        '<stop offset="0" stop-color="%s"/><stop offset="1" stop-color="%s"/></linearGradient>'
        % (n, ground.base - 60, ground.base + 300, rgb(land[0]), rgb(land[1]))
    )
    earth = '%s<path d="%s" fill="url(#land%d)"/>' % (grad, smooth(pts + [(W + 40, H + 40), (-40, H + 40)]), n)
    f = ' filter="url(#b%s)"' % str(blur).replace(".", "_") if blur else ""
    return (
        '<g filter="url(#b%s)">%s</g>' % ("3" if blur < 3 else "30", earth),
        '<g filter="url(#b%s)">%s</g>' % ("3" if n < 5 else "8", "".join(shadows)) if shadows else "",
        "<g%s>%s</g>" % (f, "".join(trees)),
    )


def drifts(g, ground, room, depth, count):
    """The roll of the snowfield: each drift a rise catching a little of the
    glow, with a blue hollow on the side away from it. They grow towards us."""
    out = []
    for _ in range(count):
        x = g.uniform(-100, W + 100)
        y = ground(x) + g.uniform(0.15, 2.2) * room
        rx = g.uniform(110, 420) * (0.35 + depth * depth)
        ry = rx * g.uniform(0.05, 0.09)
        away = 1 if x > GLOW_X else -1
        near = clamp(1 - abs(GLOW_X - x) / 1300, 0, 1)
        light = mix((150, 192, 226), (255, 206, 160), 0.25 * near)
        out.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.1f" fill="%s" opacity="%.2f"/>'
                   % (x, y, rx, ry, rgb(light), g.uniform(0.05, 0.12) * (0.4 + 0.6 * depth)))
        hollow = g.uniform(0.07, 0.17) * depth * (1 - 0.6 * near)
        out.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.1f" fill="#07182c" opacity="%.2f"/>'
                   % (x + away * rx * 0.18, y + ry * 2.1, rx * 0.95, ry * 1.25, hollow))
    return '<g filter="url(#b8)">%s</g>' % "".join(out)


def mist(rng, y, depth, colour, strength, haze, n=9):
    """Mist between the rows: thin wisps hanging at trunk height, patchy
    across the width, thinning out before they reach the snow. Only the far
    rows (haze near 1) sink into a continuous haze."""
    wisps = []
    for _ in range(n):
        x, lift, rx, ry, weight = (rng.uniform(-100, W + 100), rng.uniform(-0.5, 0.4), rng.uniform(300, 800),
                                   rng.uniform(0.3, 0.7), rng.uniform(0.3, 0.65))
        if haze < 0.6:
            # Near rows: every other wisp or so is missing, the rest float.
            if weight < 0.42:
                continue
            wisps.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" opacity="%.2f"/>'
                         % (x, y - depth * (1.1 + 1.6 * (lift + 0.5)), rx * 0.8, depth * ry * 0.42,
                            (weight - 0.25) * strength * 0.75))
        else:
            wisps.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" opacity="%.2f"/>'
                         % (x, y + lift * depth, rx, depth * ry, weight * strength))
    if haze >= 0.6:
        wisps.append('<rect x="-100" y="%.0f" width="%d" height="%.0f" opacity="%.2f"/>' % (
            y - depth * 0.5, W + 200, depth, 0.4 * strength))
    return '<g fill="%s" filter="url(#b30)">%s</g>' % (colour, "".join(wisps))


def scene():
    rng = random.Random(SEED)
    g = random.Random(SEED + 1)  # the ground's own dice, so the trees stay where they are
    blurs = (0.6, 0.8, 1.5, 2.5, 3, 8, 30, 60)
    defs = "".join(
        '<filter id="b%s" filterUnits="userSpaceOnUse" x="-100" y="-100" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="%s"/></filter>'
        % (str(b).replace(".", "_"), W + 200, H + 200, b)
        for b in blurs
    )
    defs += (
        '<linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<radialGradient id="glow">%s</radialGradient>'
        '<radialGradient id="halo">%s</radialGradient>'
        % (
            stops(lambda t: ramp(SKY, t, 0.08)),
            stops(lambda t: ramp(EMBER, t, 0.07),
                  lambda t: (0.72 * bell(t, 0.3) + 0.26 * bell(t, 0.56)) * (1 - t**6)),
            stops(lambda t: (255, 176, 112), lambda t: 0.5 * bell(t, 0.42) * (1 - t**6)),
        )
    ) + (
        '<linearGradient id="floor" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="sides" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        % (
            stops(lambda t: (3, 8, 18), lambda t: 0.9 * (t * t * (3 - 2 * t)) ** 0.9),
            stops(lambda t: (2, 6, 13), lambda t: 0.5 * max(0, 1 - t / 0.3) ** 2 + 0.4 * max(0, (t - 0.8) / 0.2) ** 2),
        )
    ) + (
        ''
        # Fine noise, added and subtracted in equal measure, so the dark
        # gradients don't band once they are 8-bit. The sky gets the most: it
        # is the smoothest, and noise is what makes the JPEG big.
        + "".join(
            '<filter id="grain%d" filterUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d" '
            'color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="0.9" '
            'numOctaves="2" seed="%d" result="n"/><feColorMatrix in="n" type="matrix" values="1 0 0 0 0 1 0 0 0 0 '
            '1 0 0 0 0 0 0 0 0 1" result="g"/><feComposite in="SourceGraphic" in2="g" operator="arithmetic" '
            'k1="0" k2="1" k3="%.3f" k4="%.4f"/></filter>' % (i, W, H, 7 + i, k, -k / 2)
            for i, k in enumerate((0.03, 0.011))
        )
    )

    def halo(rx, ry, opacity, y=GLOW_Y):
        return '<ellipse cx="%d" cy="%d" rx="%d" ry="%d" fill="url(#halo)" opacity="%.2f"/>' % (
            GLOW_X, y, rx, ry, opacity)

    body = [
        '<g filter="url(#grain0)"><rect width="%d" height="%d" fill="url(#sky)"/>'
        '<ellipse cx="%d" cy="%d" rx="2200" ry="800" fill="url(#glow)"/></g>' % (W, H, GLOW_X, GLOW_Y)
    ]

    # (ground line, bowl, roll, heights, spacing, depth 0 far..1 near, blur, detail, clearing)
    rows = [
        (925, 95, 26, (16, 34), 5, 0.06, 2.5, 0.7, 0),
        (950, 75, 22, (30, 62), 9, 0.16, 2.5, 0.7, 0),
        (972, 55, 18, (64, 128), 16, 0.28, 1.5, 0.8, 0),
        (1006, 40, 16, (120, 215), 29, 0.42, 0.8, 0.9, 0),
        (1056, 30, 16, (190, 330), 48, 0.56, 0.6, 1.0, 50),
        (1136, 20, 26, (290, 460), 80, 0.7, 0, 1.0, 150),
        (1246, 12, 28, (420, 630), 136, 0.84, 0, 1.0, 300),
        (1392, 0, 28, (560, 790), 250, 0.95, 0.8, 1.0, 560),
    ]
    for n, (base, bowl, roll, heights, gap, depth, blur, detail, clearing) in enumerate(rows):
        ground = Wave(rng, base, roll, bowl)
        haze = 1 - depth
        ink = mix(mix(FOG, (16, 50, 66), 0.35), INK, depth**1.35)
        snow = None
        if n >= 2:
            shade = mix(ink, mix((92, 128, 164), FOG, haze), 0.42)
            lit = mix(ink, mix((186, 212, 236), FOG, haze * 0.8), 0.8)
            warm = mix((255, 200, 150), FOG, haze * 0.5)
            snow = (shade, lit, warm, 0.5 + 0.35 * depth)
        crest = mix(mix((74, 116, 150), FOG, haze * 0.7), INK, 0.1 + 0.25 * depth)
        deep = mix(crest, INK, 0.35 + 0.3 * depth)
        room = 0.38 * ((rows[n + 1][0] if n + 1 < len(rows) else base + 130) - base)
        earth, shadows, trees = layer(rng, g, n, ground, heights, gap, ink, snow, (crest, deep), blur, detail,
                                      clearing, room=room)
        # The snow, warm light spilling across it towards us, its drifts, then
        # the trees with their shadows, and mist in front of them.
        body.append(earth)
        body.append(halo(1000 - 80 * n, 50 + 22 * n, 0.8 - 0.09 * n, base + 20 + 12 * n))
        if n >= 3:
            body.append(drifts(g, ground, room, depth, 4 + n))
        body.append(shadows + trees)
        body.append(mist(rng, base + 10 + 5 * n, 40 + 12 * n, rgb(mix(FOG, (70, 120, 150), 0.3)), 0.8 - 0.08 * n,
                         haze))
        if n < 4:
            body.append(halo(900, 260, 0.4 - 0.08 * n))

    body.append('<rect y="1150" width="%d" height="450" fill="url(#floor)"/>' % W)

    # The nearest trees, out of focus, framing the view from both sides.
    front = Wave(rng, 1600, 14)
    body.extend(layer(rng, g, 9, front, (880, 1040), 230, INK, None, (INK, INK), 3, 1.0, 0,
                      only_edges=(260, 2400), young=0))

    body.append('<rect width="%d" height="%d" fill="url(#sides)"/>' % (W, H))
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d"><defs>%s</defs>'
        '<g filter="url(#grain1)">%s</g></svg>' % (W, H, W, H, defs, "".join(body))
    )


def main():
    svg = Path(__file__).resolve().parent / "christmas.svg"
    svg.write_text(scene())
    jpg = ROOT / "src" / "scenes" / "christmas.jpg"
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "christmas.png"
        subprocess.run(["rsvg-convert", "-w", str(W), "-h", str(H), "-o", str(png), str(svg)], check=True)
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", str(png), "--out", str(jpg)],
            check=True, stdout=subprocess.DEVNULL,
        )
    print("%s  %d KB" % (jpg.relative_to(ROOT), jpg.stat().st_size // 1024))


if __name__ == "__main__":
    main()
