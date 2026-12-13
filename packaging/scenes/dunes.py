"""Draws the Golden hour scene: rolling sand dunes at sunset, the sun low in
the haze, long violet shadows raking across the sand.

    python3 packaging/scenes/dunes.py            (a couple of minutes)
    python3 packaging/scenes/dunes.py --draft    (half size, ten seconds)
    (needs rsvg-convert, `brew install librsvg`, and macOS's sips)

Writes:
  packaging/scenes/dunes.svg  the drawing
  src/scenes/dunes.jpg        2560x1600, what the app shows

The sand is not drawn shape by shape: it is a landscape. `height` describes a
field of dunes (a gentle windward slope up to a sharp crest, then a slip face
at the angle of repose), and every column of the picture walks away from the
camera across it, lighting each point from where the sun really is: the slope
towards the sun, the shadow of the crests in front of it, the ripples the wind
leaves, and the haze in between. That is what makes the shadows agree with
each other. The sand goes into the SVG as one image; the sky, the sun and the
glow around it are drawn over and under it as gradients. The seed is fixed,
so the output is always the same.

The app draws drifting sand specks over this, and its sidebar, cards and
player bar cover the left, top and bottom, so the sky is left calm and the
bottom is a dune in shadow.
"""

import base64
import math
import random
import struct
import subprocess
import sys
import tempfile
import zlib
from multiprocessing import Pool
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
W, H = 2560, 1600
SEED = 621

# The camera: a wide lens, held level.
FOCAL = 2009.0  # pixels: 65 degrees across
HORIZON = 618.0  # the row the horizon sits on
# It hangs just behind the crest of a big dune, on its shadowed side, so the
# crest sweeps across the picture and the slip face fills the bottom of it.
CAM_X, CAM_Z = 101.0, 148.0
EYE = 10.3  # the dune under it is 7 tall
NEAR, FAR = 2.0, 1400.0

# The sun: where it stands in the picture, and where its light comes from.
# The light is a little higher than the disc, or everything would be shadow.
SUN_AZ = math.radians(20)
SUN_EL = math.radians(7.5)
SUN_X = W / 2 + FOCAL * math.tan(SUN_AZ)
SUN_Y = HORIZON - 52
LX, LZ = math.sin(SUN_AZ), math.cos(SUN_AZ)  # towards the sun, along the ground
LIGHT = (LX * math.cos(SUN_EL), math.sin(SUN_EL), LZ * math.cos(SUN_EL))
RISE = math.tan(SUN_EL)

# The dunes: the wind blows from the sun's side, so the gentle slopes face it.
WIND_AZ = math.radians(60)
CU, SU = math.sin(WIND_AZ), math.cos(WIND_AZ)
SPACING = 11.0  # crest to crest
TALL = 1.3
BIG_SPACING = 64.0  # the big dunes the small ones ride on
BIG = 7.5
BRINK = 0.72  # how far through a dune its crest is
REPOSE = 0.62  # the slope of a slip face: 32 degrees
RIPPLE = 0.085  # crest to crest of the wind ripples

# The sky from the top of the picture down to the horizon, and the glow from
# the sun outwards.
SKY = [(0, (26, 33, 80)), (0.22, (44, 51, 108)), (0.44, (86, 78, 136)), (0.63, (152, 104, 140)),
       (0.79, (216, 138, 130)), (0.91, (246, 176, 126)), (1, (255, 204, 142))]
# The light around the sun: (rx, ry, colours from the sun outwards, strength).
HALO = [(0, (255, 244, 214)), (0.08, (255, 226, 172)), (0.25, (255, 198, 136)), (0.55, (250, 168, 122)),
        (1, (236, 140, 124))]
AIR = [(0, (255, 214, 150)), (0.3, (252, 180, 128)), (0.65, (226, 136, 128)), (1, (160, 104, 138))]
# The sand in the sun, from a glancing light to a full one, and in shadow,
# from the hollows up to the crests.
SAND = [(0, (146, 80, 110)), (0.14, (204, 104, 94)), (0.36, (238, 138, 80)), (0.6, (250, 168, 94)),
        (0.82, (255, 198, 126)), (1, (255, 224, 166))]
