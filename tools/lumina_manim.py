#!/usr/bin/env python3
"""
LuminaWallpaper Manim Helper & CLI
----------------------------------
1. Pre-render mode (recommended for <150MB RAM):
   python lumina_manim.py render samples/manim_fourier_waves.py FourierEpicyclesWallpaper --quality high --apply

2. Live-render stream mode (streams frames over \\.\pipe\LuminaManimStream):
   python lumina_manim.py live --width 1920 --height 1080 --fps 30
"""

import argparse
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import time
from pathlib import Path
from typing import Optional

IPC_PIPE_PATH = r"\\.\pipe\LuminaWallpaperIPC"
MANIM_STREAM_PIPE = r"\\.\pipe\LuminaManimStream"


def get_config_path() -> Path:
    appdata = os.environ.get("APPDATA")
    if appdata:
        return Path(appdata) / "LuminaWallpaper" / "config.json"
    return Path.home() / ".config" / "LuminaWallpaper" / "config.json"


def send_ipc_command(payload: dict) -> Optional[str]:
    if sys.platform != "win32":
        print(f"[dry-run IPC] {json.dumps(payload)}")
        return None
    try:
        with open(IPC_PIPE_PATH, "r+b", buffering=0) as pipe:
            pipe.write((json.dumps(payload) + "\n").encode("utf-8"))
            resp = pipe.readline().decode("utf-8", errors="ignore").strip()
            return resp
    except OSError as exc:
        print(f"[warn] Could not connect to Lumina renderer pipe ({exc}). Is lumina_renderer.exe running?")
        return None


def register_wallpaper(media_path: Path, title: str, source_script: str = "") -> Path:
    cfg_path = get_config_path()
    cfg_path.parent.mkdir(parents=True, exist_ok=True)
    if cfg_path.exists():
        cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
    else:
        cfg = {
            "preset": "balanced",
            "pause_on_fullscreen": True,
            "battery_saver": True,
            "battery_fps_cap": 20.0,
            "memory_budget_mb": 512.0,
            "monitors": [],
            "library": [],
        }

    abs_path = str(media_path.resolve())
    existing = [e for e in cfg.get("library", []) if e.get("path") == abs_path]
    if not existing:
        cfg.setdefault("library", []).append({
            "id": str(len(cfg.get("library", [])) + 1),
            "title": title,
            "path": abs_path,
            "kind": "png_sequence" if media_path.is_dir() else "video",
            "source_url": source_script,
        })
    cfg_path.write_text(json.dumps(cfg, indent=2), encoding="utf-8")
    return cfg_path


def cmd_render(args: argparse.Namespace) -> int:
    scene_file = Path(args.scene_file).resolve()
    if not scene_file.exists():
        print(f"Error: scene file not found: {scene_file}", file=sys.stderr)
        return 1

    quality_flag = {"low": "-ql", "medium": "-qm", "high": "-qh", "4k": "-qk"}[args.quality]
    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    manim_cmd = [
        sys.executable, "-m", "manim",
        quality_flag,
        "--media_dir", str(out_dir / "_manim_cache"),
        str(scene_file),
        args.scene_name,
    ]
    if args.format == "png":
        manim_cmd.extend(["--format=png"])

    print(f"[lumina_manim] Running: {' '.join(manim_cmd)}")
    res = subprocess.run(manim_cmd, check=False)
    if res.returncode != 0:
        return res.returncode

    # Locate rendered output
    if args.format == "png":
        pngs = sorted((out_dir / "_manim_cache").rglob("*.png"))
        if not pngs:
            print("Error: No PNG frames produced by Manim.", file=sys.stderr)
            return 1
        seq_dir = out_dir / f"{args.scene_name}_frames"
        seq_dir.mkdir(parents=True, exist_ok=True)
        for idx, p in enumerate(pngs):
            shutil.copy2(p, seq_dir / f"frame_{idx:04d}.png")
        final_target = seq_dir
    else:
        mp4s = sorted((out_dir / "_manim_cache").rglob(f"*{args.scene_name}*.mp4"))
        if not mp4s:
            print("Error: No MP4 file produced by Manim.", file=sys.stderr)
            return 1
        raw_mp4 = mp4s[-1]
        final_target = out_dir / f"{args.scene_name}_wallpaper.mp4"
        # Re-encode to NV12/yuv420p H.264 with faststart for zero-copy D3D11VA hardware decode
        ff_cmd = [
            "ffmpeg", "-y", "-i", str(raw_mp4),
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
            "-an", str(final_target),
        ]
        print(f"[lumina_manim] Optimizing for D3D11VA: {' '.join(ff_cmd)}")
        subprocess.run(ff_cmd, check=True)

    cfg_path = register_wallpaper(final_target, f"Manim: {args.scene_name}", str(scene_file))
    print(f"[lumina_manim] Registered {final_target} in {cfg_path}")

    if args.apply:
        send_ipc_command({
            "action": "set_wallpaper",
            "monitor_id": args.monitor,
            "path": str(final_target),
            "fit_mode": "fill",
        })
        print(f"[lumina_manim] Applied to monitor '{args.monitor}'.")
    return 0


