#!/usr/bin/env python3
"""Repeatable CPU and memory benchmark for Tonal on macOS (and Linux).

Runs Tonal in an isolated temp portable directory (never touching the user's real
library) with mpv routed to `ao=null` (always silent) playing a generated local
WAV tone. Samples Tonal and all descendant processes (mpv, helper watchers) via
`ps` over 30 seconds, taking the median across runs (default 2).

Usage:
    python3 bench/bench_macos.py [scenario ...] [--runs N] [--seconds S] [--bin PATH]
"""

import argparse
import json
import math
import os
import shutil
import signal
import sqlite3
import statistics
import struct
import subprocess
import sys
import tempfile
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BIN = ROOT / "target/release/tonal"
BUNDLED_MPV_DIR = Path("/Applications/Tonal.app/Contents/Helpers/mpv")

SCENARIOS = {
    "idle": {
        "play": False,
        "settings": {
            "visualizer": True,
            "sounds": False,
            "discord": False,
            "repeat": "One",
        },
    },
    "playing_waves_off": {
        "play": True,
        "settings": {
            "visualizer": False,
            "sounds": False,
            "discord": False,
            "repeat": "One",
        },
    },
    "playing_waves": {
        "play": True,
        "settings": {
            "visualizer": True,
            "sounds": False,
            "discord": False,
            "repeat": "One",
        },
    },
    "live_aurora": {
        "play": True,
        "settings": {
            "visualizer": True,
            "sounds": False,
            "discord": False,
            "repeat": "One",
            "theme": {
                "name": "Northern lights",
                "scene": "Aurora",
                "palette": "Boreal",
                "style": "Glass",
                "react": "Pulse",
                "seed": 11,
                "fps": 15,
            },
        },
    },
    "live_christmas": {
        "play": True,
        "settings": {
            "visualizer": True,
            "sounds": False,
            "discord": False,
            "repeat": "One",
            "theme": {
                "name": "Christmas eve",
                "scene": "Christmas",
                "palette": "Christmas",
                "style": "Glass",
                "react": "Sparkle",
                "seed": 25,
                "fps": 15,
            },
        },
    },
}


