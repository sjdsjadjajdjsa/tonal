"""Draws Tonal's icon and writes every size the builds use.

    python3 packaging/icon/make.py
    (needs rsvg-convert, `brew install librsvg`, and fonttools, `pip install fonttools`)

Writes:
  packaging/icon/tonal.svg    the icon, tile filling the canvas
  packaging/icon/tonal-christmas.svg
                              the December icon: the same wave on a snowy night,
                              with string lights, a Santa hat and a star
  ui/icon-christmas.png       256 px, shown as the window and Dock icon in December
  ui/icon.png                 256 px: window icon, Linux, the website
  packaging/windows/tonal.ico 16 to 256 px
  packaging/macos/icon.png    1024 px on Apple's grid (an 824 px tile with a 100 px
                              margin), so macOS shows it as-is instead of putting it
                              on a white tile
  packaging/macos/dmg-background.tiff
                              the window the .dmg opens to (packaging/macos/dmg.py),
                              at 1x and 2x
"""

import math
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "docs"))
from banner import text_path, wave  # noqa: E402
GREEN, GLOW = "#3cf07c", "#2ee06f"


def squircle(size, steps=360, n=5):
    """Apple's continuous-corner tile, as a superellipse."""
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        c, s = math.cos(t), math.sin(t)
        x = math.copysign(abs(c) ** (2 / n), c)
        y = math.copysign(abs(s) ** (2 / n), s)
        pts.append(f"{(x + 1) / 2 * size:.2f},{(y + 1) / 2 * size:.2f}")
    return "M" + "L".join(pts) + "Z"


def smooth(points):
    """A smooth curve through the points (Catmull-Rom as cubic Béziers)."""
    d = f"M{points[0][0]},{points[0][1]}"
    for i in range(len(points) - 1):
        p0 = points[max(i - 1, 0)]
        p1, p2 = points[i], points[i + 1]
        p3 = points[min(i + 2, len(points) - 1)]
        c1 = (p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6)
        c2 = (p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6)
        d += f" C{c1[0]:.2f},{c1[1]:.2f} {c2[0]:.2f},{c2[1]:.2f} {p2[0]},{p2[1]}"
    return d


def svg(canvas, tile, offset):
    """The icon drawn in a 100-unit tile, scaled to `tile` px at `offset` on a `canvas` px image."""
    wave = smooth([(-6, 66), (12, 62), (30, 36), (44, 50), (56, 66), (70, 44), (84, 42), (106, 58)])
    scale = tile / 100
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{canvas}" height="{canvas}" viewBox="0 0 {canvas} {canvas}">
<defs>
  <clipPath id="tile"><path d="{squircle(100)}"/></clipPath>
  <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#1c1f26"/><stop offset="1" stop-color="#0a0b0e"/>
  </linearGradient>
  <linearGradient id="fill" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.3" stop-color="{GLOW}" stop-opacity="0.45"/><stop offset="1" stop-color="{GLOW}" stop-opacity="0"/>
  </linearGradient>
  <filter id="glow" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="2.4"/></filter>
</defs>
<g transform="translate({offset} {offset}) scale({scale})" clip-path="url(#tile)">
  <rect width="100" height="100" fill="url(#bg)"/>
  <path d="{wave} L106,106 L-6,106 Z" fill="url(#fill)"/>
  <path d="{wave}" fill="none" stroke="{GLOW}" stroke-width="6" stroke-linecap="round" filter="url(#glow)" opacity="0.7"/>
  <path d="{wave}" fill="none" stroke="{GREEN}" stroke-width="5" stroke-linecap="round"/>