HOLLOW, SHADE = (28, 31, 84), (60, 58, 126)
BOUNCE = (140, 86, 124)  # a slip face, lit by the sunlit slope it looks at


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def rgb(c):
    return "#%02x%02x%02x" % tuple(max(0, min(255, round(v))) for v in c)


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


def smoothstep(a, b, v):
    t = clamp((v - a) / (b - a), 0, 1)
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


def table(fn, n=256):
    """fn sampled at n + 1 points over 0..1, for looking up in a hurry."""
    return [fn(i / n) for i in range(n + 1)]


def look(tab, t):
    n = len(tab) - 1
    f = clamp(t, 0, 1) * n
    i = min(int(f), n - 1)
    a, b, f = tab[i], tab[i + 1], f - i
    return (a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f)


def bell(t, width):
    return math.exp(-((t / width) ** 2))


STOPS = 64
SKY_TAB = table(lambda t: ramp(SKY, t, 0.08), STOPS)
SAND_TAB = table(lambda t: ramp(SAND, t, 0.06))
# Light in haze falls away steeply from the sun and then lingers, so the
# glows are sums of exponentials rather than one soft blob.
GLOWS = [
    (2300.0, 640.0, table(lambda t: ramp(AIR, t, 0.06) + ((0.5 * math.exp(-3.2 * t) + 0.16) * (1 - t * t) ** 2,),
                          STOPS)),
    (640.0, 640.0, table(lambda t: ramp(HALO, t, 0.05)
                         + ((0.62 * math.exp(-9 * t) + 0.38 * math.exp(-3.4 * t)) * (1 - t * t) ** 2,), STOPS)),
]


def sky_at(x, y):
    """The colour of the sky at a pixel: the same gradients the SVG draws, so
    that the haze over the far dunes is exactly the sky behind them."""
    c = look(SKY_TAB, y / HORIZON)
    for rx, ry, tab in GLOWS:
        r = math.hypot((x - SUN_X) / rx, (y - SUN_Y) / ry)
        if r < 1:
            f = r * STOPS
            i = min(int(f), STOPS - 1)
            a, b, f = tab[i], tab[i + 1], f - i
            alpha = a[3] + (b[3] - a[3]) * f
            c = tuple(c[k] + (a[k] + (b[k] - a[k]) * f - c[k]) * alpha for k in range(3))
    return c


