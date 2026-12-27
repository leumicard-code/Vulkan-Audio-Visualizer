// ============================================================================
// config.rs — Persistent Configuration (Active Preset, Source, Theme, Perf)
// ============================================================================

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::theme::ThemeMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FpsLimit {
    #[default]
    VSync,
    Fps30,
    Fps60,
    Fps120,
    Uncapped,
}

pub fn snap_render_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    if scale <= 0.625 {
        0.5
    } else if scale <= 0.875 {
        0.75
    } else {
        1.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    pub theme: ThemeMode,
    pub active_shader_id: String,
    pub monitor_source: Option<String>,
    pub auto_cycle_sec: u32,
    pub milkdrop_dirs: Vec<String>,
    pub show_overlay: bool,
    pub fps_mode: FpsLimit,
    /// Internal shader render resolution scale: 1.0, 0.75, or 0.5 (HUD stays 100% native)
    pub render_scale: f32,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::StudioObsidian,
            active_shader_id: "01_lorenz_attractor".to_string(),
            monitor_source: None,
            auto_cycle_sec: 0,
            milkdrop_dirs: Vec::new(),
            show_overlay: true,
            fps_mode: FpsLimit::VSync,
            render_scale: 1.0,
        }
    }
}

pub fn app_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("vulkan_audio_studio")
}

fn config_file_path() -> PathBuf {
    app_config_dir().join("config.json")
}

impl UserConfig {
    pub fn load() -> Self {
        let path = config_file_path();
        let mut cfg: Self = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        cfg.render_scale = snap_render_scale(cfg.render_scale);
        cfg
    }

    pub fn save(&self) {
        let dir = app_config_dir();
        let _ = fs::create_dir_all(&dir);
        let path = config_file_path();
        let tmp = dir.join("config.json.tmp");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_deserializes_with_vsync_and_full_scale() {
        let legacy = r#"{"theme":"StudioObsidian","active_shader_id":"01_lorenz_attractor"}"#;
        let cfg: UserConfig = serde_json::from_str(legacy).expect("legacy JSON should parse");
        assert_eq!(cfg.fps_mode, FpsLimit::VSync);
        assert!((cfg.render_scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn snap_render_scale_clamps_to_valid_presets() {
        assert_eq!(snap_render_scale(0.1), 0.5);
        assert_eq!(snap_render_scale(0.5), 0.5);
        assert_eq!(snap_render_scale(0.75), 0.75);
        assert_eq!(snap_render_scale(1.0), 1.0);
        assert_eq!(snap_render_scale(2.5), 1.0);
        assert_eq!(snap_render_scale(f32::NAN), 1.0);
    }
}
