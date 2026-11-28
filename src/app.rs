use crate::player::DetectedPlayer;
use crate::providers::{self, ProviderContext, StreamEvent};
use crate::storage::{self, AppConfig};
use crate::subtitles::SubtitleResolver;
use crate::types::{HistoryEntry, Meta, ProvidersConfig, StreamCandidate, SubtitleTrack};
use crate::updater::{self, UpdateInfo};
use anyhow::Result;
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Search,
    Favorites,
    Details,
    LanguagePicker,
    QualityPicker,
    StreamPicker,
    SubtitlePicker,
    Downloads,
    Settings,
    PlayerSelect,
}

/// Messages produced by background tokio tasks, consumed by the UI loop.
#[derive(Debug)]
pub enum AsyncMsg {
    SearchDone(Result<Vec<Meta>, String>),
    MetaDone(Result<Meta, String>),
    StreamEvent(StreamEvent),
    SubtitlesDone(Vec<SubtitleTrack>),
    ProvidersSynced(String),
    UpdateChecked(Option<UpdateInfo>),
    PlayersDetected(Vec<DetectedPlayer>),
    SubtitleDownloaded(Result<std::path::PathBuf, String>),
    PosterLoaded(Option<(String, image::DynamicImage)>),
    DownloadProgress { id: usize, done: u64, total: u64 },
    DownloadDone { id: usize, ok: bool },
    Notice(String),
}

pub struct App {
    pub screen: Screen,
    pub quit: bool,
    pub providers_cfg: Arc<ProvidersConfig>,
    pub app_cfg: AppConfig,
    pub ctx: Arc<ProviderContext>,
    pub subtitles: Arc<SubtitleResolver>,

    // Search
    pub search_input: String,
    pub last_query: String,
    pub results: Vec<Meta>,
    pub selected: usize,
    pub searching: bool,

    // Home menu
    pub home_selected: usize,

    // Details
    pub current_meta: Option<Meta>,
    pub current_season: Option<u32>,
    pub current_episode: Option<u32>,
    pub episode_selected: usize,
    pub detail_msg: String,

    // Streams
    pub streams: Vec<StreamCandidate>,
    pub stream_status: String,
    pub stream_selected: usize,
    pub racing: bool,
    // Language/Quality selection (MovieBox-style hierarchy)
    pub available_languages: Vec<String>,
    pub selected_language: Option<String>,
    pub language_selected: usize,
    pub available_qualities: Vec<String>,
    pub selected_quality: Option<String>,
    pub quality_selected: usize,

    // Subtitles
    pub subtitle_tracks: Vec<SubtitleTrack>,
    pub subtitle_selected: usize,
    pub subs_loading: bool,

    // Players
    pub players: Vec<DetectedPlayer>,
    pub player_selected: usize,

    // Favorites screen
    pub favorites_selected: usize,

    // Subtitle downloaded and awaiting playback.
    pub pending_subtitle: Option<std::path::PathBuf>,

    // History / favorites
    pub history: Vec<HistoryEntry>,
    pub favorites: Vec<HistoryEntry>,

    // Misc
    pub update_info: Option<UpdateInfo>,
    pub status_msg: String,
    pub downloads: Vec<crate::downloader::DownloadJob>,
    pub download_progress: Vec<(u64, u64)>,
    pub poster: Option<image::DynamicImage>,
    pub poster_proto: Option<ratatui_image::protocol::StatefulProtocol>,
    pub image_picker: Option<ratatui_image::picker::Picker>,
    pub poster_meta_id: Option<String>,

    pub tx: mpsc::UnboundedSender<AsyncMsg>,
    pub rx: mpsc::UnboundedReceiver<AsyncMsg>,

    /// Clickable regions recorded during the last render, for mouse support.
    pub click_regions: Vec<(ratatui::layout::Rect, ClickTarget)>,
}

/// Streams visible in the StreamPicker after language/quality filtering.
pub fn filtered_streams(app: &App) -> Vec<StreamCandidate> {
    let lang = app.selected_language.as_deref().unwrap_or("Unknown");
    let quality = app.selected_quality.as_deref();
    app.streams
        .iter()
        .filter(|s| {
            s.inferred_language() == lang
                && quality
                    .map(|q| {
                        s.quality
                            .clone()
                            .or_else(|| s.guessed_quality())
                            .unwrap_or_else(|| "?".into())
                            == q
                    })
                    .unwrap_or(true)
        })
        .cloned()
        .collect()
}

/// A UI element the mouse can click, mapped back to app state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickTarget {
    Home(usize),
    SearchResult(usize),
    Favorite(usize),
    Stream(usize),
    Language(usize),
    Quality(usize),
    Subtitle(usize),
    Player(usize),
    Episode(usize),
    DetailsPlay,
    DetailsFavorite,
}

