#!/usr/bin/env python3
"""
Generates a seamless looping Manim-style mathematical wallpaper (fourier_waves.mp4 + fourier_waves.gif)
using numpy + PIL + ffmpeg so sample assets are immediately ready to test.
"""

import subprocess
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw, ImageFilter


def generate_samples(out_dir: Path, width: int = 1280, height: int = 720, frames: int = 90, fps: int = 30) -> None:
    tmp_dir = out_dir / "_tmp_frames"
    tmp_dir.mkdir(parents=True, exist_ok=True)

    u = np.linspace(0.0, 2.0 * np.pi, 600, endpoint=False)
    cx, cy = width * 0.5, height * 0.5
    sx, sy = width * 0.36, height * 0.36

    curves = [
        (3.0, 2.0, 0.0, (56, 189, 248)),
        (4.0, 3.0, np.pi / 3.0, (168, 85, 247)),
        (2.0, 5.0, 2.0 * np.pi / 3.0, (34, 211, 238)),
    ]

    for i in range(frames):
        t = (i / frames) * 2.0 * np.pi
        img = Image.new("RGB", (width, height), (8, 11, 20))
        glow = Image.new("RGB", (width, height), (0, 0, 0))
        draw_glow = ImageDraw.Draw(glow)
        draw_main = ImageDraw.Draw(img)

        for fx, fy, phase, color in curves:
            xs = cx + sx * np.sin(fx * u + t + phase)
            ys = cy + sy * np.cos(fy * u - t)
            pts = list(zip(xs.tolist(), ys.tolist()))
            pts.append(pts[0])
            draw_glow.line(pts, fill=color, width=8)
            draw_main.line(pts, fill=color, width=3)

        glow = glow.filter(ImageFilter.GaussianBlur(radius=6))
        blended = Image.fromarray(
            np.clip(np.asarray(img, dtype=np.uint16) + np.asarray(glow, dtype=np.uint16) // 2, 0, 255).astype(np.uint8)
        )
        blended.save(tmp_dir / f"frame_{i:04d}.png")

    mp4_path = out_dir / "fourier_waves.mp4"
    gif_path = out_dir / "fourier_waves.gif"

    subprocess.run([
        "ffmpeg", "-y", "-framerate", str(fps),
        "-i", str(tmp_dir / "frame_%04d.png"),
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-movflags", "+faststart",
        str(mp4_path),
    ], check=True)

    subprocess.run([
        "ffmpeg", "-y", "-framerate", str(fps),
        "-i", str(tmp_dir / "frame_%04d.png"),
        "-vf", "scale=640:-1:flags=lanczos,split[s0][s1];[s0]palettegen=max_colors=128[p];[s1][p]paletteuse",
        str(gif_path),
    ], check=True)

    for p in tmp_dir.glob("*.png"):
        p.unlink()
    tmp_dir.rmdir()
    print(f"Generated {mp4_path} and {gif_path}")


if __name__ == "__main__":
    generate_samples(Path(__file__).resolve().parent)
