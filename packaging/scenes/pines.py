"""Draws the Misty pines scene: a foggy pine forest at blue hour, with a pale
light breaking through the mist from the right.

    python3 packaging/scenes/pines.py
    (needs rsvg-convert, `brew install librsvg`, and macOS's sips)

Writes:
  packaging/scenes/pines.svg  the drawing
  src/scenes/pines.jpg        2560x1600, what the app shows

Every pine is grown branch by branch: a leaning trunk, bare and stubbed low
down, carrying irregular whorls of boughs with gaps between them. Rows of them
stand on rolling ground, each row paler than the one in front, with mist lying
between. The seed is fixed, so the output is always the same.

The app draws fireflies and mist motes over this, and its sidebar, cards and
player bar cover the left, top and bottom, so the sky is left clean and the
bottom dark.
"""

import math
import random
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
W, H = 2560, 1600
SEED = 517
LIGHT_X, LIGHT_Y = 1840, 770  # where the light breaks through

FOG = (112, 143, 146)  # the haze far trees dissolve into
INK = (5, 13, 13)  # the nearest silhouettes
MOSS = (44, 72, 50)  # foliage and grass where the light finds them
PALE = (214, 226, 208)  # the light itself
# The sky from the top of the picture down to the horizon.
SKY = [(0, (11, 23, 30)), (0.14, (15, 31, 39)), (0.28, (27, 50, 59)), (0.4, (52, 82, 90)),
       (0.5, (84, 116, 121)), (0.58, (110, 141, 143)), (1, (114, 145, 146))]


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


def near_light(x, reach=1500):
    return clamp(1 - abs(LIGHT_X - x) / reach, 0, 1)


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
        # A bowl lifts the sides, so the land opens towards the light.
        return y - self.bowl * ((x - LIGHT_X) / (W / 2)) ** 2


def bough(rng, x0, y0, side, length, slope, thick, steps, jag):
    """One bough as (upper edge, lower edge): it sags under its own weight,
    lifts again at the tip, bristles with needle tufts along the top and hangs
    ragged twigs from its underside."""
    sag = rng.uniform(0.04, 0.24)
    lift = rng.uniform(0.08, 0.26)
    up, lo = [], []
    for i in range(steps + 1):
        s = i / steps
        cx = x0 + side * length * s
        cy = y0 + length * (slope * s + sag * s * s - lift * s**4)
        th = thick * (0.4 + s**0.5) * (1 - s) ** 0.5 * 1.15
        tuft = rng.uniform(-0.36, 0.08) * thick * (0.4 + 0.6 * s) if 0 < i < steps else 0
        up.append((cx, cy - 0.35 * th + tuft))
        hang = rng.random() ** 1.7 * jag * thick * (1 - 0.3 * s) if 0 < i < steps else 0
        lo.append((cx + side * rng.uniform(-0.4, 0.4) * length / steps, cy + 0.65 * th + hang))
    return up, lo


