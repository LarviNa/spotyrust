use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioQuality {
    Low96,
    Normal160,
    High320,
}

impl AudioQuality {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Low96 => "Baja (96 kbps)",
            Self::Normal160 => "Normal (160 kbps)",
            Self::High320 => "Alta (320 kbps)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub audio_quality: AudioQuality,
    pub normalisation: bool,
    pub autoplay: bool,
    pub keyboard_shortcuts: bool,
    pub minimize_to_tray: bool,
    pub media_keys: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            audio_quality: AudioQuality::High320,
            normalisation: true,
            autoplay: true,
            keyboard_shortcuts: true,
            minimize_to_tray: true,
            media_keys: true,
        }
    }
}

pub fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("spotirust").join("settings.json"))
}

pub fn load_settings() -> AppSettings {
    let Some(path) = settings_path() else {
        return AppSettings::default();
    };
    let Ok(data) = fs::read_to_string(path) else {
        return AppSettings::default();
    };
    serde_json::from_str(&data).unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) {
    let Some(path) = settings_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(path, json);
    }
}

pub fn audio_cache_files_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("spotirust")
        .join("librespot_cache")
        .join("files")
}

pub fn audio_cache_size_mb() -> f64 {
    let dir = audio_cache_files_dir();
    let total_bytes = dir_size_bytes(&dir);
    total_bytes as f64 / (1024.0 * 1024.0)
}

pub fn clear_audio_cache() -> Result<(), String> {
    let dir = audio_cache_files_dir();
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Error limpiando caché: {e}"))?;
        fs::create_dir_all(&dir).map_err(|e| format!("Error recreando caché: {e}"))?;
    }
    Ok(())
}

fn dir_size_bytes(path: &PathBuf) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            sum += dir_size_bytes(&p);
        } else if let Ok(meta) = entry.metadata() {
            sum += meta.len();
        }
    }
    sum
}