def field(x, z, sin=math.sin, exp=math.exp):
    """The sand at a point on the ground: its height, and how far through
    the big dune and the small one the point is (0 at the foot of the
    windward slope, BRINK at the crest, 1 at the foot of the slip face)."""
    u = x * CU + z * SU  # downwind
    v = z * CU - x * SU  # along the crests
    # The big dunes. Their crests wander, and swell and die away.
    w = (u + 20 * sin(v * 0.0105 + 0.4) + 9 * sin(v * 0.027 + u * 0.006 + 4.0) + 6 * sin(v * 0.058 + u * 0.011 + 1.0)
         + 2.4 * sin(v * 0.125 + 3.3) + 6 * sin(u * 0.03 + 2.2))
    big = BIG * (0.6 + 0.28 * sin(v * 0.0125 + 1.5 * sin(u * 0.0085 + 0.9) + 5.2) + 0.12 * sin(v * 0.047 + u * 0.02 + 0.3)
                 + 0.07 * sin(v * 0.11 + u * 0.03 + 1.9))
    Q = -w / BIG_SPACING
    Q -= math.floor(Q)
    if Q < BRINK:
        s = Q / BRINK
        H = big * s * s * (2.2 - 1.2 * s)
        # The small dunes ride the big ones' backs, and stop short of the crest.
        room = s * (1 - s) * 4
        room = room * room if room < 1 else 1.0
        # Far off they are finer than a pixel, and would only glitter.
        room *= (1 - s * s * s) * (1 - smoothstep(110, 230, z - CAM_Z))
    else:
        H = big - (Q - BRINK) * BIG_SPACING * REPOSE
        k = 0.2 * big + 0.05
        if H < k:  # the foot of the slip face curves out onto the flat
            H = k * exp(H / k - 1)
        room = 0.0
    if room <= 0:
        return H, Q, 1.0, H / BIG
    w = (u + 3.0 * sin(v * 0.05 + 1.1) + 1.3 * sin(v * 0.12 + u * 0.04 + 4.2) + 0.4 * sin(v * 0.27 + 2.0)
         + 1.6 * sin(u * 0.15 + 0.7))
    a = 0.36 + 0.72 * sin(v * 0.075 + 1.7 * sin(u * 0.05 + 0.5) + 3.0)
    if a <= 0:  # each small dune tapers to nothing at its ends
        return H, Q, 1.0, H / BIG
    top = room * TALL * (a * a * (3 - 2 * a) if a < 1 else 1.0)
    q = -w / SPACING
    q -= math.floor(q)
    if q < BRINK:
        s = q / BRINK
        h = top * s * s * (2.2 - 1.2 * s)
    else:
        # A dune too low to avalanche has a rounded back instead of a slip face.
        h = top - (q - BRINK) * SPACING * REPOSE * min(1.0, top / 0.3)
        k = 0.16 * top
        if h < k:
            h = k * exp(h / k - 1)
    return H + h, Q, q, (H + h) / BIG


def height(x, z):
    return field(x, z)[0]


def ripple(x, z, sin=math.sin, cos=math.cos):
    """The slope the wind ripples add, downwind, and whether there are any:
    slip faces are swept smooth."""
    _, Q, q, _ = field(x, z)
    mask = min(smoothstep(0.02, 0.16, q) * (1 - smoothstep(BRINK - 0.05, BRINK - 0.005, q)) + (1 if q == 1 else 0), 1)
    mask *= 1 - smoothstep(BRINK - 0.02, BRINK - 0.002, Q)
    if mask <= 0:
        return 0.0
    u = x * CU + z * SU
    v = z * CU - x * SU
    # Ripples run along the crests, waver, and now and then fork.
    phase = (u + 0.07 * sin(v * 1.9 + 0.6 * sin(u * 2.3)) + 0.16 * sin(v * 0.41 + u * 0.3)) / RIPPLE * 6.2832
    patch = 0.62 + 0.38 * sin(u * 0.83 + 1.3 * sin(v * 0.37 + 1.0))
    return mask * patch * (cos(phase) + 0.3 * cos(2 * phase + 0.8))


def shadow(x, z, h):
    """How much of the sun reaches a point: 1 in the open, 0 behind a crest,
    with an edge that softens the further the shadow has travelled."""
    worst, at, s = -1.0, 0.0, 0.09
    while s < 90:
        o = (height(x + LX * s, z + LZ * s) - h) / s - RISE
        if o > worst:
            worst, at = o, s
            if o > 0.03:
                return 0.0
        s *= 1.3
    soft = 0.014
    if worst > -3 * soft:
        # Close to the edge of a shadow: find the crest that casts it
        # exactly, or the edge comes out scalloped.
        a, b = at / 1.3, at * 1.3
        for _ in range(7):
            m1, m2 = a + (b - a) * 0.382, a + (b - a) * 0.618
            o1 = (height(x + LX * m1, z + LZ * m1) - h) / m1 - RISE
            o2 = (height(x + LX * m2, z + LZ * m2) - h) / m2 - RISE
            if o1 > o2:
                b = m2
            else:
                a = m1
            worst = max(worst, o1, o2)
    return 1 - smoothstep(-soft, soft * 0.6, worst)


