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
    lights, a Santa hat on its peak and a star above."""
    knots = [(-6, 66), (12, 62), (30, 36), (44, 50), (56, 66), (70, 44), (84, 42), (106, 58)]
    wave = smooth(knots)
    scale = tile / 100
    rng = __import__("random").Random(25)
    flakes = []
    for _ in range(26):
        x, y = rng.uniform(4, 96), rng.uniform(4, 34)
        if math.hypot(x - 80, y - 18) < 8 or (22 < x < 44 and y > 14):
            continue
        r = rng.choice((0.55, 0.7, 0.9, 1.15))
        flakes.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r}" fill="#ffffff" fill-opacity="{rng.uniform(0.45, 0.95):.2f}"/>')
    colors = ["#ff5a5f", "#ffd45c", "#6cc6ff", "#ffffff"]
    path = [p for p in curve_points(knots) if 2 < p[0] < 98]
    bulbs = []
    for i, (x, y) in enumerate(along(path, 8.5)[1:]):
        c = colors[i % len(colors)]
        bulbs.append(
            f'<circle cx="{x:.1f}" cy="{y + 3.6:.1f}" r="3.2" fill="{c}" fill-opacity="0.35" filter="url(#soft)"/>'
            f'<circle cx="{x:.1f}" cy="{y + 3.4:.1f}" r="1.45" fill="{c}"/>'
        )
    star = "M80,11.5 L81.7,16 L86.5,16.2 L82.7,19.1 L84,23.7 L80,21 L76,23.7 L77.3,19.1 L73.5,16.2 L78.3,16 Z"
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{canvas}" height="{canvas}" viewBox="0 0 {canvas} {canvas}">
<defs>
  <clipPath id="tile"><path d="{squircle(100)}"/></clipPath>
  <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#16243f"/><stop offset="1" stop-color="#070b14"/>
  </linearGradient>
  <linearGradient id="fill" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0.3" stop-color="{GLOW}" stop-opacity="0.45"/><stop offset="1" stop-color="{GLOW}" stop-opacity="0.08"/>
  </linearGradient>
  <linearGradient id="snow" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#d6e4f5"/>
  </linearGradient>
  <radialGradient id="halo" cx="0.5" cy="0.5" r="0.5">
    <stop offset="0" stop-color="#ffd45c" stop-opacity="0.55"/><stop offset="1" stop-color="#ffd45c" stop-opacity="0"/>
  </radialGradient>
  <filter id="glow" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="2.4"/></filter>
  <filter id="soft" x="-100%" y="-100%" width="300%" height="300%"><feGaussianBlur stdDeviation="1.2"/></filter>
</defs>
<g transform="translate({offset} {offset}) scale({scale})" clip-path="url(#tile)">
  <rect width="100" height="100" fill="url(#bg)"/>
  {"".join(flakes)}
  <circle cx="80" cy="18" r="11" fill="url(#halo)"/>
  <path d="{star}" fill="#ffd45c"/>
  <path d="{wave} L106,106 L-6,106 Z" fill="url(#fill)"/>
  <path d="M-6,88 C14,82 30,90 50,86 C70,82 84,90 106,84 L106,106 L-6,106 Z" fill="url(#snow)"/>
  <path d="{wave}" fill="none" stroke="{GLOW}" stroke-width="6" stroke-linecap="round" filter="url(#glow)" opacity="0.7"/>
  <path d="{wave}" fill="none" stroke="{GREEN}" stroke-width="5" stroke-linecap="round"/>
  {"".join(bulbs)}
  <g transform="translate(30 34.5) rotate(-12)">
    <path d="M-7.5,0 C-6,-8 -2,-15 6,-17 C9,-17.5 12,-15 13.5,-12 C10,-13.5 6,-12 4.5,-8 C3.5,-5 4,-2 6.5,0 Z" fill="#e23b3b"/>
    <path d="M-4.6,-3.5 C-3.6,-8 -1,-12 3,-14.2" fill="none" stroke="#ff7a7a" stroke-width="1.1" stroke-linecap="round" opacity="0.55"/>
    <rect x="-9" y="-2.2" width="17.5" height="5" rx="2.5" fill="url(#snow)"/>
    <circle cx="14.2" cy="-11.6" r="3" fill="url(#snow)"/>
  </g>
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