def tree(rng, x, yb, h, ink, lit, depth, detail=1.0, bare=None):
    """One pine standing on (x, yb), h tall. `lit` is the colour its foliage
    takes where the light reaches it, `depth` 0 far to 1 near."""
    out = []
    half = h * rng.uniform(0.13, 0.2) * (1 + 0.25 * (1 - depth))
    lean = rng.uniform(-0.045, 0.045)
    bend = rng.uniform(-0.016, 0.016)
    if bare is None:
        bare = rng.uniform(0.08, 0.2 + 0.3 * depth)  # how much of the trunk carries no boughs
    crown = 1 - bare
    column = rng.uniform(0.05, 0.7)  # a cone, or a column that widens fast and stays
    power = rng.uniform(0.7, 1.05)
    tiers = int(clamp(h * crown / 9 * detail, 10, 70))
    steps = int(clamp(h / 20 * detail, 6, 22))
    scale = {-1: rng.uniform(0.7, 1.12), 1: rng.uniform(0.7, 1.12)}
    wob = {s: (rng.uniform(0.06, 0.22), rng.uniform(5, 14), rng.uniform(0, 6.3)) for s in (-1, 1)}
    toward = 1 if LIGHT_X > x else -1
    # A couple of stretches of trunk where the boughs have gone.
    gaps = [(u, u + rng.uniform(0.03, 0.07)) for u in (rng.uniform(0.3, 0.95) for _ in range(rng.choice((0, 1, 1, 2, 2))))]

    def trunk_x(t):  # t runs from the top (0) to the foot (1)
        return x + h * (lean * (1 - t) + bend * math.sin(t * 3.1))

    def profile(t):  # t runs down the crown
        cone = 0.04 + 0.96 * t**power
        col = min(1, t / 0.45) ** 0.75 * (0.82 + 0.18 * t)
        p = lerp(cone, col, column)
        return p * (1 - 0.5 * (t - 0.8) / 0.2) if t > 0.8 else p

    # The trunk, tapering into the leader.
    tw = h * 0.0135 + 1
    ts = (0, 0.3, 0.6, 0.9, 0.975)
    left = [(trunk_x(t) - tw * (0.07 + t), yb - h * (1 - t)) for t in ts]
    right = [(trunk_x(t) + tw * (0.07 + t), yb - h * (1 - t)) for t in reversed(ts)]
    left.append((x - tw * 2.1, yb))  # the root flare
    right.insert(0, (x + tw * 2.1, yb))
    bark = mix(ink, (52, 46, 40), 0.14 * depth)
    out.append('<path d="%s" fill="%s"/>' % (poly(left + right), rgb(bark)))
    if depth > 0.5:
        # The side of the trunk the light catches.
        edge = [(trunk_x(t) + toward * tw * (0.07 + t), yb - h * (1 - t)) for t in (crown * 0.6, 0.7, 0.85, 0.975)]
        inner = [(px - toward * tw * 0.55 * (0.2 + i / 3), py) for i, (px, py) in enumerate(edge)]
        out.append('<path d="%s" fill="%s"/>' % (
            poly(edge + inner[::-1]), rgb(mix(bark, lit, 0.12 + 0.2 * near_light(x)))))
    # Dead stubs and a stray bough or two on the bare trunk.
    stubs = []
    for _ in range(int(bare * 14 * detail * rng.uniform(0.5, 1.2))):
        t = rng.uniform(crown, 0.93)
        side = rng.choice((-1, 1))
        ln = h * rng.uniform(0.012, 0.05)
        wd = h * 0.0022 + 0.4
        sx, sy = trunk_x(t), yb - h * (1 - t)
        dy = ln * rng.uniform(-0.3, 0.25)
        stubs.append(poly([(sx, sy - wd), (sx + side * ln, sy + dy - wd * 0.3), (sx + side * ln, sy + dy + wd * 0.3),
                           (sx, sy + wd)]))
    if stubs:
        out.append('<path d="%s" fill="%s"/>' % ("".join(stubs), rgb(bark)))
    # The dense heart of the crown, which the boughs reach out from.
    m = max(6, tiers // 2)
    left, right = [], []
    for i in range(m + 1):
        t = i / m
        y = yb - h * 1.012 + t * crown * h * 0.97
        wide = half * profile(t) * 0.3
        left.append((trunk_x(t * crown) - wide * rng.uniform(0.3, 1.1), y))
        right.append((trunk_x(t * crown) + wide * rng.uniform(0.3, 1.1), y))
    out.append('<path d="%s" fill="%s"/>' % (poly(left + right[::-1]), rgb(ink)))

    for i in reversed(range(tiers)):
        t = (i + rng.uniform(0.15, 0.85)) / tiers
        if any(a < t < b for a, b in gaps):
            continue
        y0 = yb - h + t * crown * h
        slope = lerp(-0.6, 0.3, t**0.6) + rng.uniform(-0.1, 0.1)
        dark, front, caps = [], [], []
        sides = [-1, 1] + [rng.choice((-1, 1)) for _ in range(rng.choice((1, 1, 2, 3)) if detail >= 1 else 0)]
        for k, side in enumerate(sides):
            if k < 2:
                if rng.random() < 0.12 and t > 0.12:
                    continue  # a missing bough: a gap in the outline
                a, f, p = wob[side]
                reach = scale[side] * (1 + a * math.sin(t * f + p)) * rng.uniform(0.68, 1.14)
            else:
                reach = rng.uniform(0.15, 0.75)  # boughs that point towards us
            length = half * profile(t) * reach
            if length < 1.5:
                continue
            thick = length * rng.uniform(0.13, 0.2) + h * 0.006
            by = y0 + rng.uniform(-0.5, 0.5) * crown * h / tiers
            root = trunk_x(t * crown) - side * length * rng.uniform(0, 0.2)
            up, lo = bough(rng, root, by, side, length, slope, thick, steps, 0.9)
            pts = up + lo[-2::-1]
            (dark if k < 2 else front).append(poly(pts if side > 0 else pts[::-1]))
            # Light along the top of a bough that faces it.
            facing = 0.5 + 0.5 * side * toward
            if depth > 0.3 and length > 6 and rng.random() < 0.25 + 0.5 * facing:
                a = int(steps * rng.uniform(0.1, 0.4))
                b = steps - int(steps * rng.choice((0, 0, 0.15)))
                if b - a < 2:
                    continue
                top, under = [], []
                for j in range(a, b + 1):
                    u = (j - a) / (b - a)
                    px, py = up[j]
                    top.append((px, py - 0.4))
                    under.append((px + rng.uniform(-1, 1) * length / steps * 0.4,
                                  py + thick * math.sin(math.pi * u) ** 0.7 * rng.uniform(0.12, 0.5)))
                light = (0.12 + 0.3 * facing + rng.uniform(-0.05, 0.1)) * (0.55 + 0.45 * near_light(x)) * (1 + 0.5 * depth)
                caps.append((light, poly(top + under[::-1])))
        if dark:
            out.append('<path d="%s" fill="%s"/>' % ("".join(dark), rgb(ink)))
        if front:
            out.append('<path d="%s" fill="%s"/>' % ("".join(front), rgb(mix(ink, lit, rng.uniform(0.03, 0.12)))))
        for light, d in caps:
            out.append('<path d="%s" fill="%s"/>' % (d, rgb(mix(ink, lit, light))))
    return "".join(out)


def blades(g, x, y, size, count, spread):
    """A tuft of grass rooted around (x, y)."""
    d = []
    for _ in range(count):
        bx = x + g.uniform(-1, 1) * spread
        tall = size * g.uniform(0.45, 1.15)
        wide = size * g.uniform(0.035, 0.07) + 0.5
        lean = g.uniform(-0.55, 0.55) * tall
        d.append("M%.1f,%.1f Q%.1f,%.1f %.1f,%.1f Q%.1f,%.1f %.1f,%.1fZ" % (
            bx - wide, y + 1, bx - wide + lean * 0.15, y - tall * 0.6, bx + lean, y - tall,
            bx + wide + lean * 0.3, y - tall * 0.5, bx + wide, y + 1))
    return "".join(d)


def frond(g, x, y, angle, length):
    """One fern frond from (x, y): a stem arching over, with leaflets down
    both sides that shorten towards the tip. `angle` is from straight up."""
    n = int(clamp(length / 7, 10, 26))
    droop = g.uniform(0.5, 1.2) * (1 if angle >= 0 else -1)
    px, py, pts = x, y, []
    for i in range(n + 1):
        s = i / n
        a = angle + droop * s * s
        pts.append((px, py, a, s))
        px += math.sin(a) * length / n
        py -= math.cos(a) * length / n
    d = []
    for (px, py, a, s) in pts[1:]:
        reach = length * 0.21 * math.sin(math.pi * min(1, 0.12 + s * 0.88)) ** 0.8 * (1 - 0.5 * s) + 1
        wide = length / n * 0.44
        fx, fy = math.sin(a), -math.cos(a)
        for side in (-1, 1):
            nx, ny = -fy * side, fx * side
            r = reach * g.uniform(0.82, 1.1)
            tipx, tipy = px + nx * r + fx * r * 0.42, py + ny * r + fy * r * 0.42
            d.append("M%.1f,%.1fL%.1f,%.1fL%.1f,%.1fZ" % (px - fx * wide, py - fy * wide, tipx, tipy,
                                                         px + fx * wide, py + fy * wide))
    stem = [(px - math.cos(a) * (1 - s) * 1.6, py - math.sin(a) * (1 - s) * 1.6) for px, py, a, s in pts]
    stem += [(px + math.cos(a) * (1 - s) * 1.6, py + math.sin(a) * (1 - s) * 1.6) for px, py, a, s in reversed(pts)]
    return poly(stem) + "".join(d)


def fern(g, x, y, size):
    """A fern: fronds fanning from one crown. Returns (back, front) paths."""
    back, front = [], []
    for i in range(g.randint(6, 10)):
        angle = g.uniform(-1.25, 1.25)
        (front if abs(angle) > 0.5 and g.random() < 0.6 else back).append(
            frond(g, x + g.uniform(-3, 3), y, angle, size * g.uniform(0.6, 1.1) * (1 - 0.22 * abs(angle))))
    return "".join(back), "".join(front)


def layer(rng, g, n, ground, heights, gap, ink, lit, land, depth, blur=0, detail=1.0, clearing=0,
          only_edges=None, young=0.2, room=8, grass=0):
    """The land of one row, then the trees standing on it. `land` is (crest,
    deep): the ground is lighter along its crest. The trees stand up to `room`
    below the crest, so the ground carries on behind them. `g` is a second
    random source, for what grows on the ground."""
    def colour(y):
        return mix(land[0], land[1], clamp((y - ground.base + 60) / 330, 0, 1))

    spots = []
    x = -120 + rng.uniform(0, gap)
    while x < W + 120:
        spots.append(x)
        # Trees stand in clumps: mostly close, now and then a wide gap.
        x += gap * (rng.uniform(0.3, 1.0) if rng.random() < 0.76 else rng.uniform(1.3, 2.8))
    out = []
    for x in spots:
        off = abs(x - LIGHT_X)
        if off < clearing * rng.uniform(0.75, 1.25):
            continue
        if only_edges and only_edges[0] < x < only_edges[1]:
            continue
        h = rng.uniform(*heights)
        if rng.random() < young:
            h *= rng.uniform(0.35, 0.7)  # a young one
        if clearing:
            h *= clamp(0.62 + 0.38 * (off - clearing) / 500, 0.62, 1)
        # Trees nearer the light stand in brighter mist.
        shade = mix(ink, mix(FOG, PALE, 0.4), near_light(x, 1100) ** 2 * 0.36 * (1 - depth) + rng.uniform(0, 0.05))
        yb = ground(x) + 3 + rng.uniform(0, 1) * room
        bare = rng.uniform(0.02, 0.2) if h < heights[0] else None
        out.append((yb, x, h, tree(rng, x, yb, h, shade, lit, depth, detail, bare)))
    # Far ones first, so the near ones stand in front of them.
    out.sort(key=lambda p: p[0])
    trees, shadows, feet = [], [], []
    for yb, x, h, drawn in out:
        trees.append(drawn)
        if n >= 3:
            here = colour(yb)
            wide = h * 0.1
            shadows.append('<ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.1f" fill="%s" opacity=".55"/>' % (
                x, yb + wide * 0.06, wide, wide * 0.16 + 1.5, rgb(mix(here, INK, 0.7))))
            # A shadow thrown away from the light, lying flat on the ground.
            away = -1 if LIGHT_X > x else 1
            far = h * 0.3 * (0.3 + 0.7 * (1 - near_light(x, 1800)))
            shadows.append('<path d="%s" fill="%s" opacity=".3"/>' % (
                poly([(x - wide * 0.3, yb - 1), (x + wide * 0.3, yb + 2), (x + away * far + wide * 0.5, yb + far * 0.2 + 5),
                      (x + away * far - wide * 0.4, yb + far * 0.13)]), rgb(mix(here, INK, 0.7))))
            # Grass growing up around the foot.
            size = 5 + h * 0.035
            for _ in range(3):
                tone = mix(mix(here, INK, g.uniform(0.1, 0.45)), lit, g.uniform(0, 0.12))
                feet.append('<path d="%s" fill="%s"/>' % (
                    blades(g, x + g.uniform(-1, 1) * wide * 0.3, yb + g.uniform(0, 3), size, 7, wide * 0.32), rgb(tone)))
    pts = [(x, ground(x)) for x in range(-40, W + 41, 40)]
    grad = (
        '<linearGradient id="land%d" gradientUnits="userSpaceOnUse" x1="0" y1="%.0f" x2="0" y2="%.0f">'
        '<stop offset="0" stop-color="%s"/><stop offset="1" stop-color="%s"/></linearGradient>'
        % (n, ground.base - 60, ground.base + 270, rgb(land[0]), rgb(land[1]))
    )
    earth = '%s<path d="%s" fill="url(#land%d)"/>' % (grad, smooth(pts + [(W + 40, H + 40), (-40, H + 40)]), n)
    turf = []
    if grass:
        size = 3 + 26 * depth**2.4
        px, py = g.uniform(0, 6.3), g.uniform(0, 6.3)
        # A fringe along the crest, so the land has a grassy edge, not a drawn one.
        fringe = []
        step = max(3.0, size * 0.5)
        x = -20.0
        while x < W + 20:
            fringe.append(blades(g, x, ground(x) + 2, size * g.uniform(0.35, 0.8), 2, step))
            x += step * g.uniform(0.6, 1.4)
        turf.append('<path d="%s" fill="%s"/>' % ("".join(fringe), rgb(mix(land[0], INK, 0.12))))
        # Tufts scattered down the slope, lighter towards the light.
        tufts = []
        for _ in range(int(grass * 1.5)):
            x = g.uniform(-20, W + 20)
            y = ground(x) + 4 + g.random() ** 1.4 * room * 2.6
            # Grass grows in patches.
            if g.random() > 0.55 + 0.45 * math.sin(x / 190 + px) * math.sin(y / 37 + py + x / 600):
                continue
            tufts.append((y, x))
        tufts.sort()
        buckets = {}
        for y, x in tufts:
            here = colour(y)
            k = g.randint(0, 5)
            tone = (mix(here, INK, 0.03 + 0.035 * k) if k < 4 else
                    mix(here, mix(lit, PALE, 0.25), (0.05 + 0.05 * (k - 4)) * (0.4 + 0.6 * near_light(x))))
            key = (int((y - ground.base) // 22), k)
            buckets.setdefault(key, [rgb(tone), []])[1].append(
                blades(g, x, y, size * g.uniform(0.5, 1.2) * (1 + (y - ground(x)) / 400), g.randint(4, 8),
                       size * g.uniform(0.3, 0.9)))
        for key in sorted(buckets):
            tone, ds = buckets[key]
            turf.append('<path d="%s" fill="%s"/>' % ("".join(ds), tone))
    f = ' filter="url(#b%s)"' % str(blur).replace(".", "_") if blur else ""
    return (
        '<g filter="url(#b%s)">%s</g>' % ("3" if blur < 3 else "30", earth),
        "<g%s>%s<g opacity=\".5\">%s</g></g>" % (f, turf[0], "".join(turf[1:])) if turf else "",
        '<g filter="url(#b%s)">%s</g>' % ("3" if n < 5 else "8", "".join(shadows)) if shadows else "",
        "<g%s>%s%s</g>" % (f, "".join(trees), "".join(feet)),
    )


def swells(g, ground, room, depth, count):
    """The roll of the meadow: rises that catch a little of the light, with
    darker hollows on the side away from it. They grow towards us."""
    out = []
    for _ in range(count):
        x = g.uniform(-100, W + 100)
        y = ground(x) + g.uniform(0.2, 2.2) * room
        rx = g.uniform(120, 420) * (0.35 + depth * depth)
        ry = rx * g.uniform(0.05, 0.09)
        away = 1 if x > LIGHT_X else -1
        near = near_light(x, 1300)
        out.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.1f" fill="%s" opacity="%.2f"/>'
                   % (x, y, rx, ry, rgb(mix((120, 158, 130), PALE, 0.3 * near)),
                      g.uniform(0.04, 0.1) * (0.3 + 0.7 * near) * (0.4 + 0.6 * depth)))
        out.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.1f" fill="#030c0b" opacity="%.2f"/>'
                   % (x + away * rx * 0.18, y + ry * 2.1, rx * 0.95, ry * 1.25, g.uniform(0.08, 0.2) * depth))
    return '<g filter="url(#b8)">%s</g>' % "".join(out)


def mist(rng, y, depth, strength, haze, n=10):
    """Mist between the rows: thin wisps hanging at trunk height, patchy
    across the width, thinning out before they reach the ground, and brighter
    where the light comes through. Only the far rows (haze near 1) sink into
    a continuous haze."""
    wisps = []
    for _ in range(n):
        x, lift, rx, ry, weight = (rng.uniform(-100, W + 100), rng.uniform(-0.5, 0.4), rng.uniform(300, 800),
                                   rng.uniform(0.3, 0.7), rng.uniform(0.3, 0.65))
        near = near_light(x, 1000)
        tone = rgb(mix(FOG, PALE, 0.2 + 0.45 * near))
        if haze < 0.6:
            if weight < 0.4:
                continue
            wisps.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="%s" opacity="%.2f"/>'
                         % (x, y - depth * (0.9 + 1.9 * (lift + 0.5)), rx * 0.85, depth * ry * 0.5, tone,
                            (weight - 0.2) * strength * 1.1))
        else:
            wisps.append('<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="%s" opacity="%.2f"/>'
                         % (x, y + lift * depth - 30 * near, rx, depth * ry * (1 + 0.8 * near), tone,
                            weight * strength * (1 + 0.3 * near)))
    if haze >= 0.6:
        wisps.append('<rect x="-100" y="%.0f" width="%d" height="%.0f" fill="%s" opacity="%.2f"/>' % (
            y - depth * 0.5, W + 200, depth, rgb(mix(FOG, PALE, 0.22)), 0.4 * strength))
    return '<g filter="url(#b30)">%s</g>' % "".join(wisps)


