#!/usr/bin/env python3
"""Captures and diffs Tonal debug snapshots across themes and window sizes.

Uses `--features debug-hooks` (`TONAL_DEBUG_SNAPSHOT`, `TONAL_DEBUG_SIZE`) in an
isolated portable temp dir with `ao=null`. Pure-Python PNG decoder (stdlib only)
computes exact per-channel pixel diffs.

Usage:
    python3 bench/snapshots.py capture <out_dir> [--bin PATH]
    python3 bench/snapshots.py diff <before_dir> <after_dir>
"""

import argparse
import json
import os
import shutil
import signal
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BIN = ROOT / "target/release/tonal"
BUNDLED_MPV_DIR = Path("/Applications/Tonal.app/Contents/Helpers/mpv")

# Deterministic theme specs (`speed: 0.0` freezes animation time at 0; `fps: 15` on
# illustrated scenes lets `Still::frame()` settle after `TONAL_DEBUG_SIZE` resize).
THEMES = {
    "classic": {
        "name": "Classic",
        "scene": "Classic",
        "palette": "Mono",
        "style": "Clear",
        "seed": 1,
        "speed": 0.0,
        "fps": 0,
    },
    "christmas_glass": {
        "name": "Christmas eve",
        "scene": "Christmas",
        "palette": "Christmas",
        "style": "Glass",
        "react": "Sparkle",
        "seed": 25,
        "speed": 0.0,
        "fps": 15,
        "dim": 0.28,
    },
    "lowtide_glass": {
        "name": "Low tide",
        "scene": "Tide",
        "palette": "Lagoon",
        "style": "Glass",
        "react": "Sparkle",
        "seed": 7,
        "speed": 0.0,
        "fps": 15,
        "dim": 0.28,
    },
    "pines_solid": {
        "name": "Misty pines",
        "scene": "Pines",
        "palette": "Moss",
        "style": "Solid",
        "react": "Flow",
        "seed": 3,
        "speed": 0.0,
        "fps": 15,
        "dim": 0.28,
    },
    "aurora_glass": {
        "name": "Northern lights",
        "scene": "Aurora",
        "palette": "Boreal",
        "style": "Glass",
        "react": "Pulse",
        "seed": 11,
        "speed": 0.0,
        "fps": 0,
        "dim": 0.28,
    },
}

SIZES = {
    "small": "940x520",
    "default": "1240x780",
    "large": "1600x1000",
}

# Interactive Glass layout checks: side panel open/close and live window resizes.
GLASS_INTERACTIVE_THEMES = ("christmas_glass", "aurora_glass")
GLASS_INTERACTIVE_SHOTS = (
    "side_closed",
    "side_open",
    "side_reclosed",
    "resize_940_immediate",
    "resize_940_settled",
    "resize_940_side_open",
    "resize_1600_side_open",
    "resize_1600_side_closed",
)


def seed_db(db_path: Path, theme: dict) -> None:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path))
    cur = conn.cursor()
    cur.executescript(
        """
        PRAGMA journal_mode=WAL;
        CREATE TABLE tracks (
            id TEXT PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL,
            title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT, duration_secs REAL,
            artwork_url TEXT, play_url TEXT NOT NULL, meta TEXT
        );
        CREATE TABLE liked (track_id TEXT PRIMARY KEY, added_at INTEGER NOT NULL);
        CREATE TABLE playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL, origin TEXT, created_at INTEGER NOT NULL);
        CREATE TABLE playlist_tracks (playlist_id INTEGER NOT NULL, position INTEGER NOT NULL, track_id TEXT NOT NULL, PRIMARY KEY(playlist_id, position));
        CREATE TABLE plays (track_id TEXT NOT NULL, played_at INTEGER NOT NULL);
        CREATE TABLE downloads (track_id TEXT PRIMARY KEY, path TEXT NOT NULL);
        CREATE TABLE local_tracks (track_id TEXT PRIMARY KEY);
        CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE skips (track_id TEXT NOT NULL, artist TEXT NOT NULL, at INTEGER NOT NULL, nope INTEGER NOT NULL DEFAULT 0);
        PRAGMA user_version=2;
        """
    )
    settings = {
        "seen_version": "0.12.3",
        "star_card_done": True,
        "christmas_offered": 2099,
        "sounds": False,
        "discord": False,
        "motion": False,
        "theme": theme,
    }
    cur.execute("INSERT INTO kv VALUES ('settings', ?)", (json.dumps(settings),))
    conn.commit()
    conn.close()


