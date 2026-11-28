use crate::types::{HistoryEntry, ProvidersConfig};
use anyhow::{Context, Result};
use dirs::config_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Local application config (user-editable, stored at ~/.config/drashyam/config.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Extra Stremio addon base URLs (manifest.json endpoints).
    #[serde(default)]
    pub stremio_addons: Vec<String>,
    /// Preferred player order: mpv, vlc, iina.
    #[serde(default = "default_players")]
    pub player_preference: Vec<String>,
    /// Download directory.
    #[serde(default)]
    pub download_dir: Option<String>,
    /// Whether to check for updates on startup.
    #[serde(default = "default_true")]
    pub check_updates: bool,
    /// Subtitle language preference (ISO 639 codes).
    #[serde(default = "default_sub_langs")]
    pub subtitle_languages: Vec<String>,
    /// Providers sync override TTL in seconds.
    #[serde(default)]
    pub providers_ttl_secs: Option<u64>,
}

fn default_players() -> Vec<String> { vec!["mpv".into(), "vlc".into(), "iina".into()] }
fn default_true() -> bool { true }
fn default_sub_langs() -> Vec<String> { vec!["en".into()] }

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            stremio_addons: Vec::new(),
            player_preference: default_players(),
            download_dir: None,
            check_updates: true,
            subtitle_languages: default_sub_langs(),
            providers_ttl_secs: None,
        }
    }
}

/// Returns the drashyam data directory, creating it if needed.
pub fn data_dir() -> Result<PathBuf> {
    let dir = config_dir()
        .context("could not determine config directory")?
        .join("drashyam");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn config_path() -> Result<PathBuf> { Ok(data_dir()?.join("config.json")) }
fn history_path() -> Result<PathBuf> { Ok(data_dir()?.join("history.json")) }
fn fav_path() -> Result<PathBuf> { Ok(data_dir()?.join("favorites.json")) }
fn providers_cache_path() -> Result<PathBuf> { Ok(data_dir()?.join("providers.json")) }
fn providers_meta_path() -> Result<PathBuf> { Ok(data_dir()?.join("providers.meta.json")) }

fn read_json<T>(path: &Path) -> Result<T>
where
    T: for<'de> Deserialize<'de> + Default,
{
    match fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).with_context(|| format!("parse {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_string_pretty(value)?;
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_config() -> AppConfig {
    read_json(&config_path().unwrap_or_default()).unwrap_or_default()
}

pub fn save_config(cfg: &AppConfig) -> Result<()> {
    write_json(&config_path()?, cfg)
}

pub fn load_history() -> Vec<HistoryEntry> {
    read_json(&history_path().unwrap_or_default()).unwrap_or_default()
}

pub fn save_history(entries: &[HistoryEntry]) -> Result<()> {
    write_json(&history_path()?, entries)
}

pub fn load_favorites() -> Vec<HistoryEntry> {
    read_json(&fav_path().unwrap_or_default()).unwrap_or_default()
}

pub fn save_favorites(entries: &[HistoryEntry]) -> Result<()> {
    write_json(&fav_path()?, entries)
}

pub fn providers_cache_path_pub() -> Result<PathBuf> { providers_cache_path() }
pub fn providers_meta_path_pub() -> Result<PathBuf> { providers_meta_path() }

pub fn cache_providers(cfg: &ProvidersConfig) -> Result<()> {
    write_json(&providers_cache_path()?, cfg)
}

pub fn load_cached_providers() -> Option<ProvidersConfig> {
    // read_json yields T::default() for missing files — a missing cache must
    // NOT shadow the embedded defaults, so check existence first.
    let path = providers_cache_path().ok()?;
    if !path.exists() {
        return None;
    }
    read_json(&path).ok()
}

/// Timestamp of last successful remote sync (unix secs).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncMeta {
    #[serde(default)]
    pub last_sync_unix: i64,
}

pub fn load_sync_meta() -> SyncMeta {
    read_json(&providers_meta_path().unwrap_or_default()).unwrap_or_default()
}

pub fn save_sync_meta(meta: &SyncMeta) -> Result<()> {
    write_json(&providers_meta_path()?, meta)
}

/// The providers.json shipped inside the binary — used when no remote-synced
/// cache exists yet, so the app works out of the box.
pub fn embedded_providers() -> ProvidersConfig {
    serde_json::from_str(include_str!("../../providers.json")).unwrap_or_default()
}

/// Effective providers config: embedded defaults + remote cache (remote wins)
/// + user config extras (addons appended, player preference overridden).
pub fn effective_providers(app_cfg: &AppConfig) -> ProvidersConfig {
    let mut p = load_cached_providers().unwrap_or_else(embedded_providers);
    // User config always wins for addon list extras and player preference.
    for a in &app_cfg.stremio_addons {
        if !p.stremio_addons.contains(a) {
            p.stremio_addons.push(a.clone());
        }
    }
    if !app_cfg.player_preference.is_empty() {
        p.player_preference = app_cfg.player_preference.clone();
    }
    p
}