def generate_wav(path: Path, seconds: int = 120, rate: int = 48000) -> None:
    """Generates a deterministic local WAV file (multi-harmonic tone)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    # Build 1 second and repeat so generation is fast (~30ms).
    one_sec = bytearray(rate * 2)
    for i in range(rate):
        t = i / rate
        val = (
            0.45 * math.sin(2.0 * math.pi * 110.0 * t)
            + 0.30 * math.sin(2.0 * math.pi * 220.0 * t)
            + 0.15 * math.sin(2.0 * math.pi * 440.0 * t)
            + 0.10 * math.sin(2.0 * math.pi * 880.0 * t)
        )
        struct.pack_into("<h", one_sec, i * 2, int(val * 16000))
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        for _ in range(seconds):
            wf.writeframesraw(one_sec)


def seed_library(db_path: Path, settings: dict, wav_path: Path | None) -> None:
    """Creates a fresh Tonal v2 SQLite library with settings and optional track/playlist."""
    db_path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(str(db_path))
    cur = conn.cursor()
    cur.executescript(
        """
        PRAGMA journal_mode=WAL;
        PRAGMA foreign_keys=ON;
        CREATE TABLE tracks (
            id TEXT PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL,
            title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT, duration_secs REAL,
            artwork_url TEXT, play_url TEXT NOT NULL, meta TEXT
        );
        CREATE TABLE liked (track_id TEXT PRIMARY KEY REFERENCES tracks(id), added_at INTEGER NOT NULL);
        CREATE TABLE playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL, origin TEXT, created_at INTEGER NOT NULL);
        CREATE TABLE playlist_tracks (
            playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            track_id TEXT NOT NULL REFERENCES tracks(id),
            PRIMARY KEY(playlist_id, position)
        );
        CREATE TABLE plays (track_id TEXT NOT NULL REFERENCES tracks(id), played_at INTEGER NOT NULL);
        CREATE INDEX plays_track ON plays(track_id);
        CREATE TABLE downloads (track_id TEXT PRIMARY KEY REFERENCES tracks(id), path TEXT NOT NULL);
        CREATE TABLE local_tracks (track_id TEXT PRIMARY KEY REFERENCES tracks(id));
        CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE skips (track_id TEXT NOT NULL, artist TEXT NOT NULL, at INTEGER NOT NULL, nope INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX skips_at ON skips(at);
        PRAGMA user_version=2;
        """
    )
    # Mark seen_version so startup doesn't open the What's New dialog.
    full_settings = dict(settings)
    full_settings.setdefault("seen_version", "0.12.3")
    full_settings.setdefault("star_card_done", True)
    full_settings.setdefault("christmas_offered", 2099)
    cur.execute("INSERT INTO kv VALUES ('settings', ?)", (json.dumps(full_settings),))
    if wav_path is not None:
        tid = f"local:{wav_path}"
        cur.execute(
            "INSERT INTO tracks VALUES (?,?,?,?,?,?,?,?,?,?)",
            (tid, '"Local"', str(wav_path), "Bench Tone", "Tonal Bench", "Benchmark", 120.0, None, str(wav_path), None),
        )
        cur.execute("INSERT INTO local_tracks VALUES (?)", (tid,))
        cur.execute("INSERT INTO playlists VALUES (1, 'Bench', NULL, 1700000000000)")
        cur.execute("INSERT INTO playlist_tracks VALUES (1, 0, ?)", (tid,))
    conn.commit()
    conn.close()


def parse_ps_time(raw: str) -> float:
    """Parses ps TIME format like MM:SS.cc or HH:MM:SS or D-HH:MM:SS into seconds."""
    raw = raw.strip()
    days = 0
    if "-" in raw:
        d, raw = raw.split("-", 1)
        days = int(d)
    parts = raw.split(":")
    if len(parts) == 2:
        mins, secs = int(parts[0]), float(parts[1])
        return days * 86400 + mins * 60 + secs
    if len(parts) == 3:
        hrs, mins, secs = int(parts[0]), int(parts[1]), float(parts[2])
        return days * 86400 + hrs * 3600 + mins * 60 + secs
    return float(raw)


def ps_snapshot() -> dict[int, tuple[int, float, int, float, str]]:
    """Returns {pid: (ppid, pcpu, rss_kb, cputime_s, comm)} for all processes."""
    out = subprocess.check_output(
        ["ps", "-axo", "pid=,ppid=,%cpu=,rss=,time=,comm="],
        text=True,
    )
    table = {}
    for line in out.splitlines():
        parts = line.split(None, 5)
        if len(parts) < 6:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
            pcpu = float(parts[2])
            rss_kb = int(parts[3])
            cputime = parse_ps_time(parts[4])
            comm = parts[5].strip()
            table[pid] = (ppid, pcpu, rss_kb, cputime, comm)
        except ValueError:
            continue
    return table


def tree_pids(root_pid: int, table: dict[int, tuple[int, float, int, float, str]]) -> list[int]:
    children: dict[int, list[int]] = {}
    for pid, (ppid, *_rest) in table.items():
        children.setdefault(ppid, []).append(pid)
    found = []
    stack = [root_pid]
    while stack:
        pid = stack.pop()
        if pid in table and pid not in found:
            found.append(pid)
            stack.extend(children.get(pid, []))
    return found


def link_or_copy(src: Path, dst: Path) -> None:
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)


def run_once(
    bin_path: Path,
    scenario: str,
    seconds: int,
    warmup: int,
    wav_path: Path,
    size: str | None,
    profile_secs: int = 0,
) -> dict:
    spec = SCENARIOS[scenario]
    tmp = Path(tempfile.mkdtemp(prefix=f"tonal-bench-{scenario}-"))
    proc = None
    try:
        exe = tmp / "tonal"
        link_or_copy(bin_path, exe)
        # Portable marker forces data_dir -> tmp/data and cache_dir -> tmp/cache on macOS/Linux/Windows.
        (tmp / "portable").write_text("")
        mpv_dir = tmp / "mpv"
        mpv_dir.mkdir()
        (mpv_dir / "mpv.conf").write_text("ao=null\n")
        seed_library(tmp / "data/library.db", spec["settings"], wav_path if spec["play"] else None)

        env = dict(os.environ)
        path_parts = env.get("PATH", "").split(os.pathsep)
        if BUNDLED_MPV_DIR.is_dir() and str(BUNDLED_MPV_DIR) not in path_parts:
            env["PATH"] = str(BUNDLED_MPV_DIR) + os.pathsep + env.get("PATH", "")
        env["MPV_HOME"] = str(mpv_dir)
        env["XDG_DATA_HOME"] = str(tmp / "data")
        env["XDG_CACHE_HOME"] = str(tmp / "cache")
        if size:
            env["TONAL_DEBUG_SIZE"] = size
        if spec["play"]:
            env["TONAL_DEBUG_PLAYLIST"] = "1"

        proc = subprocess.Popen(
            [str(exe)],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )

        time.sleep(warmup)
        if proc.poll() is not None:
            raise RuntimeError(f"tonal exited early with code {proc.returncode}")

        # Optional macOS `sample` profile capture during the run.
        profile_txt = None
        if profile_secs > 0 and sys.platform == "darwin":
            prof_file = tmp / "sample.txt"
            subprocess.run(
                ["sample", str(proc.pid), str(profile_secs), "-file", str(prof_file)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            if prof_file.exists():
                profile_txt = prof_file.read_text(errors="replace")

        t0 = time.monotonic()
        snap0 = ps_snapshot()
        pids0 = tree_pids(proc.pid, snap0)
        cpu0 = {p: snap0[p][3] for p in pids0}

        rss_total_samples = []
        rss_tonal_samples = []
        rss_mpv_samples = []
        pcpu_total_samples = []
        pcpu_tonal_samples = []
        mpv_seen = False
        max_procs = len(pids0)

        for _ in range(seconds):
            time.sleep(1.0)
            snap = ps_snapshot()
            pids = tree_pids(proc.pid, snap)
            max_procs = max(max_procs, len(pids))
            rss_sum = sum(snap[p][2] for p in pids)
            pcpu_sum = sum(snap[p][1] for p in pids)
            tonal_rss = snap[proc.pid][2] if proc.pid in snap else 0
            tonal_pcpu = snap[proc.pid][1] if proc.pid in snap else 0.0
            mpv_rss = sum(snap[p][2] for p in pids if p != proc.pid and "mpv" in snap[p][4])
            if mpv_rss > 0:
                mpv_seen = True
            rss_total_samples.append(rss_sum)
            rss_tonal_samples.append(tonal_rss)
            rss_mpv_samples.append(mpv_rss)
            pcpu_total_samples.append(pcpu_sum)
            pcpu_tonal_samples.append(tonal_pcpu)

        elapsed = time.monotonic() - t0
        snap1 = ps_snapshot()
        pids1 = tree_pids(proc.pid, snap1)
        cpu1 = {p: snap1[p][3] for p in pids1}

        # Measure macOS private physical footprint after the CPU window (zero overhead on CPU).
        footprint_tonal_mb = None
        if sys.platform == "darwin":
            try:
                fp_out = subprocess.check_output(
                    ["footprint", "-p", str(proc.pid)],
                    text=True,
                    stderr=subprocess.DEVNULL,
                    timeout=5,
                )
                for line in fp_out.splitlines():
                    if "Footprint:" in line:
                        val = line.split("Footprint:", 1)[1].strip().split()
                        if len(val) >= 2:
                            num = float(val[0])
                            unit = val[1].upper()
                            if unit == "KB":
                                footprint_tonal_mb = round(num / 1024.0, 1)
                            elif unit == "MB":
                                footprint_tonal_mb = round(num, 1)
                            elif unit == "GB":
                                footprint_tonal_mb = round(num * 1024.0, 1)
                        break
            except Exception:
                pass

        total_cpu_s = sum(max(0.0, cpu1[p] - cpu0.get(p, 0.0)) for p in pids1)
        tonal_cpu_s = max(0.0, cpu1.get(proc.pid, 0.0) - cpu0.get(proc.pid, 0.0))
        mpv_cpu_s = sum(
            max(0.0, cpu1[p] - cpu0.get(p, 0.0))
            for p in pids1
            if p != proc.pid and "mpv" in snap1[p][4]
        )

        result = {
            "cpu_total": round(100.0 * total_cpu_s / elapsed, 2),
            "cpu_tonal": round(100.0 * tonal_cpu_s / elapsed, 2),
            "cpu_mpv": round(100.0 * mpv_cpu_s / elapsed, 2),
            "ps_pcpu_median": round(statistics.median(pcpu_total_samples), 2),
            "ps_pcpu_tonal_median": round(statistics.median(pcpu_tonal_samples), 2),
            "rss_total_mb": round(statistics.median(rss_total_samples) / 1024.0, 1),
            "rss_tonal_mb": round(statistics.median(rss_tonal_samples) / 1024.0, 1),
            "rss_mpv_mb": round(statistics.median(rss_mpv_samples) / 1024.0, 1),
            "footprint_tonal_mb": footprint_tonal_mb,
            "mpv_running": mpv_seen,
            "processes": max_procs,
            "elapsed": round(elapsed, 2),
        }
        if profile_txt is not None:
            result["_profile"] = profile_txt
        return result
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
            # Clean up any leftover descendants
            time.sleep(0.5)
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="Benchmark Tonal CPU & memory on macOS/Linux")
    parser.add_argument("scenarios", nargs="*", default=["idle", "playing_waves", "live_aurora"])
    parser.add_argument("--runs", type=int, default=2)
    parser.add_argument("--seconds", type=int, default=30)
    parser.add_argument("--warmup", type=int, default=8)
    parser.add_argument("--bin", type=Path, default=DEFAULT_BIN)
    parser.add_argument("--size", type=str, default="1240x780")
    parser.add_argument("--out", type=Path, default=None)
    parser.add_argument("--profile-secs", type=int, default=0)
    parser.add_argument("--profile-out", type=Path, default=None)
    args = parser.parse_args()

    if not args.bin.is_file():
        print(f"Binary not found: {args.bin}", file=sys.stderr)
        sys.exit(1)

    wav_dir = Path(tempfile.mkdtemp(prefix="tonal-bench-wav-"))
    wav_path = wav_dir / "tone.wav"
    generate_wav(wav_path, seconds=max(120, args.seconds + args.warmup + 30))

    summary = {}
    try:
        for name in args.scenarios:
            if name not in SCENARIOS:
                print(f"Unknown scenario: {name} (choices: {', '.join(SCENARIOS)})", file=sys.stderr)
                sys.exit(1)
            runs = []
            for r in range(args.runs):
                prof_s = args.profile_secs if r == 0 else 0
                sample = run_once(args.bin, name, args.seconds, args.warmup, wav_path, args.size, prof_s)
                if "_profile" in sample and args.profile_out:
                    args.profile_out.mkdir(parents=True, exist_ok=True)
                    (args.profile_out / f"{name}.sample.txt").write_text(sample.pop("_profile"))
                else:
                    sample.pop("_profile", None)
                print(f"  {name} run {r + 1}/{args.runs}: {json.dumps(sample)}", flush=True)
                runs.append(sample)
                time.sleep(1.5)
            med = {
                k: round(statistics.median(r[k] for r in runs), 2)
                for k in ("cpu_total", "cpu_tonal", "cpu_mpv", "ps_pcpu_median", "rss_total_mb", "rss_tonal_mb", "rss_mpv_mb")
            }
            fps = [r["footprint_tonal_mb"] for r in runs if r.get("footprint_tonal_mb") is not None]
            if fps:
                med["footprint_tonal_mb"] = round(statistics.median(fps), 1)
            med["mpv_running"] = all(r["mpv_running"] for r in runs)
            med["runs"] = runs
            summary[name] = med
            fp_str = f", fp={med['footprint_tonal_mb']:4.1f} MB" if "footprint_tonal_mb" in med else ""
            print(
                f"MEDIAN {name:<18} cpu={med['cpu_total']:5.2f}% (tonal={med['cpu_tonal']:5.2f}%, mpv={med['cpu_mpv']:4.2f}%, ps%={med['ps_pcpu_median']:5.2f}%)  "
                f"rss={med['rss_total_mb']:5.1f} MB (tonal={med['rss_tonal_mb']:5.1f}, mpv={med['rss_mpv_mb']:4.1f}{fp_str})",
                flush=True,
            )
    finally:
        shutil.rmtree(wav_dir, ignore_errors=True)

    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    main()
