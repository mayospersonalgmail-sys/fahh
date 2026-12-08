use crate::ipc::{FitMode, MediaKind, PerformancePreset};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperEntry {
    pub id: String,
    pub title: String,
    pub path: String,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default)]
    pub source_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorAssignment {
    pub monitor_id: String,
    pub wallpaper_path: String,
    #[serde(default)]
    pub fit_mode: FitMode,
    #[serde(default)]
    pub paused: bool,
    #[serde(default = "default_true")]
    pub muted: bool,
    #[serde(default = "default_true")]
    pub loop_playback: bool,
    #[serde(default = "default_speed")]
    pub speed: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub preset: PerformancePreset,
    #[serde(default = "default_true")]
    pub pause_on_fullscreen: bool,
    #[serde(default = "default_true")]
    pub battery_saver: bool,
    #[serde(default = "default_battery_fps")]
    pub battery_fps_cap: f64,
    #[serde(default = "default_budget_mb")]
    pub memory_budget_mb: f64,
    #[serde(default)]
    pub monitors: Vec<MonitorAssignment>,
    #[serde(default)]
    pub library: Vec<WallpaperEntry>,
}

fn default_true() -> bool {
    true
}
fn default_speed() -> f64 {
    1.0
}
fn default_battery_fps() -> f64 {
    20.0
}
fn default_budget_mb() -> f64 {
    512.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            preset: PerformancePreset::Balanced,
            pause_on_fullscreen: true,
            battery_saver: true,
            battery_fps_cap: 20.0,
            memory_budget_mb: 512.0,
            monitors: Vec::new(),
            library: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PresetTuning {
    pub ring_buffer_frames: usize,
    pub max_fps: f64,
    pub soft_ram_budget_mb: f64,
}

pub fn get_preset_tuning(preset: PerformancePreset) -> PresetTuning {
    match preset {
        PerformancePreset::Quality => PresetTuning {
            ring_buffer_frames: 6,
            max_fps: 120.0,
            soft_ram_budget_mb: 1024.0,
        },
        PerformancePreset::Balanced => PresetTuning {
            ring_buffer_frames: 3,
            max_fps: 60.0,
            soft_ram_budget_mb: 512.0,
        },
        PerformancePreset::LowMemory => PresetTuning {
            ring_buffer_frames: 2,
            max_fps: 30.0,
            soft_ram_budget_mb: 256.0,
        },
    }
}

pub fn detect_media_kind(path: &str) -> MediaKind {
    if path.starts_with("manim://") || path.starts_with("pipe://") {
        return MediaKind::ManimLive;
    }
    let p = Path::new(path);
    if p.is_dir() {
        return MediaKind::PngSequence;
    }
    match p.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("gif") => MediaKind::Gif,
        Some("png") => MediaKind::PngSequence,
        _ => MediaKind::Video,
    }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("LuminaWallpaper").join("config.json")
    } else {
        PathBuf::from("config.json")
    }
}

pub fn load_config(path: &Path) -> AppConfig {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(path: &Path, cfg: &AppConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(path, json)
}