def rays(rng, count, strength, defs, tag):
    """Shafts of light slanting down through the mist from the upper right.
    They only show in the band of the trees: the sky above stays clean."""
    out = []
    sx, sy = 2620, 250
    for i in range(count):
        a = rng.uniform(0.74, 0.9) * math.pi  # from pointing right, clockwise: down and to the left
        wide = rng.uniform(0.006, 0.022)
        far = rng.uniform(1500, 2500)
        ex, ey = sx + math.cos(a) * far, sy + math.sin(a) * far
        name = "ray%s%d" % (tag, i)
        defs.append(
            '<linearGradient id="%s" gradientUnits="userSpaceOnUse" x1="%.0f" y1="%.0f" x2="%.0f" y2="%.0f">%s'
            '</linearGradient>' % (name, sx, sy, ex, ey, stops(
                lambda t: PALE, lambda t: clamp((t - 0.1) / 0.25, 0, 1) ** 2 * (1 - t) ** 1.5, 16)))
        pts = [(sx + math.cos(a - wide) * 200, sy + math.sin(a - wide) * 200),
               (sx + math.cos(a - wide) * far, sy + math.sin(a - wide) * far),
               (sx + math.cos(a + wide) * far, sy + math.sin(a + wide) * far),
               (sx + math.cos(a + wide) * 200, sy + math.sin(a + wide) * 200)]
        out.append('<path d="%s" fill="url(#%s)" opacity="%.3f"/>' % (poly(pts), name, strength * rng.uniform(0.4, 1)))
    return '<g mask="url(#raymask)"><g filter="url(#b8)">%s</g></g>' % "".join(out)


