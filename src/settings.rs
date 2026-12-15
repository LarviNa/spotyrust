use crate::models::{AlbumSimple, Playlist, Track, UserProfile};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LibraryCache {
    pub updated_at_secs: u64,
    pub user: Option<UserProfile>,
    pub playlists: Vec<Playlist>,
    pub saved_albums: Vec<AlbumSimple>,
    pub saved_tracks: Vec<Track>,
    pub saved_tracks_total: Option<u32>,
    pub top_tracks: Vec<Track>,
    pub recent_tracks: Vec<Track>,
}

pub fn library_cache_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("spotirust").join("library_cache.json"))
}

pub fn load_library_cache() -> Option<LibraryCache> {
    let path = library_cache_path()?;
    let data = fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn save_library_cache(cache: &LibraryCache) {
    let Some(path) = library_cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(cache) {
        let _ = fs::write(path, json);
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
    LiquidGlass,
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
    pub glass_opacity: f32,
    pub glass_tint: f32,
    pub audio_quality: AudioQuality,
    pub normalisation: bool,
    pub autoplay: bool,
    pub eq_enabled: bool,
    pub eq_bands_db: [f32; 5],
    pub fade_secs: f32,
    pub karaoke_enabled: bool,
    pub karaoke_strength: f32,
    pub keyboard_shortcuts: bool,
    pub minimize_to_tray: bool,
    pub media_keys: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            glass_opacity: 0.58,
            glass_tint: 0.55,
            audio_quality: AudioQuality::High320,
            normalisation: true,
            autoplay: true,
            eq_enabled: false,
            eq_bands_db: [0.0; 5],
            fade_secs: 0.0,
            karaoke_enabled: false,
            karaoke_strength: 0.85,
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