def shade(x, z, h, lift, t, sx):
    """The colour of the sand at a point t away, seen at column sx."""
    e = max(0.004, 0.8 * t / FOCAL)
    hx = (height(x + e, z) - h) / e
    hz = (height(x, z + e) - h) / e
    # Ripples fade out before they get too fine to draw.
    fine = RIPPLE * FOCAL / t
    grain = smoothstep(2.8, 6.5, fine) * (1 - smoothstep(30, 70, fine))
    if grain > 0:
        r = 0.15 * grain * ripple(x, z)
        hx += r * CU
        hz += r * SU
    inv = 1 / math.sqrt(hx * hx + 1 + hz * hz)
    facing = (-hx * LIGHT[0] + LIGHT[1] - hz * LIGHT[2]) * inv
    sun = shadow(x, z, h) if facing > 0 else 0.0
    lit = clamp(facing / 0.37, 0, 1) ** 1.1 * sun
    # In shadow the sand is lit by the sky: deepest in the hollows, lighter
    # towards the crests, and steep faces pick up the warmth of the sunlit
    # sand they look at.
    c = mix(HOLLOW, SHADE, smoothstep(0.0, 1.0, lift))
    c = mix(c, BOUNCE, (0.1 + 0.26 * lift * lift) * smoothstep(0.25, 0.6, math.hypot(hx, hz)))
    if lit > 0:
        c = mix(c, look(SAND_TAB, lit), min(1, lit / 0.2))
        # Sand glints back towards a low sun: a sheen on the slopes under it.
        vx, vy, vz = CAM_X - x, EYE - h, CAM_Z - z
        k = 1 / math.sqrt(vx * vx + vy * vy + vz * vz)
        hx2, hy2, hz2 = vx * k + LIGHT[0], vy * k + LIGHT[1], vz * k + LIGHT[2]
        gloss = (-hx * hx2 + hy2 - hz * hz2) * inv / math.sqrt(hx2 * hx2 + hy2 * hy2 + hz2 * hz2)
        if gloss > 0:
            c = mix(c, (255, 232, 184), 0.5 * sun * gloss**24)
    # Haze: the far dunes sink into the sky behind them.
    fog = 0.97 * (1 - math.exp(-((t / 215) ** 1.3)))
    return mix(c, sky_at(sx, HORIZON - 1), fog)


def paint(acc, cov, a, b, ca, cb, weight):
    """Cover rows a..b of a column (a above b) with colour ca fading to cb."""
    span = b - a
    for row in range(max(0, int(a)), min(len(cov), int(b) + 1)):
        lo, hi = max(a, row), min(b, row + 1)
        if hi <= lo:
            continue
        f = ((lo + hi) / 2 - a) / span
        k = (hi - lo) * weight
        cov[row] += k
        acc[3 * row] += k * (ca[0] + (cb[0] - ca[0]) * f)
        acc[3 * row + 1] += k * (ca[1] + (cb[1] - ca[1]) * f)
        acc[3 * row + 2] += k * (ca[2] + (cb[2] - ca[2]) * f)