impl App {
    pub async fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("drashyam/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(20))
            .build()?;

        let app_cfg = storage::load_config();
        // Start from embedded defaults merged with any cached remote config.
        let providers_cfg = Arc::new(storage::effective_providers(&app_cfg));
        let ctx = Arc::new(ProviderContext::new(client.clone(), &providers_cfg));

        let (tx, rx) = mpsc::unbounded_channel();

        let app = App {
            screen: Screen::Home,
            quit: false,
            home_selected: 0,
            providers_cfg: providers_cfg.clone(),
            app_cfg,
            ctx,
            subtitles: Arc::new(SubtitleResolver::new(client.clone())),
            search_input: String::new(),
            last_query: String::new(),
            results: Vec::new(),
            selected: 0,
            searching: false,
            current_meta: None,
            current_season: None,
            current_episode: None,
            episode_selected: 0,
            detail_msg: String::new(),
            streams: Vec::new(),
            stream_status: String::new(),
            stream_selected: 0,
            racing: false,
            available_languages: Vec::new(),
            selected_language: None,
            language_selected: 0,
            available_qualities: Vec::new(),
            selected_quality: None,
            quality_selected: 0,
            subtitle_tracks: Vec::new(),
            subtitle_selected: 0,
            subs_loading: false,
            players: Vec::new(),
            player_selected: 0,
            favorites_selected: 0,
            pending_subtitle: None,
            history: storage::load_history(),
            favorites: storage::load_favorites(),
            update_info: None,
            status_msg: String::new(),
            downloads: Vec::new(),
            download_progress: Vec::new(),
            poster: None,
            poster_proto: None,
            image_picker: None,
            poster_meta_id: None,
            click_regions: Vec::new(),
            tx,
            rx,
        };

        // Kick off background tasks: provider sync, player detection, update check.
        app.spawn_initial_tasks(&client);
        Ok(app)
    }

    fn spawn_initial_tasks(&self, client: &reqwest::Client) {
        // Remote providers.json sync (non-blocking).
        {
            let tx = self.tx.clone();
            let client = client.clone();
            let cfg = self.providers_cfg.clone();
            tokio::spawn(async move {
                let base = ProvidersConfig::default();
                let fresh = providers::remote_sync::ensure_fresh(&client, &base).await;
                let _ = tx.send(AsyncMsg::ProvidersSynced(format!(
                    "providers synced: {} addons, {} scrapers",
                    fresh.stremio_addons.len(),
                    fresh.scrapers.len()
                )));
                let _ = fresh; // effective config reloaded lazily via storage cache
                let _ = cfg;
            });
        }

        // Player detection.
        {
            let tx = self.tx.clone();
            let app_cfg = self.app_cfg.clone();
            tokio::spawn(async move {
                let players = crate::player::detect_players(&app_cfg).await;
                let _ = tx.send(AsyncMsg::PlayersDetected(players));
            });
        }

        // Update check.
        if self.app_cfg.check_updates {
            let tx = self.tx.clone();
            let client = client.clone();
            let repo = self.providers_cfg.update.repo.clone();
            tokio::spawn(async move {
                if let Some(info) = updater::check_update(&client, &repo, env!("CARGO_PKG_VERSION")).await {
                    let _ = tx.send(AsyncMsg::UpdateChecked(Some(info)));
                }
            });
        }
    }

    /// Drain all pending async messages; returns true if any arrived.
    pub fn poll_messages(&mut self) -> bool {
        let mut got = false;
        while let Ok(msg) = self.rx.try_recv() {
            got = true;
            self.handle_msg(msg);
        }
        got
    }

