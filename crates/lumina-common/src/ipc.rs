use serde::{Deserialize, Serialize};

pub const IPC_PIPE_NAME: &str = r"\\.\pipe\LuminaWallpaperIPC";
pub const MANIM_STREAM_PIPE: &str = r"\\.\pipe\LuminaManimStream";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformancePreset {
    Quality,
    Balanced,
    LowMemory,
}

impl Default for PerformancePreset {
    fn default() -> Self {
        Self::Balanced
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    Fill,
    Fit,
    Stretch,
    Center,
}

impl Default for FitMode {
    fn default() -> Self {
        Self::Fill
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Video,
    Gif,
    PngSequence,
    ManimLive,
}

impl Default for MediaKind {
    fn default() -> Self {
        Self::Video
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeTelemetry {
    pub ram_mb: f64,
    pub vram_mb: f64,
    pub cpu_percent: f64,
    pub current_fps: f64,
    pub memory_budget_mb: f64,
    pub paused: bool,
    pub fullscreen_paused: bool,
    pub battery_saver_active: bool,
    pub active_monitors: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IpcCommand {
    pub action: String,
    #[serde(default = "default_monitor")]
    pub monitor_id: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub fit_mode: String,
    #[serde(default)]
    pub preset: String,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default = "default_true")]
    pub muted: bool,
    #[serde(default = "default_true")]
    pub loop_playback: bool,
}

fn default_monitor() -> String {
    "all".to_string()
}
fn default_speed() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}