def column(sx, acc, cov, weight, yscale):
    """Walk away from the camera along one column of the picture, painting
    every stretch of sand that shows above what is already painted. `acc` and
    `cov` are the column's colour and how much of each pixel is covered."""
    dx = (sx - W / 2) / FOCAL

    def sample(t):
        x, z = CAM_X + t * dx, CAM_Z + t
        h, big, small, lift = field(x, z)
        return t, x, z, h, lift, (HORIZON + FOCAL * (EYE - h) / t) * yscale, big, small

    def colour(s):
        return shade(s[1], s[2], s[3], s[4], s[0], sx)

    def differ(a, b):
        return abs(a[0] - b[0]) + abs(a[1] - b[1]) + abs(a[2] - b[2])

    def split(lo, hi, left):
        """Close in on the place between two steps where `left` stops
        being true."""
        for _ in range(7):
            m = sample((lo[0] + hi[0]) / 2)
            if left(m):
                lo = m
            else:
                hi = m
        return lo, hi

    top, last, lc = float(H) * yscale, None, None

    def visit(s):
        nonlocal top, last, lc
        if s[5] >= top:
            last = lc = None
            return
        c = colour(s)
        if last and differ(c, lc) > 20:
            # The edge of a shadow lies between the last step and this one:
            # find where, or the edge comes out ragged.
            tones = {last[0]: lc, s[0]: c}

            def near(m):
                tones[m[0]] = cm = colour(m)
                return differ(cm, lc) < differ(cm, c)

            for step in split(last, s, near):
                if step[5] < top:
                    paint(acc, cov, step[5], top, tones[step[0]], lc, weight)
                    top, lc = step[5], tones[step[0]]
        if s[5] < top:
            paint(acc, cov, s[5], top, c, lc or c, weight)
            top = s[5]
        last, lc = s, c

    t, before = NEAR, None
    while t < FAR and top > 0:
        s = sample(t)
        if before:
            # Step onto both sides of any crest we have just walked over, so
            # that it is drawn exactly as sharp and as tall as it is.
            for k in (6, 7):
                if (before[k] < BRINK) != (s[k] < BRINK) and abs(before[k] - s[k]) < 0.5:
                    side = before[k] < BRINK
                    for step in split(before, s, lambda m: (m[k] < BRINK) == side):
                        visit(step)
                    break
        visit(s)
        before = s
        t += min(t * t / (FOCAL * max(EYE - s[3], 0.4)) * 0.9 / yscale, 0.0016 * t)
    return top


def strip(job):
    """A run of pixel columns, as RGBA bytes, column after column."""
    first, count, scale, samples = job
    rows = H // scale
    out = bytearray()
    for col in range(first, first + count):
        rng = random.Random(SEED * 100003 + col)
        acc, cov = [0.0] * (3 * rows), [0.0] * rows
        for i in range(samples):
            column((col + (i + 0.5) / samples) * scale, acc, cov, 1 / samples, 1 / scale)
        px = bytearray(4 * rows)
        for row in range(rows):
            k = cov[row]
            if k > 0.002:
                # A little noise before rounding, so the gradients don't band.
                for j in range(3):
                    px[4 * row + j] = int(clamp(acc[3 * row + j] / k + rng.random() + rng.random() - 0.5, 0, 255))
                px[4 * row + 3] = int(clamp(k * 255 + 0.5, 0, 255))
        out += px
    return bytes(out)


def sand(scale, samples):
    """The dunes as a PNG with a transparent sky."""
    cols, rows = W // scale, H // scale
    step = 8
    with Pool() as pool:
        strips = pool.map(strip, [(c, min(step, cols - c), scale, samples) for c in range(0, cols, step)], 1)
    by_col = b"".join(strips)
    raw = bytearray()
    for row in range(rows):
        line = bytearray(4 * cols)
        for j in range(4):
            line[j::4] = by_col[4 * row + j::4 * rows]
        raw += b"\0" + line

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", cols, rows, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b""))


def stops(tab, alpha=None):
    n = len(tab) - 1
    return "".join(
        '<stop offset="%.4f" stop-color="%s" stop-opacity="%.4f"/>'
        % (i / n, rgb(c[:3]), alpha(i / n) if alpha else (c[3] if len(c) > 3 else 1))
        for i, c in enumerate(tab)
    )


