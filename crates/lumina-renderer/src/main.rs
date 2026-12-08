#![windows_subsystem = "windows"]

mod d3d11_ctx;
mod desktop_host;
mod gif_decoder;
mod ipc_server;
mod manim_stream;
mod memory_budget;
mod power_monitor;
mod video_decoder;

use d3d11_ctx::{D3D11Context, MonitorRenderTarget};
use desktop_host::DesktopHost;
use gif_decoder::{DecodedGifFrame, GifDecoder};
use ipc_server::IpcServer;
use lumina_common::config::{
    default_config_path, detect_media_kind, get_preset_tuning, load_config, save_config, AppConfig,
    MonitorAssignment,
};
use lumina_common::ipc::{FitMode, IpcCommand, MediaKind, PerformancePreset, RuntimeTelemetry};
use manim_stream::ManimStreamReceiver;
use memory_budget::MemoryBudgetMonitor;
use power_monitor::poll_power_and_occlusion;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use video_decoder::{DecodedVideoFrame, VideoDecoder};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_DISPLAYCHANGE, WM_QUIT,
};

struct SharedMediaSource {
    kind: MediaKind,
    video: Option<VideoDecoder>,
    gif: Option<GifDecoder>,
    manim_live: Option<ManimStreamReceiver>,
    last_video: Option<DecodedVideoFrame>,
    last_gif: Option<DecodedGifFrame>,
    playback_clock_sec: f64,
    gif_accum_ms: f64,
}

impl SharedMediaSource {
    fn release_buffers(&mut self) {
        self.last_video = None;
        self.last_gif = None;
        if let Some(v) = &mut self.video {
            v.stop();
            v.flush();
        }
        if let Some(g) = &mut self.gif {
            g.stop();
            g.flush();
        }
        if let Some(m) = &mut self.manim_live {
            m.release_gpu();
        }
    }

    fn resume(&mut self) {
        if let Some(v) = &mut self.video {
            v.start();
        }
        if let Some(g) = &mut self.gif {
            g.start();
        }
    }
}

struct MonitorPipeline {
    monitor_id: String,
    target: MonitorRenderTarget,
    assignment: MonitorAssignment,
}