def capture_one(bin_path: Path, theme_key: str, size_key: str, out_png: Path) -> None:
    tmp = Path(tempfile.mkdtemp(prefix=f"tonal-snap-{theme_key}-{size_key}-"))
    proc = None
    try:
        exe = tmp / "tonal"
        try:
            os.link(bin_path, exe)
        except OSError:
            shutil.copy2(bin_path, exe)
        (tmp / "portable").write_text("")
        mpv_dir = tmp / "mpv"
        mpv_dir.mkdir()
        (mpv_dir / "mpv.conf").write_text("ao=null\n")
        seed_db(tmp / "data/library.db", THEMES[theme_key])

        env = dict(os.environ)
        if BUNDLED_MPV_DIR.is_dir():
            env["PATH"] = str(BUNDLED_MPV_DIR) + os.pathsep + env.get("PATH", "")
        env["MPV_HOME"] = str(mpv_dir)
        env["XDG_DATA_HOME"] = str(tmp / "data")
        env["XDG_CACHE_HOME"] = str(tmp / "cache")
        env["TONAL_DEBUG_SIZE"] = SIZES[size_key]
        env["TONAL_DEBUG_SNAPSHOT"] = str(out_png)
        env["TONAL_DEBUG_SNAPSHOT_SECS"] = "3"

        out_png.parent.mkdir(parents=True, exist_ok=True)
        if out_png.exists():
            out_png.unlink()

        proc = subprocess.Popen(
            [str(exe)],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        deadline = time.monotonic() + 15.0
        while time.monotonic() < deadline:
            if out_png.exists() and out_png.stat().st_size > 1000:
                time.sleep(0.3)
                break
            time.sleep(0.2)
        if not out_png.exists() or out_png.stat().st_size == 0:
            raise RuntimeError(f"Snapshot missing for {theme_key}/{size_key}")
    finally:
        if proc is not None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except OSError:
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except OSError:
                    pass
                proc.wait(timeout=2)
        shutil.rmtree(tmp, ignore_errors=True)


def capture_glass_interactive(bin_path: Path, theme_key: str, out_dir: Path) -> None:
    tmp = Path(tempfile.mkdtemp(prefix=f"tonal-snap-live-{theme_key}-"))
    proc = None
    try:
        exe = tmp / "tonal"
        try:
            os.link(bin_path, exe)
        except OSError:
            shutil.copy2(bin_path, exe)
        (tmp / "portable").write_text("")
        mpv_dir = tmp / "mpv"
        mpv_dir.mkdir()
        (mpv_dir / "mpv.conf").write_text("ao=null\n")
        seed_db(tmp / "data/library.db", THEMES[theme_key])

        out_dir.mkdir(parents=True, exist_ok=True)
        shots = {name: out_dir / f"{theme_key}_live_{name}.png" for name in GLASS_INTERACTIVE_SHOTS}
        for p in shots.values():
            if p.exists():
                p.unlink()

        script_path = tmp / "script.txt"
        script_lines = [
            f"shot {shots['side_closed']}",
            "cmd queue",
            "wait 500",
            f"shot {shots['side_open']}",
            "cmd queue",
            "wait 500",
            f"shot {shots['side_reclosed']}",
            "size 940 520",
            "wait 100",
            f"shot {shots['resize_940_immediate']}",
            "wait 800",
            f"shot {shots['resize_940_settled']}",
            "cmd queue",
            "wait 500",
            f"shot {shots['resize_940_side_open']}",
            "size 1600 1000",
            "wait 900",
            f"shot {shots['resize_1600_side_open']}",
            "cmd queue",
            "wait 500",
            f"shot {shots['resize_1600_side_closed']}",
        ]
        script_path.write_text("\n".join(script_lines) + "\n")

        env = dict(os.environ)
        if BUNDLED_MPV_DIR.is_dir():
            env["PATH"] = str(BUNDLED_MPV_DIR) + os.pathsep + env.get("PATH", "")
        env["MPV_HOME"] = str(mpv_dir)
        env["XDG_DATA_HOME"] = str(tmp / "data")
        env["XDG_CACHE_HOME"] = str(tmp / "cache")
        env["TONAL_DEBUG_SIZE"] = SIZES["default"]
        env["TONAL_DEBUG_SCRIPT"] = str(script_path)

        proc = subprocess.Popen(
            [str(exe)],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        last_shot = shots[GLASS_INTERACTIVE_SHOTS[-1]]
        deadline = time.monotonic() + 30.0
        while time.monotonic() < deadline:
            if last_shot.exists() and last_shot.stat().st_size > 1000:
                time.sleep(0.4)
                break
            time.sleep(0.2)
        missing = [k for k, p in shots.items() if not p.exists() or p.stat().st_size == 0]
        if missing:
            raise RuntimeError(f"Interactive snapshots missing for {theme_key}: {missing}")
    finally:
        if proc is not None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except OSError:
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except OSError:
                    pass
                proc.wait(timeout=2)
        shutil.rmtree(tmp, ignore_errors=True)


def decode_png_rgba(path: Path) -> tuple[int, int, bytes]:
    """Minimal pure-Python decoder for 8-bit RGB/RGBA PNGs (as written by Rust `image`)."""
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"Not a PNG: {path}"
    pos = 8
    w = h = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            w, h, bit_depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
            assert bit_depth == 8 and comp == 0 and filt == 0 and interlace == 0
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    bpp = {2: 3, 6: 4}[color_type]
    raw = zlib.decompress(bytes(idat))
    stride = w * bpp
    out = bytearray(h * stride)
    in_pos = 0
    for y in range(h):
        ftype = raw[in_pos]
        in_pos += 1
        row_off = y * stride
        prev_off = (y - 1) * stride
        for x in range(stride):
            v = raw[in_pos]
            in_pos += 1
            a = out[row_off + x - bpp] if x >= bpp else 0
            b = out[prev_off + x] if y > 0 else 0
            c = out[prev_off + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                recon = v
            elif ftype == 1:
                recon = (v + a) & 0xFF
            elif ftype == 2:
                recon = (v + b) & 0xFF
            elif ftype == 3:
                recon = (v + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                recon = (v + pr) & 0xFF
            else:
                raise ValueError(f"Unsupported PNG filter {ftype}")
            out[row_off + x] = recon
    return w, h, bytes(out)


def diff_pngs(a: Path, b: Path) -> dict:
    w1, h1, p1 = decode_png_rgba(a)
    w2, h2, p2 = decode_png_rgba(b)
    if (w1, h1) != (w2, h2) or len(p1) != len(p2):
        return {"same_size": False, "a": f"{w1}x{h1}", "b": f"{w2}x{h2}"}
    if p1 == p2:
        return {"same_size": True, "exact": True, "max_diff": 0, "mean_diff": 0.0, "diff_pixels_pct": 0.0}
    bpp = len(p1) // (w1 * h1)
    max_d = 0
    sum_d = 0
    diff_px = 0
    for i in range(0, len(p1), bpp):
        px_diff = 0
        for c in range(bpp):
            d = abs(p1[i + c] - p2[i + c])
            if d > px_diff:
                px_diff = d
            sum_d += d
        if px_diff > 0:
            diff_px += 1
            if px_diff > max_d:
                max_d = px_diff
    total_px = w1 * h1
    return {
        "same_size": True,
        "exact": False,
        "max_diff": max_d,
        "mean_diff": round(sum_d / len(p1), 5),
        "diff_pixels_pct": round(100.0 * diff_px / total_px, 4),
    }


def expected_names(include_interactive: bool) -> list[str]:
    names = [f"{theme_key}_{size_key}.png" for theme_key in THEMES for size_key in SIZES]
    if include_interactive:
        names.extend(
            f"{theme_key}_live_{shot}.png"
            for theme_key in GLASS_INTERACTIVE_THEMES
            for shot in GLASS_INTERACTIVE_SHOTS
        )
    return names


def main() -> None:
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="cmd", required=True)
    cap = sub.add_parser("capture")
    cap.add_argument("out_dir", type=Path)
    cap.add_argument("--bin", type=Path, default=DEFAULT_BIN)
    cap.add_argument("--interactive", action="store_true", help="Also capture Glass side-panel & live-resize sequence")
    dif = sub.add_parser("diff")
    dif.add_argument("before_dir", type=Path)
    dif.add_argument("after_dir", type=Path)
    dif.add_argument("--interactive", action="store_true", help="Also diff Glass side-panel & live-resize sequence")
    args = parser.parse_args()

    if args.cmd == "capture":
        for theme_key in THEMES:
            for size_key in SIZES:
                name = f"{theme_key}_{size_key}.png"
                capture_one(args.bin, theme_key, size_key, args.out_dir / name)
                print(f"captured {name}", flush=True)
        if args.interactive:
            for theme_key in GLASS_INTERACTIVE_THEMES:
                capture_glass_interactive(args.bin, theme_key, args.out_dir)
                print(f"captured {theme_key} interactive ({len(GLASS_INTERACTIVE_SHOTS)} shots)", flush=True)
    elif args.cmd == "diff":
        all_ok = True
        for name in expected_names(args.interactive):
            a, b = args.before_dir / name, args.after_dir / name
            if not a.exists() or not b.exists():
                print(f"MISSING {name}")
                all_ok = False
                continue
            res = diff_pngs(a, b)
            if not res.get("same_size"):
                status = f"SIZE MISMATCH a={res.get('a')} b={res.get('b')}"
            elif res.get("exact"):
                status = "EXACT (max=0)"
            else:
                status = f"DIFF max={res.get('max_diff')} mean={res.get('mean_diff')} px={res.get('diff_pixels_pct')}%"
            print(f"{name:<48} {status}")
            if not res.get("same_size") or res.get("max_diff", 999) > 2:
                all_ok = False
        sys.exit(0 if all_ok else 1)


if __name__ == "__main__":
    main()