def scene():
    rng = random.Random(SEED)
    g = random.Random(SEED + 1)  # the ground's own dice, so the trees stay where they are
    blurs = (0.6, 0.8, 1.5, 2.5, 3, 8, 30, 60)
    defs = [
        '<filter id="b%s" filterUnits="userSpaceOnUse" x="-100" y="-100" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="%s"/></filter>'
        % (str(b).replace(".", "_"), W + 200, H + 200, b)
        for b in blurs
    ]
    defs.append(
        '<linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<radialGradient id="glow">%s</radialGradient>'
        '<radialGradient id="halo">%s</radialGradient>'
        % (
            stops(lambda t: ramp(SKY, t, 0.08)),
            stops(lambda t: (208, 224, 212),
                  lambda t: (0.34 * bell(t, 0.2) + 0.3 * bell(t, 0.5)) * (1 - t**4), 128),
            stops(lambda t: (196, 216, 204), lambda t: 0.5 * bell(t, 0.45) * (1 - t**4), 96),
        )
    )
    defs.append(
        '<radialGradient id="band">%s</radialGradient>'
        '<linearGradient id="rayfade" gradientUnits="userSpaceOnUse" x1="0" y1="600" x2="0" y2="1400">'
        '<stop offset="0" stop-color="#000"/><stop offset=".22" stop-color="#fff"/>'
        '<stop offset=".7" stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient>'
        '<mask id="raymask" maskUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d">'
        '<rect width="%d" height="%d" fill="url(#rayfade)"/></mask>'
        % (stops(lambda t: (150, 178, 176), lambda t: 0.5 * bell(t, 0.5) * (1 - t**4), 96), W, H, W, H)
    )
    defs.append(
        '<linearGradient id="floor" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="sides" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        % (
            stops(lambda t: (3, 9, 9), lambda t: 0.92 * (t * t * (3 - 2 * t)) ** 0.9),
            stops(lambda t: (2, 8, 9), lambda t: 0.5 * max(0, 1 - t / 0.3) ** 2 + 0.3 * max(0, (t - 0.85) / 0.15) ** 2),
        )
    )
    # Fine noise, added and subtracted in equal measure, so the smooth
    # gradients don't band once they are 8-bit. The sky gets the most.
    defs.extend(
        '<filter id="grain%d" filterUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="0.9" '
        'numOctaves="2" seed="%d" result="n"/><feColorMatrix in="n" type="matrix" values="1 0 0 0 0 1 0 0 0 0 '
        '1 0 0 0 0 0 0 0 0 1" result="g"/><feComposite in="SourceGraphic" in2="g" operator="arithmetic" '
        'k1="0" k2="1" k3="%.3f" k4="%.4f"/></filter>' % (i, W, H, 7 + i, k, -k / 2)
        for i, k in enumerate((0.04, 0.011))
    )

    def halo(rx, ry, opacity, y=LIGHT_Y, x=LIGHT_X):
        return '<ellipse cx="%d" cy="%d" rx="%d" ry="%d" fill="url(#halo)" opacity="%.2f"/>' % (x, y, rx, ry, opacity)

    body = [
        '<g filter="url(#grain0)"><rect width="%d" height="%d" fill="url(#sky)"/>'
        '<ellipse cx="%d" cy="%d" rx="2700" ry="1050" fill="url(#glow)"/>'
        '<ellipse cx="1100" cy="860" rx="3200" ry="420" fill="url(#band)"/></g>' % (W, H, LIGHT_X, LIGHT_Y)
    ]

    # (ground line, bowl, roll, heights, spacing, depth 0 far..1 near, blur, detail, clearing, grass)
    rows = [
        (868, 70, 30, (34, 70), 8, 0.05, 2.5, 0.9, 0, 0),
        (905, 52, 24, (56, 110), 13, 0.13, 2.5, 0.9, 0, 0),
        (945, 40, 20, (95, 175), 21, 0.24, 1.5, 0.95, 0, 0),
        (992, 30, 16, (150, 265), 34, 0.37, 0.8, 1.0, 0, 500),
        (1048, 24, 16, (230, 385), 56, 0.51, 0.6, 1.0, 60, 700),
        (1126, 16, 24, (300, 540), 92, 0.66, 0, 1.0, 170, 900),
        (1232, 10, 26, (400, 670), 128, 0.81, 0, 1.0, 330, 1100),
        (1356, 0, 36, (520, 790), 205, 0.94, 0.6, 1.0, 520, 1100),
    ]
    for n, (base, bowl, roll, heights, gap, depth, blur, detail, clearing, grass) in enumerate(rows):
        ground = Wave(rng, base, roll, bowl)
        haze = 1 - depth
        ink = mix(mix(FOG, (40, 74, 80), 0.42), INK, depth**1.25)
        lit = mix(mix(MOSS, PALE, 0.22), FOG, haze * 0.75)
        crest = mix(mix((62, 92, 70), FOG, haze * 0.75), INK, 0.12 + 0.3 * depth)
        deep = mix(crest, INK, 0.4 + 0.3 * depth)
        room = 0.38 * ((rows[n + 1][0] if n + 1 < len(rows) else base + 130) - base)
        earth, turf, shadows, trees = layer(rng, g, n, ground, heights, gap, ink, lit, (crest, deep), depth, blur,
                                            detail, clearing, room=room, grass=grass)
        body.append(earth)
        # Pale light lying across the ground towards us.
        body.append(halo(1050 - 80 * n, 46 + 20 * n, 0.5 - 0.05 * n, base + 20 + 12 * n))
        if n >= 3:
            body.append(swells(g, ground, room, depth, 4 + n))
        body.append(turf + shadows + trees)
        body.append(mist(rng, base + 6 + 5 * n, 40 + 13 * n, 0.8 - 0.085 * n, haze))
        if n == 4:
            body.append(rays(rng, 8, 0.4, defs, "a"))
        if n == 5:
            body.append(rays(rng, 5, 0.28, defs, "b"))

    body.append('<rect y="1170" width="%d" height="430" fill="url(#floor)"/>' % W)

    # Ferns and long grass at our feet, dark against the meadow.
    front = Wave(rng, 1418, 12)
    back, fore, grassy = [], [], []
    x = -60.0
    while x < W + 60:
        y = front(x) + g.uniform(-22, 30)
        if g.random() < 0.7:
            b, f = fern(g, x, y, g.uniform(90, 175))
            back.append(b)
            fore.append(f)
        grassy.append(blades(g, x + g.uniform(-40, 40), y + 12, g.uniform(50, 120), g.randint(6, 12), 46))
        x += g.uniform(40, 130)
    body.append('<path d="%s" fill="%s"/>' % ("".join(grassy), rgb(mix(INK, MOSS, 0.16))))
    body.append('<path d="%s" fill="%s"/>' % ("".join(back), rgb(mix(INK, MOSS, 0.55))))
    body.append('<path d="%s" fill="%s"/>' % ("".join(fore), rgb(mix(INK, MOSS, 0.28))))
    body.append('<rect y="1350" width="%d" height="250" fill="url(#floor)"/>' % W)

    # The nearest trees, out of focus, framing the view from both sides.
    edge = Wave(rng, 1610, 14)
    body.extend(layer(rng, g, 9, edge, (900, 1030), 230, INK, mix(INK, MOSS, 0.5), (INK, INK), 1.0, 3, 1.0, 0,
                      only_edges=(250, 2420), young=0))

    body.append('<rect width="%d" height="%d" fill="url(#sides)"/>' % (W, H))
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d"><defs>%s</defs>'
        '<g filter="url(#grain1)">%s</g></svg>' % (W, H, W, H, "".join(defs), "".join(body))
    )


def main():
    svg = Path(__file__).resolve().parent / "pines.svg"
    svg.write_text(scene())
    jpg = ROOT / "src" / "scenes" / "pines.jpg"
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "pines.png"
        subprocess.run(["rsvg-convert", "-w", str(W), "-h", str(H), "-o", str(png), str(svg)], check=True)
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", str(png), "--out", str(jpg)],
            check=True, stdout=subprocess.DEVNULL,
        )
    print("%s  %d KB" % (jpg.relative_to(ROOT), jpg.stat().st_size // 1024))


if __name__ == "__main__":
    main()