def cmd_live(args: argparse.Namespace) -> int:
    """
    Streams live-generated mathematical animation frames (BGRA) over \\.\pipe\LuminaManimStream.
    Requires numpy. Demonstrates zero-disk, constant-memory Manim/Python live rendering.
    """
    import numpy as np

    w, h, fps = args.width, args.height, args.fps
    if sys.platform != "win32":
        print("Live pipe streaming requires Windows Named Pipes (\\\\.\\pipe\\LuminaManimStream).")
        return 1

    send_ipc_command({
        "action": "set_wallpaper",
        "monitor_id": args.monitor,
        "path": "manim://live",
        "fit_mode": "fill",
    })

    print(f"[lumina_manim] Connecting to {MANIM_STREAM_PIPE} at {w}x{h} @ {fps} FPS...")
    with open(MANIM_STREAM_PIPE, "wb", buffering=0) as pipe:
        y_grid, x_grid = np.mgrid[0:h, 0:w].astype(np.float32)
        xn = (x_grid / w) * 2.0 - 1.0
        yn = (y_grid / h) * 2.0 - 1.0
        r2 = xn * xn + yn * yn
        t = 0.0
        dt = 1.0 / fps
        frame_buf = np.empty((h, w, 4), dtype=np.uint8)
        frame_buf[:, :, 3] = 255

        while True:
            t0 = time.perf_counter()
            wave = 0.5 + 0.5 * np.sin(8.0 * np.sqrt(r2) - t * 2.5 + 2.0 * np.arctan2(yn, xn))
            frame_buf[:, :, 0] = (40 + 180 * wave).astype(np.uint8)          # B
            frame_buf[:, :, 1] = (20 + 120 * (1.0 - wave)).astype(np.uint8)  # G
            frame_buf[:, :, 2] = (15 + 90 * np.sin(t + wave)).clip(0, 255).astype(np.uint8)  # R

            header = struct.pack("<II", w, h)
            pipe.write(header)
            pipe.write(frame_buf.tobytes())
            t += dt
            elapsed = time.perf_counter() - t0
            if elapsed < dt:
                time.sleep(dt - elapsed)


def main() -> int:
    parser = argparse.ArgumentParser(description="LuminaWallpaper Manim CLI")
    sub = parser.add_subparsers(dest="command", required=True)

    p_render = sub.add_parser("render", help="Pre-render a Manim scene and register as wallpaper")
    p_render.add_argument("scene_file", help="Path to Manim .py file")
    p_render.add_argument("scene_name", help="Scene class name inside the .py file")
    p_render.add_argument("--quality", choices=["low", "medium", "high", "4k"], default="high")
    p_render.add_argument("--format", choices=["mp4", "png"], default="mp4")
    p_render.add_argument("--out-dir", default="manim_wallpapers")
    p_render.add_argument("--monitor", default="all")
    p_render.add_argument("--apply", action="store_true", help="Apply immediately via IPC")
    p_render.set_defaults(func=cmd_render)

    p_live = sub.add_parser("live", help="Stream live Python/Manim frames to LuminaWallpaper")
    p_live.add_argument("--width", type=int, default=1280)
    p_live.add_argument("--height", type=int, default=720)
    p_live.add_argument("--fps", type=int, default=30)
    p_live.add_argument("--monitor", default="all")
    p_live.set_defaults(func=cmd_live)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