</g>
</svg>
"""


def curve_points(points, steps=24):
    """Points along the same Catmull-Rom curve `smooth` draws."""
    out = []
    for i in range(len(points) - 1):
        p0 = points[max(i - 1, 0)]
        p1, p2 = points[i], points[i + 1]
        p3 = points[min(i + 2, len(points) - 1)]
        c1 = (p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6)
        c2 = (p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6)
        for k in range(steps):
            t = k / steps
            u = 1 - t
            out.append((
                u**3 * p1[0] + 3 * u * u * t * c1[0] + 3 * u * t * t * c2[0] + t**3 * p2[0],
                u**3 * p1[1] + 3 * u * u * t * c1[1] + 3 * u * t * t * c2[1] + t**3 * p2[1],
            ))
    out.append(points[-1])
    return out


def along(points, spacing):
    """Evenly spaced points along a polyline."""
    out, left = [], 0.0
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        length = math.hypot(x1 - x0, y1 - y0)
        d = left
        while d <= length:
            t = d / length
            out.append((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t))
            d += spacing
        left = d - length
    return out


def christmas_svg(canvas, tile, offset):
    """The December icon: the wave as a green hill on a snowy night, lit with string
    lights, a Santa hat on its peak and a star above. Drawn back to front: sky and
    aurora, a far ridge with pines, the hill, the lights, the hat, the snow."""
    knots = [(-6, 66), (12, 62), (30, 36), (44, 50), (56, 66), (70, 44), (84, 42), (106, 58)]
    wave = smooth(knots)
    scale = tile / 100
    ridge = curve_points(knots)

    # The hat sits on the left peak.
    px, py = min((p for p in ridge if 20 < p[0] < 40), key=lambda p: p[1])

    # The wire runs a little inside the hill, following the ridge, and sags between bulbs.
    inset = []
    for i in range(1, len(ridge) - 1):
        tx, ty = ridge[i + 1][0] - ridge[i - 1][0], ridge[i + 1][1] - ridge[i - 1][1]
        length = math.hypot(tx, ty)
        inset.append((ridge[i][0] - ty / length * 4.9, ridge[i][1] + tx / length * 4.9))
    stops = along(inset, 5.3)
    nodes, mids = stops[0::2], stops[1::2]  # the first node is off the tile's left edge
    wire = f"M{nodes[0][0]:.2f},{nodes[0][1]:.2f}"
    for a, b, m in zip(nodes, nodes[1:], mids):
        cx, cy = 2 * m[0] - (a[0] + b[0]) / 2, 2 * (m[1] + 1.1) - (a[1] + b[1]) / 2
        wire += f" Q{cx:.2f},{cy:.2f} {b[0]:.2f},{b[1]:.2f}"
    wire += f" L{inset[-1][0]:.2f},{inset[-1][1]:.2f}"
    colors = ["#ff5d5d", "#ffcf4a", "#5fc4ff", "#fff3d6"]
    glows, bulbs = [], []
    lit = [n for n in nodes if 5 < n[0] < 95 and abs(n[0] - px) > 3]  # none under the hat
    for i, (x, y) in enumerate(lit):
        c = colors[i % len(colors)]
        glows.append(f'<circle cx="{x:.2f}" cy="{y + 2.6:.2f}" r="4.6" fill="{c}" fill-opacity="0.5"/>')
        bulbs.append(
            f'<rect x="{x - 0.85:.2f}" y="{y - 0.5:.2f}" width="1.7" height="1.5" rx="0.4" fill="#0a3323"/>'
            f'<ellipse cx="{x:.2f}" cy="{y + 2.7:.2f}" rx="1.9" ry="2.25" fill="{c}"/>'
            f'<ellipse cx="{x - 0.6:.2f}" cy="{y + 1.9:.2f}" rx="0.6" ry="0.8" fill="#ffffff" fill-opacity="0.75"/>'
        )

    star_pts = []
    for i in range(10):
        r = 7.4 if i % 2 == 0 else 3.5
        a = -math.pi / 2 + i * math.pi / 5
        star_pts.append(f"{79 + r * math.cos(a):.2f},{19 + r * math.sin(a):.2f}")
    star = "M" + "L".join(star_pts) + "Z"

    far = smooth([(-6, 53), (14, 57), (34, 52), (50, 49), (66, 54), (84, 50), (106, 45)])
    pines = ""
    for x, y, h in ((6.5, 56.5, 10.5), (13, 58, 7), (47, 50.5, 12), (53.5, 51, 8.5), (97, 48, 9)):
        w = h * 0.42
        for k in range(3):  # three stacked tiers
            top, bottom = y - h + k * h * 0.24, y - h + (k + 1.25) * h * 0.4
            half = w * (0.5 + k * 0.25)
            pines += f"M{x},{top:.2f} L{x + half:.2f},{bottom:.2f} L{x - half:.2f},{bottom:.2f} Z"

    far_flakes = [(9, 13), (22, 8), (41, 21), (55, 9), (63, 30), (92, 34), (15, 44), (36, 13)]
    mid_flakes = [(13, 27), (48, 15), (60, 20), (93, 11), (66, 8.5)]
    near_flakes = [(8, 38), (57, 38), (94, 31)]
    flakes = (
        "".join(f'<circle cx="{x}" cy="{y}" r="0.5" fill="#dbe9ff" fill-opacity="0.6"/>' for x, y in far_flakes)
        + "".join(f'<circle cx="{x}" cy="{y}" r="0.95" fill="#ffffff" fill-opacity="0.85"/>' for x, y in mid_flakes)
    )
    near = "".join(f'<circle cx="{x}" cy="{y}" r="1.6" fill="#ffffff" fill-opacity="0.8"/>' for x, y in near_flakes)

    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{canvas}" height="{canvas}" viewBox="0 0 {canvas} {canvas}">
<defs>
  <clipPath id="tile"><path d="{squircle(100)}"/></clipPath>
  <clipPath id="hill"><path d="{wave} L106,106 L-6,106 Z"/></clipPath>
  <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#080d24"/><stop offset="0.45" stop-color="#12254f"/><stop offset="0.75" stop-color="#1d4a73"/>
  </linearGradient>
  <radialGradient id="horizon" cx="0.5" cy="0.62" r="0.55">
    <stop offset="0" stop-color="#3fb6a8" stop-opacity="0.38"/><stop offset="1" stop-color="#3fb6a8" stop-opacity="0"/>
  </radialGradient>
  <linearGradient id="far" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.42" stop-color="#245a70"/><stop offset="0.7" stop-color="#143a50"/>
  </linearGradient>
  <linearGradient id="fill" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.34" stop-color="#27c46a"/><stop offset="0.6" stop-color="#128a4d"/><stop offset="0.9" stop-color="#0a5236"/>
  </linearGradient>
  <linearGradient id="rim" x1="0" y1="0" x2="1" y2="0">
    <stop offset="0" stop-color="#8dffb8"/><stop offset="0.3" stop-color="#d9ffe6"/><stop offset="0.8" stop-color="#b4ffd0"/><stop offset="1" stop-color="#7df5aa"/>
  </linearGradient>
  <linearGradient id="snow" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#cfdff5"/>
  </linearGradient>
  <linearGradient id="drift" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.85" stop-color="#ffffff"/><stop offset="1" stop-color="#d4e2f7"/>
  </linearGradient>
  <linearGradient id="driftfar" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.79" stop-color="#e9f1fc"/><stop offset="0.9" stop-color="#b3c9ea"/>
  </linearGradient>
  <linearGradient id="hat" x1="0" y1="0" x2="1" y2="1">
    <stop offset="0" stop-color="#ff6a5c"/><stop offset="0.55" stop-color="#e3303a"/><stop offset="1" stop-color="#a81527"/>
  </linearGradient>
  <radialGradient id="fluff" cx="0.38" cy="0.3" r="0.75">
    <stop offset="0.35" stop-color="#ffffff"/><stop offset="1" stop-color="#bccfee"/>
  </radialGradient>
  <linearGradient id="star" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#fff6c2"/><stop offset="1" stop-color="#ffbd2e"/>
  </linearGradient>
  <radialGradient id="halo" cx="0.5" cy="0.5" r="0.5">
    <stop offset="0" stop-color="#ffe08a" stop-opacity="0.6"/><stop offset="0.45" stop-color="#ffd45c" stop-opacity="0.16"/><stop offset="1" stop-color="#ffd45c" stop-opacity="0"/>
  </radialGradient>
  <filter id="aurora" filterUnits="userSpaceOnUse" x="-30" y="-30" width="160" height="160"><feGaussianBlur stdDeviation="5"/></filter>
  <filter id="glow" filterUnits="userSpaceOnUse" x="-30" y="-30" width="160" height="160"><feGaussianBlur stdDeviation="2.2"/></filter>
  <filter id="soft" filterUnits="userSpaceOnUse" x="-30" y="-30" width="160" height="160"><feGaussianBlur stdDeviation="1.3"/></filter>
  <filter id="near" filterUnits="userSpaceOnUse" x="-30" y="-30" width="160" height="160"><feGaussianBlur stdDeviation="0.45"/></filter>
</defs>
<g transform="translate({offset} {offset}) scale({scale})" clip-path="url(#tile)">
  <rect width="100" height="100" fill="url(#bg)"/>
  <g filter="url(#aurora)" fill="none" stroke-linecap="round">
    <path d="M-10,30 C16,12 40,34 62,22 C76,14 90,20 112,6" stroke="#35e0a0" stroke-width="9" opacity="0.3"/>
    <path d="M-10,16 C20,6 38,22 60,10" stroke="#5c8dff" stroke-width="8" opacity="0.28"/>
  </g>
  <rect width="100" height="100" fill="url(#horizon)"/>
  {flakes}
  <circle cx="79" cy="19" r="17" fill="url(#halo)"/>
  <path d="{star}" fill="#ffc94a" opacity="0.7" filter="url(#soft)"/>
  <path d="{star}" fill="url(#star)" stroke="url(#star)" stroke-width="1.5" stroke-linejoin="round"/>
  <path d="{far} L106,106 L-6,106 Z" fill="url(#far)"/>
  <path d="{far}" fill="none" stroke="#bfe3f2" stroke-width="0.9" opacity="0.25"/>
  <path d="{pines}" fill="#0f3145"/>
  <path d="{wave}" fill="none" stroke="#3cf07c" stroke-width="5" filter="url(#glow)" opacity="0.35"/>
  <path d="{wave} L106,106 L-6,106 Z" fill="url(#fill)"/>
  <g clip-path="url(#hill)">
    <path d="{wave}" fill="none" stroke="#56f596" stroke-width="13" filter="url(#glow)" opacity="0.75"/>
    <ellipse cx="{px + 1:.2f}" cy="{py + 3.2:.2f}" rx="10" ry="3.2" fill="#04301f" opacity="0.7" filter="url(#soft)"/>
    <path d="{wave}" fill="none" stroke="url(#rim)" stroke-width="3"/>
    <g filter="url(#glow)">{"".join(glows)}</g>
  </g>
  <path d="{wire}" fill="none" stroke="#06281b" stroke-width="0.55" stroke-linecap="round" opacity="0.85"/>
  {"".join(bulbs)}
  <g transform="translate({px:.2f} {py + 1.6:.2f}) rotate(-9)">
    <path d="M-7.6,0 C-7.4,-9 -2,-16.5 5.5,-17.2 C10.5,-17.6 14,-13.6 14.6,-8.6 C12,-11.4 8.6,-11 7.2,-7.4 C6.2,-4.8 6.6,-2 7.8,0 Z" fill="url(#hat)"/>
    <path d="M-4.6,-4.6 C-3.6,-9 -0.6,-12.8 3.6,-14.4" fill="none" stroke="#ffa59a" stroke-width="1.2" stroke-linecap="round" opacity="0.6"/>
    <circle cx="14.4" cy="-7.4" r="3.6" fill="url(#fluff)"/>
    <path d="M-7.4,1.3 Q0,-0.7 7.4,1.3" fill="none" stroke="#7d93bd" stroke-width="6.2" stroke-linecap="round" opacity="0.35"/>
    <path d="M-7.4,0.4 Q0,-1.6 7.4,0.4" fill="none" stroke="url(#snow)" stroke-width="5.8" stroke-linecap="round"/>
  </g>
  <path d="M-6,81 C12,76 28,83 46,80 C64,77 82,75 106,80 L106,106 L-6,106 Z" fill="#062a26" opacity="0.6" filter="url(#glow)"/>
  <path d="M-6,84 C12,79.5 28,85.5 46,83 C64,80.5 82,79 106,83.5 L106,106 L-6,106 Z" fill="url(#driftfar)"/>
  <path d="M-6,84 C12,79.5 28,85.5 46,83 C64,80.5 82,79 106,83.5" fill="none" stroke="#ffffff" stroke-width="0.8" opacity="0.7"/>
  <path d="M-6,89 C12,93 32,84 54,87.5 C72,90.5 90,92 106,87 L106,106 L-6,106 Z" fill="#6f8fc4" opacity="0.55" filter="url(#soft)" transform="translate(0 -1.2)"/>
  <path d="M-6,89 C12,93 32,84 54,87.5 C72,90.5 90,92 106,87 L106,106 L-6,106 Z" fill="url(#drift)"/>
  <g filter="url(#near)">{near}</g>
</g>
</svg>
"""


