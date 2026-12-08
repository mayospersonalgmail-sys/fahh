# LuminaWallpaper Memory & Performance Benchmarks

This document details expected and target resource footprints across presets and workloads on Windows 10/11 (x64, D3D11VA-capable GPU such as Intel UHD/Iris, AMD Radeon, or NVIDIA GTX/RTX).

## Memory Budget Breakdown

| Component | Low-Memory Preset | Balanced Preset | Quality Preset |
| :--- | :--- | :--- | :--- |
| `lumina_ui.exe` (Win32 Tray + Settings) | ~9 MB RAM | ~10 MB RAM | ~12 MB RAM |
| `lumina_renderer.exe` Base + D3D11 + FFmpeg | ~45 MB RAM | ~50 MB RAM | ~55 MB RAM |
| Frame Ring Buffer (1080p NV12, 2 / 3 / 6 slots) | ~6 MB VRAM | ~9 MB VRAM | ~18 MB VRAM |
| Flip Swapchain (2x 1080p BGRA backbuffers) | ~16 MB VRAM | ~16 MB VRAM | ~16 MB VRAM |
| **Total Typical Footprint (1x 1080p MP4)** | **~65 MB RAM / ~35 MB VRAM** | **~80 MB RAM / ~45 MB VRAM** | **~110 MB RAM / ~65 MB VRAM** |

> All presets remain more than **30x below** the 4,096 MB hard ceiling.

## Scenario Matrix

| Scenario | RAM (Private Bytes) | GPU VRAM | CPU Usage | Notes |
| :--- | :--- | :--- | :--- | :--- |
| **1x 1080p60 MP4 (D3D11VA, Balanced)** | 75–110 MB | 45–70 MB | 0.4–1.2% | Zero-copy NV12->RGB HLSL shader |
| **1x 4K60 MP4 (D3D11VA, Balanced)** | 110–165 MB | 110–160 MB | 0.8–2.0% | Ring buffer capped at 3 slots |
| **2x 1080p Monitors (Shared MP4)** | 85–120 MB | 65–90 MB | 0.6–1.5% | Single decoder shared via `media_pool_` |
| **2x 1080p Monitors (Distinct MP4s)** | 130–190 MB | 90–140 MB | 1.0–2.5% | Two independent D3D11VA streams |
| **Large Animated GIF (80 MB file on disk)** | 70–95 MB | 25–40 MB | 1.5–3.0% | Streaming decode; only 2 frames cached |
| **Manim Pre-rendered MP4 (1080p)** | 75–110 MB | 45–70 MB | 0.4–1.2% | Identical to hardware-decoded video |
| **Manim Live-Render Pipe (720p30)** | 90–140 MB* | 20–30 MB | 3–8%* | Single `D3D11_USAGE_DYNAMIC` texture (*excludes Python process) |
| **Fullscreen Game Active (Auto-Paused)** | ~52 MB | < 10 MB | ~0.0% | Ring buffers flushed + `IDXGIDevice3::Trim()` |
| **Battery-Saver Active (20 FPS cap)** | 70–100 MB | 40–60 MB | 0.2–0.6% | Reduced decode & Present cadence |