fn main() {
    let cfg_path: PathBuf = default_config_path();
    let mut config: AppConfig = load_config(&cfg_path);
    let _ = save_config(&cfg_path, &config);

    let mut desktop = match DesktopHost::new() {
        Ok(d) => d,
        Err(_) => return,
    };
    let d3d = match D3D11Context::new() {
        Ok(ctx) => ctx,
        Err(_) => return,
    };

    let telemetry = Arc::new(Mutex::new(RuntimeTelemetry::default()));
    let mut ipc = IpcServer::start(Arc::clone(&telemetry));
    let mut mem_monitor = MemoryBudgetMonitor::new();

    let mut media_pool: HashMap<String, SharedMediaSource> = HashMap::new();
    let mut pipelines = rebuild_monitors(&desktop, &d3d, &config, &mut media_pool);

    let mut last_tick = Instant::now();
    let mut last_power_poll = Instant::now();
    let mut last_telemetry_poll = Instant::now();
    let mut user_paused = false;
    let mut fs_paused = false;
    let mut battery_active = false;
    let mut frame_count = 0u32;
    let mut fps_window_sec = 0.0f64;

    let mut msg = MSG::default();
    let mut running = true;

    while running {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    running = false;
                    break;
                }
                if msg.message == WM_DISPLAYCHANGE {
                    let _ = desktop.refresh_monitors();
                    pipelines = rebuild_monitors(&desktop, &d3d, &config, &mut media_pool);
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !running {
            break;
        }

        while let Some(cmd) = ipc.pop_command() {
            match cmd.action.as_str() {
                "shutdown" => {
                    running = false;
                    break;
                }
                "pause" => user_paused = true,
                "play" => user_paused = false,
                "toggle_pause" => user_paused = !user_paused,
                _ => handle_command(
                    &cmd,
                    &cfg_path,
                    &mut config,
                    &desktop,
                    &d3d,
                    &mut pipelines,
                    &mut media_pool,
                ),
            }
        }
        if !running {
            break;
        }

        let now = Instant::now();
        let dt_sec = now.duration_since(last_tick).as_secs_f64().min(0.25);
        last_tick = now;

        if now.duration_since(last_power_poll) >= Duration::from_millis(500) {
            last_power_poll = now;
            let ps = poll_power_and_occlusion(desktop.workerw_hwnd());
            let new_fs = config.pause_on_fullscreen && ps.fullscreen_app_active;
            battery_active = config.battery_saver && (ps.on_battery || ps.battery_saver_flag);

            if new_fs && !fs_paused {
                for src in media_pool.values_mut() {
                    src.release_buffers();
                }
                d3d.trim_gpu_memory();
            } else if !new_fs && fs_paused && !user_paused {
                for src in media_pool.values_mut() {
                    src.resume();
                }
            }
            fs_paused = new_fs;
        }

        if user_paused || fs_paused {
            std::thread::sleep(Duration::from_millis(100));
        } else {
            advance_media(&mut media_pool, &pipelines, dt_sec);
            present_monitors(&d3d, &mut media_pool, &pipelines);
            frame_count += 1;
        }

        fps_window_sec += dt_sec;
        if now.duration_since(last_telemetry_poll) >= Duration::from_secs(1) {
            last_telemetry_poll = now;
            let ram = mem_monitor.query_ram_mb();
            let t = RuntimeTelemetry {
                ram_mb: ram,
                vram_mb: d3d.query_vram_mb(),
                cpu_percent: mem_monitor.query_cpu_percent(),
                current_fps: if fps_window_sec > 0.0 {
                    frame_count as f64 / fps_window_sec
                } else {
                    0.0
                },
                memory_budget_mb: config.memory_budget_mb,
                paused: user_paused,
                fullscreen_paused: fs_paused,
                battery_saver_active: battery_active,
                active_monitors: pipelines.len() as u32,
            };
            if mem_monitor.is_over_soft_budget(config.memory_budget_mb)
                || mem_monitor.is_near_hard_ceiling()
            {
                for src in media_pool.values() {
                    if let Some(v) = &src.video {
                        v.set_ring_capacity(2);
                    }
                    if let Some(g) = &src.gif {
                        g.set_ring_capacity(1);
                    }
                }
                d3d.trim_gpu_memory();
            }
            *telemetry.lock().unwrap() = t;
            frame_count = 0;
            fps_window_sec = 0.0;
        }

        let tuning = get_preset_tuning(config.preset);
        let mut target_fps = tuning.max_fps;
        if battery_active {
            target_fps = target_fps.min(config.battery_fps_cap);
        }
        let target_dur = Duration::from_secs_f64(1.0 / target_fps.max(1.0));
        let elapsed = now.elapsed();
        if elapsed < target_dur {
            std::thread::sleep(target_dur - elapsed);
        }
    }

    ipc.stop();
}

fn rebuild_monitors(
    desktop: &DesktopHost,
    d3d: &D3D11Context,
    config: &AppConfig,
    media_pool: &mut HashMap<String, SharedMediaSource>,
) -> Vec<MonitorPipeline> {
    media_pool.clear();
    let tuning = get_preset_tuning(config.preset);
    let mut out = Vec::new();

    for m in desktop.monitors() {
        let w = (m.screen_rect.right - m.screen_rect.left).max(1) as u32;
        let h = (m.screen_rect.bottom - m.screen_rect.top).max(1) as u32;
        let Ok(target) = d3d.create_swap_chain(m.host_hwnd, w, h) else {
            continue;
        };

        let mut assignment = MonitorAssignment {
            monitor_id: m.id.clone(),
            wallpaper_path: String::new(),
            fit_mode: FitMode::Fill,
            paused: false,
            muted: true,
            loop_playback: true,
            speed: 1.0,
        };
        for a in &config.monitors {
            if a.monitor_id == m.id || (assignment.wallpaper_path.is_empty() && a.monitor_id == "default") {
                assignment = a.clone();
                if a.monitor_id == m.id {
                    break;
                }
            }
        }

        if !assignment.wallpaper_path.is_empty() {
            ensure_media(
                d3d,
                media_pool,
                &assignment.wallpaper_path,
                assignment.loop_playback,
                tuning.ring_buffer_frames,
            );
        }

        out.push(MonitorPipeline {
            monitor_id: m.id.clone(),
            target,
            assignment,
        });
    }
    out
}