def render(source, size, out):
    subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), "-o", str(out), str(source)],
        check=True,
    )


def ico(pngs, out):
    """A Windows .ico holding each PNG as is (Vista and later read PNG entries)."""
    header = struct.pack("<HHH", 0, 1, len(pngs))
    entries, data = b"", b""
    offset = 6 + 16 * len(pngs)
    for size, png in pngs:
        side = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(png), offset + len(data))
        data += png
    out.write_bytes(header + entries + data)


def dmg_background():
    """640 x 400, light so Finder's black file names stay readable. The icons sit at
    (160, 200) and (480, 200), as packaging/macos/dmg.py places them."""
    W, H = 640, 400
    title, title_w = text_path("Inter-SemiBold.ttf", "Drag Tonal to Applications", 22, 0, 0)
    hint, hint_w = text_path("Inter-Regular.ttf", "Then open it from your Applications folder", 13, 0, 0)
    waves = [
        (520, 14, 360, [(1, 1.0, 0.4), (2, 0.35, 1.3)], 0.10),
        (420, 11, 370, [(1, 1.0, 2.1), (3, 0.25, 0.4)], 0.16),
        (330, 8, 380, [(1, 1.0, 4.0), (2, 0.3, 2.2)], 0.24),
    ]
    layers = "".join(
        f'<path d="{wave(period, amp, mid, harmonics, W, H)}" fill="#13a64b" fill-opacity="{alpha}"/>'
        for period, amp, mid, harmonics, alpha in waves
    )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">
