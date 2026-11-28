use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A playable stream candidate returned by any provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamCandidate {
    pub url: String,
    pub title: String,
    pub quality: Option<String>,
    pub provider: String,
    pub headers: HashMap<String, String>,
    pub seeders: Option<u64>,
    pub size_bytes: Option<u64>,
    /// Detected audio language (e.g., "English", "Hindi", "Auto").
    #[serde(default)]
    pub language: Option<String>,
    /// Subtitle tracks embedded in the stream info (rare; most come via resolver).
    #[serde(default)]
    pub subtitles: Vec<SubtitleTrack>,
}

impl StreamCandidate {
    /// Infer language from title/provider keywords.
    pub fn inferred_language(&self) -> String {
        if let Some(lang) = &self.language {
            return lang.clone();
        }
        let hay = format!("{} {}", self.title, self.provider).to_lowercase();
        for (keyword, lang) in [
            ("hindi", "Hindi"),
            ("english", "English"),
            ("tamil", "Tamil"),
            ("telugu", "Telugu"),
            ("malayalam", "Malayalam"),
            ("kannada", "Kannada"),
            ("bengali", "Bengali"),
            ("marathi", "Marathi"),
            ("punjabi", "Punjabi"),
            ("gujarati", "Gujarati"),
            ("auto", "Auto"),
            ("multi", "Multi"),
        ] {
            if hay.contains(keyword) {
                return lang.to_string();
            }
        }
        // Standalone "en" token (e.g. "Vidzee EN", "[...] en").
        if hay
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "en")
        {
            return "English".to_string();
        }
        "Unknown".to_string()
    }
}

/// A subtitle track available for download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub id: String,
    pub lang: String,
    pub release: String,
    pub file_name: String,
    pub download_url: String,
    #[serde(default)]
    pub source: String,
}

/// Cinemeta / Stremio meta object (movie or series).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub moviedb_id: Option<u64>,
    #[serde(default)]
    pub release_info: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    /// Season/episode listing for series, flattened: "1:1" -> title.
    #[serde(default)]
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Episode {
    pub season: u32,
    pub episode: u32,
    pub title: String,
    #[serde(default)]
    pub released: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

/// Watch-history / resume record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub updated_at: i64,
    #[serde(default)]
    pub season: Option<u32>,
    #[serde(default)]
    pub episode: Option<u32>,
}

/// Declarative scraper rule loaded from providers.json.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScraperRule {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// URL template; supports {query}, {imdb}, {type}, {id}, {season}, {episode}.
    pub url_template: String,
    /// HTTP method: GET or POST.
    #[serde(default = "default_get")]
    pub method: String,
    /// Extra static headers.
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Regexes applied to response body to extract stream URLs.
    /// Capture group 1 is used when present, otherwise full match.
    #[serde(default)]
    pub stream_patterns: Vec<String>,
    /// JSON path-ish extraction for APIs: "data.streams[*].url" (dot notation,
    /// supports [*] wildcards on arrays and {var} substitution is NOT applied here).
    #[serde(default)]
    pub json_paths: Vec<String>,
    /// Optional per-pattern default headers applied to all streams found.
    #[serde(default)]
    pub stream_headers: HashMap<String, String>,
    /// Request body template for POST (supports same placeholders as url_template).
    #[serde(default)]
    pub body_template: Option<String>,
    /// Timeout in seconds for this scraper.
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Minimum confidence: only emit streams matching quality_keywords if present.
    #[serde(default)]
    pub quality_keywords: Vec<String>,
    /// Restrict this rule to media kinds ("movie" / "series"). Empty = all.
    #[serde(default)]
    pub media_types: Vec<String>,
    /// Optional regex (placeholders rendered) that each extracted URL must
    /// match to be emitted — e.g. episode filters for series scrapers.
    #[serde(default)]
    pub url_must_match: Option<String>,
}

impl StreamCandidate {
    /// Direct-playable HTTP(S) stream (m3u8/mp4/...) vs a torrent magnet.
    pub fn is_direct_http(&self) -> bool {
        let u = self.url.trim_start();
        (u.starts_with("http://") || u.starts_with("https://")) && !u.starts_with("magnet:")
    }

    /// Best-effort quality guess from the URL/title ("2160p", "1080p", "4K"...).
    pub fn guessed_quality(&self) -> Option<String> {
        let hay = format!("{} {}", self.url, self.title).to_lowercase();
        for q in ["2160p", "1080p", "720p", "480p", "360p"] {
            if hay.contains(q) {
                return Some(q.to_string());
            }
        }
        if hay.contains("4k") {
            return Some("4K".into());
        }
        if hay.contains("8k") {
            return Some("8K".into());
        }
        None
    }
}

fn default_true() -> bool { true }
fn default_get() -> String { "GET".into() }
fn default_timeout() -> u64 { 15 }

/// Declarative subtitle provider config.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleProviderConfig {
    pub name: String,
    pub base_url: String,
    /// "wyzie" = template paths; "stremio" = Stremio /subtitles/{type}/{id}.json protocol.
    #[serde(default = "default_sub_kind")]
    pub kind: String,
    pub search_path: String,
    pub download_path: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_sub_kind() -> String { "wyzie".into() }

/// Root remote-syncable provider configuration (providers.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvidersConfig {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default = "default_cinemeta")]
    pub cinemeta_base: String,
    #[serde(default)]
    pub subtitle_providers: Vec<SubtitleProviderConfig>,
    #[serde(default)]
    pub stremio_addons: Vec<String>,
    #[serde(default)]
    pub scrapers: Vec<ScraperRule>,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default = "default_players")]
    pub player_preference: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default = "default_remote_url")]
    pub remote_url: String,
    #[serde(default = "default_ttl")]
    pub ttl_secs: u64,
    #[serde(default = "default_min_interval")]
    pub min_interval_secs: u64,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            remote_url: default_remote_url(),
            ttl_secs: default_ttl(),
            min_interval_secs: default_min_interval(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_repo")]
    pub repo: String,
    #[serde(default = "default_true")]
    pub check_on_start: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self { repo: default_repo(), check_on_start: true }
    }
}

fn default_remote_url() -> String {
    "https://raw.githubusercontent.com/kartikkparik/drashyam/main/providers.json".into()
}
fn default_ttl() -> u64 { 21600 }
fn default_min_interval() -> u64 { 300 }
fn default_cinemeta() -> String { "https://v3-cinemeta.strem.io".into() }
fn default_repo() -> String { "kartikkparik/drashyam".into() }
fn default_players() -> Vec<String> { vec!["mpv".into(), "vlc".into(), "iina".into()] }

impl Default for ProvidersConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            sync: SyncConfig::default(),
            cinemeta_base: default_cinemeta(),
            subtitle_providers: Vec::new(),
            stremio_addons: Vec::new(),
            scrapers: Vec::new(),
            update: UpdateConfig::default(),
            player_preference: default_players(),
        }
    }
}