fn ensure_media(
    d3d: &D3D11Context,
    media_pool: &mut HashMap<String, SharedMediaSource>,
    path: &str,
    loop_playback: bool,
    ring_cap: usize,
) {
    if media_pool.contains_key(path) {
        return;
    }
    let kind = detect_media_kind(path);
    let mut src = SharedMediaSource {
        kind,
        video: None,
        gif: None,
        manim_live: None,
        last_video: None,
        last_gif: None,
        playback_clock_sec: 0.0,
        gif_accum_ms: 0.0,
    };

    match kind {
        MediaKind::Video => {
            let mut v = VideoDecoder::new(d3d.device.clone(), path.to_string(), loop_playback, ring_cap);
            v.start();
            src.video = Some(v);
        }
        MediaKind::Gif | MediaKind::PngSequence => {
            let mut g = GifDecoder::new(
                d3d.device.clone(),
                path.to_string(),
                kind == MediaKind::PngSequence,
                loop_playback,
                ring_cap,
            );
            g.start();
            src.gif = Some(g);
        }
        MediaKind::ManimLive => {
            let mut m = ManimStreamReceiver::new(d3d.device.clone());
            m.start();
            src.manim_live = Some(m);
        }
    }

    media_pool.insert(path.to_string(), src);
}

fn advance_media(
    media_pool: &mut HashMap<String, SharedMediaSource>,
    pipelines: &[MonitorPipeline],
    dt_sec: f64,
) {
    for (path, src) in media_pool.iter_mut() {
        let speed = pipelines
            .iter()
            .find(|p| &p.assignment.wallpaper_path == path)
            .map(|p| p.assignment.speed)
            .unwrap_or(1.0);

        if let Some(v) = &src.video {
            src.playback_clock_sec += dt_sec * speed;
            if let Some(next_pts) = v.peek_next_pts() {
                if next_pts + 0.5 < src.playback_clock_sec {
                    src.playback_clock_sec = next_pts;
                }
                if next_pts <= src.playback_clock_sec || src.last_video.is_none() {
                    if let Some(f) = v.pop_frame() {
                        src.last_video = Some(f);
                    }
                }
            }
        } else if let Some(g) = &src.gif {
            src.gif_accum_ms += dt_sec * 1000.0;
            let needed = src.last_gif.as_ref().map(|f| f.duration_ms).unwrap_or(0.0);
            if src.last_gif.is_none() || src.gif_accum_ms >= needed {
                if let Some(f) = g.pop_frame() {
                    src.last_gif = Some(f);
                    src.gif_accum_ms = 0.0;
                }
            }
        }
    }
}