<defs>
  <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#fbfbfc"/><stop offset="1" stop-color="#eef0f2"/>
  </linearGradient>
  <radialGradient id="glow" cx="0.5" cy="1.1" r="0.8">
    <stop offset="0" stop-color="#1ed760" stop-opacity="0.16"/><stop offset="1" stop-color="#1ed760" stop-opacity="0"/>
  </radialGradient>
</defs>
<rect width="{W}" height="{H}" fill="url(#bg)"/>
<rect width="{W}" height="{H}" fill="url(#glow)"/>
{layers}
<path transform="translate({(W - title_w) / 2:.1f} 74)" d="{title}" fill="#111113"/>
<path transform="translate({(W - hint_w) / 2:.1f} 100)" d="{hint}" fill="#6b6b74"/>
<g fill="none" stroke="#9a9aa3" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
  <path d="M262 196 H372"/>
  <path d="M360 184 L374 196 L360 208"/>
</g>
</svg>
"""


def main():
    here = Path(__file__).resolve().parent
    full = here / "tonal.svg"
    full.write_text(svg(1024, 1024, 0))
    render(full, 256, ROOT / "ui" / "icon.png")

    winter = here / "tonal-christmas.svg"
    winter.write_text(christmas_svg(1024, 1024, 0))
    render(winter, 256, ROOT / "ui" / "icon-christmas.png")
    mac_winter = here / "tonal-christmas-macos.svg"
    mac_winter.write_text(christmas_svg(1024, 824, 100))
    render(mac_winter, 1024, ROOT / "packaging" / "macos" / "icon-christmas.png")
    mac_winter.unlink()

    mac = here / "tonal-macos.svg"
    mac.write_text(svg(1024, 824, 100))
    render(mac, 1024, ROOT / "packaging" / "macos" / "icon.png")
    mac.unlink()

    tmp = here / "ico.png"
    pngs = []
    for size in (16, 24, 32, 48, 64, 128, 256):
        render(full, size, tmp)
        pngs.append((size, tmp.read_bytes()))
    tmp.unlink()
    ico(pngs, ROOT / "packaging" / "windows" / "tonal.ico")

    bg = here / "dmg-background.svg"
    bg.write_text(dmg_background())
    one, two = here / "bg.png", here / "bg@2x.png"
    for width, png in ((640, one), (1280, two)):
        subprocess.run(["rsvg-convert", "-w", str(width), "-o", str(png), str(bg)], check=True)
    out = ROOT / "packaging" / "macos" / "dmg-background.tiff"
    subprocess.run(["tiffutil", "-cathidpicheck", str(one), str(two), "-out", str(out)], check=True)
    for f in (bg, one, two):
        f.unlink()


if __name__ == "__main__":
    main()