def scene(png):
    defs = (
        '<linearGradient id="sky" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="%.0f">%s</linearGradient>'
        '<radialGradient id="glow0">%s</radialGradient>'
        '<radialGradient id="glow1">%s</radialGradient>'
        '<radialGradient id="sun">%s</radialGradient>'
        '<radialGradient id="bloom">%s</radialGradient>'
        '<linearGradient id="floor" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>'
        '<linearGradient id="sides" x1="0" y1="0" x2="1" y2="0">%s</linearGradient>'
        % (
            HORIZON, stops(SKY_TAB), stops(GLOWS[0][2]), stops(GLOWS[1][2]),
            # The disc has no edge: it is only where the glow is brightest.
            stops(table(lambda t: (255, 246, 222), 48), lambda t: bell(t, 0.42) * (1 - t**4)),
            stops(table(lambda t: mix((255, 214, 160), (255, 150, 110), t), 48),
                  lambda t: (0.6 * bell(t, 0.2) + 0.4 * bell(t, 0.5)) * (1 - t**6)),
            stops(table(lambda t: (20, 18, 48), 48), lambda t: 0.82 * (t * t * (3 - 2 * t)) ** 1.1),
            stops(table(lambda t: (22, 20, 52), 48),
                  lambda t: 0.4 * max(0, 1 - t / 0.26) ** 2 + 0.22 * max(0, (t - 0.84) / 0.16) ** 2),
        )
    ) + "".join(
        # Fine noise, added and subtracted in equal measure, so the gradients
        # don't band once they are 8-bit.
        '<filter id="grain%d" filterUnits="userSpaceOnUse" x="0" y="0" width="%d" height="%d" '
        'color-interpolation-filters="sRGB"><feTurbulence type="fractalNoise" baseFrequency="0.9" '
        'numOctaves="2" seed="%d" result="n"/><feColorMatrix in="n" type="matrix" values="1 0 0 0 0 1 0 0 0 0 '
        '1 0 0 0 0 0 0 0 0 1" result="g"/><feComposite in="SourceGraphic" in2="g" operator="arithmetic" '
        'k1="0" k2="1" k3="%.3f" k4="%.4f"/></filter>' % (i, W, H, 7 + i, k, -k / 2)
        for i, k in enumerate((0.022, 0.008))
    )

    def disc(x, y, rx, ry, fill, opacity=1.0):
        return '<ellipse cx="%.0f" cy="%.0f" rx="%.0f" ry="%.0f" fill="url(#%s)" opacity="%.2f"/>' % (
            x, y, rx, ry, fill, opacity)

    body = [
        '<g filter="url(#grain0)"><rect width="%d" height="%d" fill="url(#sky)"/>' % (W, H),
        disc(SUN_X, SUN_Y, GLOWS[0][0], GLOWS[0][1], "glow0"),
        disc(SUN_X, SUN_Y, GLOWS[1][0], GLOWS[1][1], "glow1"),
        disc(SUN_X, SUN_Y, 64, 64, "sun"),
        "</g>",
        '<image width="%d" height="%d" preserveAspectRatio="none" href="data:image/png;base64,%s"/>'
        % (W, H, base64.b64encode(png).decode()),
        # The sun's light in the air in front of the far dunes, and lying low
        # along the horizon.
        disc(SUN_X, SUN_Y + 30, 1250, 300, "bloom", 0.26),
        disc(SUN_X, HORIZON + 8, 1500, 50, "bloom", 0.22),
        # The dune we stand on, in shadow, for the player bar.
        '<rect y="1170" width="%d" height="430" fill="url(#floor)"/>' % W,
        '<rect width="%d" height="%d" fill="url(#sides)"/>' % (W, H),
    ]
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d"><defs>%s</defs>'
        '<g filter="url(#grain1)">%s</g></svg>' % (W, H, W, H, defs, "".join(body))
    )


def main():
    draft = "--draft" in sys.argv
    svg = Path(__file__).resolve().parent / "dunes.svg"
    svg.write_text(scene(sand(2, 1) if draft else sand(1, 3)))
    jpg = ROOT / "src" / "scenes" / "dunes.jpg"
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "dunes.png"
        subprocess.run(["rsvg-convert", "--unlimited", "-w", str(W), "-h", str(H), "-o", str(png), str(svg)],
                       check=True)
        subprocess.run(
            ["sips", "-s", "format", "jpeg", "-s", "formatOptions", "90", str(png), "--out", str(jpg)],
            check=True, stdout=subprocess.DEVNULL,
        )
    print("%s  %d KB" % (jpg.relative_to(ROOT), jpg.stat().st_size // 1024))


if __name__ == "__main__":
    main()