fn present_monitors(
    d3d: &D3D11Context,
    media_pool: &mut HashMap<String, SharedMediaSource>,
    pipelines: &[MonitorPipeline],
) {
    for p in pipelines {
        if p.assignment.paused || p.assignment.wallpaper_path.is_empty() {
            continue;
        }
        let Some(src) = media_pool.get_mut(&p.assignment.wallpaper_path) else {
            continue;
        };
        if let Some(vf) = &src.last_video {
            d3d.render_nv12_frame(
                &p.target,
                &vf.nv12_texture,
                vf.array_slice,
                vf.width,
                vf.height,
                p.assignment.fit_mode,
            );
        } else if let Some(gf) = &src.last_gif {
            d3d.render_rgba_frame(&p.target, &gf.srv, gf.width, gf.height, p.assignment.fit_mode);
        } else if let Some(ml) = &mut src.manim_live {
            if let Some((srv, w, h)) = ml.acquire_latest_srv(&d3d.context) {
                d3d.render_rgba_frame(&p.target, &srv, w, h, p.assignment.fit_mode);
            }
        }
    }
}

fn handle_command(
    cmd: &IpcCommand,
    cfg_path: &PathBuf,
    config: &mut AppConfig,
    desktop: &DesktopHost,
    d3d: &D3D11Context,
    pipelines: &mut Vec<MonitorPipeline>,
    media_pool: &mut HashMap<String, SharedMediaSource>,
) {
    match cmd.action.as_str() {
        "reload_config" => {
            *config = load_config(cfg_path);
            *pipelines = rebuild_monitors(desktop, d3d, config, media_pool);
        }
        "set_preset" => {
            config.preset = match cmd.preset.as_str() {
                "quality" => PerformancePreset::Quality,
                "low_memory" => PerformancePreset::LowMemory,
                _ => PerformancePreset::Balanced,
            };
            let tuning = get_preset_tuning(config.preset);
            config.memory_budget_mb = tuning.soft_ram_budget_mb;
            for src in media_pool.values() {
                if let Some(v) = &src.video {
                    v.set_ring_capacity(tuning.ring_buffer_frames);
                }
                if let Some(g) = &src.gif {
                    g.set_ring_capacity(tuning.ring_buffer_frames);
                }
            }
            let _ = save_config(cfg_path, config);
        }
        "set_wallpaper" => {
            let tuning = get_preset_tuning(config.preset);
            for p in pipelines.iter_mut() {
                if cmd.monitor_id == "all" || cmd.monitor_id == p.monitor_id {
                    p.assignment.wallpaper_path = cmd.path.clone();
                    if !cmd.fit_mode.is_empty() {
                        p.assignment.fit_mode = parse_fit(&cmd.fit_mode);
                    }
                    ensure_media(
                        d3d,
                        media_pool,
                        &cmd.path,
                        p.assignment.loop_playback,
                        tuning.ring_buffer_frames,
                    );
                }
            }
            if let Some(m) = config
                .monitors
                .iter_mut()
                .find(|m| m.monitor_id == cmd.monitor_id || cmd.monitor_id == "all")
            {
                m.wallpaper_path = cmd.path.clone();
            } else {
                config.monitors.push(MonitorAssignment {
                    monitor_id: if cmd.monitor_id.is_empty() {
                        "default".to_string()
                    } else {
                        cmd.monitor_id.clone()
                    },
                    wallpaper_path: cmd.path.clone(),
                    fit_mode: FitMode::Fill,
                    paused: false,
                    muted: true,
                    loop_playback: true,
                    speed: 1.0,
                });
            }
            let _ = save_config(cfg_path, config);
        }
        "set_speed" => {
            for p in pipelines.iter_mut() {
                if cmd.monitor_id == "all" || cmd.monitor_id == p.monitor_id {
                    p.assignment.speed = cmd.speed.clamp(0.25, 4.0);
                }
            }
        }
        "set_fit" => {
            for p in pipelines.iter_mut() {
                if cmd.monitor_id == "all" || cmd.monitor_id == p.monitor_id {
                    p.assignment.fit_mode = parse_fit(&cmd.fit_mode);
                }
            }
        }
        _ => {}
    }
}

fn parse_fit(s: &str) -> FitMode {
    match s {
        "fit" => FitMode::Fit,
        "stretch" => FitMode::Stretch,
        "center" => FitMode::Center,
        _ => FitMode::Fill,
    }
}