    fn handle_msg(&mut self, msg: AsyncMsg) {
        match msg {
            AsyncMsg::SearchDone(res) => {
                self.searching = false;
                match res {
                    Ok(metas) => {
                        self.results = metas;
                        self.selected = 0;
                        if self.results.is_empty() {
                            self.status_msg = "no results".into();
                        }
                    }
                    Err(e) => self.status_msg = format!("search failed: {e}"),
                }
            }
            AsyncMsg::MetaDone(res) => match res {
                Ok(meta) => {
                    self.episode_selected = 0;
                    self.poster_meta_id = meta.id.clone().into();
                    self.current_meta = Some(meta);
                    self.detail_msg.clear();
                    // Fetch poster in background.
                    self.fetch_poster();
                }
                Err(e) => self.detail_msg = format!("details failed: {e}"),
            },
            AsyncMsg::StreamEvent(ev) => self.handle_stream_event(ev),
            AsyncMsg::SubtitlesDone(tracks) => {
                self.subtitle_tracks = tracks;
                self.subs_loading = false;
            }
            AsyncMsg::ProvidersSynced(s) => self.status_msg = s,
            AsyncMsg::UpdateChecked(info) => self.update_info = info,
            AsyncMsg::PlayersDetected(players) => {
                self.players = players;
                if self.players.is_empty() {
                    self.status_msg = "no media players detected (install mpv/vlc/iina)".into();
                }
            }
            AsyncMsg::SubtitleDownloaded(res) => match res {
                Ok(path) => {
                    self.pending_subtitle = Some(path.clone());
                    self.status_msg = format!("subtitle saved: {}", path.display());
                    self.screen = Screen::PlayerSelect;
                }
                Err(e) => self.status_msg = format!("subtitle download failed: {e}"),
            },
            AsyncMsg::DownloadProgress { id, done, total } => {
                if self.download_progress.len() <= id {
                    self.download_progress.resize(id + 1, (0, 0));
                }
                self.download_progress[id] = (done, total);
            }
            AsyncMsg::DownloadDone { id: _, ok } => {
                self.status_msg = if ok { "download complete".into() } else { "download failed".into() };
            }
            AsyncMsg::PosterLoaded(p) => {
                if let Some((id, img)) = p {
                    if self.poster_meta_id.as_deref() == Some(id.as_str()) {
                        self.poster_proto = self
                            .image_picker
                            .as_ref()
                            .map(|picker| crate::ui::art::new_protocol(picker, &img));
                        self.poster = Some(img);
                    }
                }
            }
            AsyncMsg::Notice(s) => self.status_msg = s,
        }
    }

    fn handle_stream_event(&mut self, ev: StreamEvent) {
        match ev {
            StreamEvent::Found(c) => {
                // Dedupe by URL. Cap magnets harder than direct streams so
                // Torrentio's hundreds of magnets can't crowd out playable
                // HTTP sources that arrive later.
                if self.streams.iter().any(|s| s.url == c.url) {
                    return;
                }
                let is_magnet = !c.is_direct_http();
                let same_kind = self
                    .streams
                    .iter()
                    .filter(|s| !s.is_direct_http() == is_magnet)
                    .count();
                let cap = if is_magnet { 100 } else { 200 };
                if same_kind >= cap {
                    return;
                }
                self.streams.push(c);
                self.racing = true;
            }
            StreamEvent::ProviderDone { provider, remaining } => {
                self.stream_status = format!("{} done, {} providers still racing…", provider, remaining);
            }
            StreamEvent::Finished { total } => {
                self.racing = false;
                self.stream_status = format!("{} streams found", total);
                if self.streams.is_empty() {
                    self.stream_status = "no streams found".into();
                } else {
                    // Extract unique languages and move to LanguagePicker
                    let mut languages: Vec<String> = self.streams.iter()
                        .map(|s| s.inferred_language())
                        .collect();
                    languages.sort();
                    languages.dedup();
                    // Put "Unknown" last
                    languages.sort_by_key(|l| if l == "Unknown" { 1 } else { 0 });
                    self.available_languages = languages;
                    self.language_selected = 0;
                    self.screen = Screen::LanguagePicker;
                }
            }
        }
    }

    fn fetch_poster(&self) {
        if let Some(meta) = &self.current_meta {
            if let Some(url) = meta.poster.clone() {
                let tx = self.tx.clone();
                let client = self.ctx.client.clone();
                let id = meta.id.clone();
                tokio::spawn(async move {
                    let img = providers::cinemeta::fetch_image(&client, &url)
                        .await
                        .ok()
                        .and_then(|b| image::load_from_memory(&b).ok());
                    let _ = tx.send(AsyncMsg::PosterLoaded(img.map(|i| (id, i))));
                });
            }
        }
    }

    pub fn save_history_entry(&mut self, meta: &Meta, position: f64, duration: Option<f64>, season: Option<u32>, episode: Option<u32>) {
        let entry = HistoryEntry {
            id: meta.id.clone(),
            kind: meta.kind.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            position_secs: position,
            duration_secs: duration,
            updated_at: chrono_lite_now(),
            season,
            episode,
        };
        self.history.retain(|h| !(h.id == entry.id && h.season == entry.season && h.episode == entry.episode));
        self.history.insert(0, entry);
        self.history.truncate(200);
        let _ = storage::save_history(&self.history);
    }

    pub fn toggle_favorite(&mut self, meta: &Meta) {
        let entry = HistoryEntry {
            id: meta.id.clone(),
            kind: meta.kind.clone(),
            name: meta.name.clone(),
            poster: meta.poster.clone(),
            position_secs: 0.0,
            duration_secs: None,
            updated_at: chrono_lite_now(),
            season: self.current_season,
            episode: self.current_episode,
        };
        if let Some(pos) = self.favorites.iter().position(|f| f.id == entry.id) {
            self.favorites.remove(pos);
            self.status_msg = "removed from favorites".into();
        } else {
            self.favorites.insert(0, entry);
            self.status_msg = "added to favorites".into();
        }
        let _ = storage::save_favorites(&self.favorites);
    }
}

fn chrono_lite_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
