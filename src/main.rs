// Public-API surface is intentionally broader than the current UI uses.
#![allow(dead_code)]

mod app;
mod downloader;
mod player;
mod providers;
mod storage;
mod subtitles;
mod types;
mod ui;
mod updater;

use anyhow::Result;
use app::{App, AsyncMsg, Screen};
use clap::Parser;
use crate::types::Meta;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io;
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(name = "drashyam", version, about = "TUI for streaming movies, shows & anime — zero ads, zero telemetry")]
struct Cli {
    /// Print config/data directory and exit.
    #[arg(long)]
    config_dir: bool,
    /// Comma-separated Stremio addon manifest URLs.
    #[arg(long, value_delimiter = ',')]
    addons: Vec<String>,
    /// Disable update checks.
    #[arg(long)]
    no_update_check: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.config_dir {
        println!("{}", storage::data_dir()?.display());
        return Ok(());
    }

    // Panic hook: restore terminal before printing the panic.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new().await?;
    // One-time terminal graphics capability probe for poster rendering.
    app.image_picker = Some(ui::art::make_picker());
    if cli.no_update_check {
        app.app_cfg.check_updates = false;
    }
    for a in cli.addons {
        app.app_cfg.stremio_addons.push(a);
    }
    let _ = storage::save_config(&app.app_cfg);

    let res = run(&mut terminal, &mut app).await;

    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen)?;
    res
}

async fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| ui::render(f, app))?;
        app.poll_messages();
        if app.quit {
            break;
        }
        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == crossterm::event::KeyEventKind::Press {
                    handle_key(app, key).await;
                }
            }
        }
        if app.quit {
            break;
        }
    }
    Ok(())
}

async fn handle_key(app: &mut App, key: KeyEvent) {
    match app.screen {
        Screen::Home => home_keys(app, key).await,
        Screen::Search => search_keys(app, key).await,
        Screen::Favorites => favorites_keys(app, key).await,
        Screen::Details => details_keys(app, key).await,
        Screen::StreamPicker => stream_keys(app, key).await,
        Screen::SubtitlePicker => sub_keys(app, key).await,
        Screen::Downloads | Screen::Settings => {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                app.screen = Screen::Home;
            }
        }
        Screen::PlayerSelect => player_keys(app, key).await,
    }
}

const HOME_ITEMS: usize = 4;

async fn home_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
        KeyCode::Char('u') => {
            app.status_msg = "checking for updates…".into();
            let tx = app.tx.clone();
            let client = app.ctx.client.clone();
            let repo = app.providers_cfg.update.repo.clone();
            tokio::spawn(async move {
                let info = updater::check_update(&client, &repo, env!("CARGO_PKG_VERSION")).await;
                let _ = tx.send(AsyncMsg::UpdateChecked(info));
            });
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.home_selected = app.home_selected.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if app.home_selected + 1 < HOME_ITEMS {
                app.home_selected += 1;
            }
        }
        KeyCode::Enter => match app.home_selected {
            0 => app.screen = Screen::Search,
            1 => {
                app.favorites_selected = 0;
                app.screen = Screen::Favorites;
            }
            2 => app.screen = Screen::Downloads,
            _ => app.screen = Screen::Settings,
        },
        _ => {}
    }
}

async fn favorites_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => app.screen = Screen::Home,
        KeyCode::Char('d') => {
            if let Some(fav) = app.favorites.get(app.favorites_selected).cloned() {
                app.favorites.retain(|f| !(f.id == fav.id && f.season == fav.season && f.episode == fav.episode));
                let _ = storage::save_favorites(&app.favorites);
                app.status_msg = "removed from favorites".into();
            }
        }
        KeyCode::Up => app.favorites_selected = app.favorites_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.favorites_selected + 1 < app.favorites.len() {
                app.favorites_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(fav) = app.favorites.get(app.favorites_selected).cloned() {
                // Re-fetch full meta via cinemeta, then open details.
                let tx = app.tx.clone();
                let ctx = app.ctx.clone();
                let kind = fav.kind.clone();
                let id = fav.id.clone();
                tokio::spawn(async move {
                    let res = ctx.cinemeta.meta(&kind, &id).await;
                    let _ = tx.send(AsyncMsg::MetaDone(res.map_err(|e| e.to_string())));
                });
                // MetaDone handler sets current_meta but not screen; force it.
                app.screen = Screen::Details;
                app.current_meta = None;
                app.detail_msg = "loading…".into();
            }
        }
        _ => {}
    }
}

async fn search_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::Home;
            app.search_input.clear();
        }
        KeyCode::Enter => {
            let q = app.search_input.trim().to_string();
            if !q.is_empty() && q != app.last_query {
                start_search(app);
            } else if let Some(meta) = app.results.get(app.selected).cloned() {
                open_details(app, meta).await;
            } else if !app.searching {
                start_search(app);
            }
        }
        KeyCode::Backspace => {
            app.search_input.pop();
        }
        KeyCode::Up => app.selected = app.selected.saturating_sub(1),
        KeyCode::Down => {
            if app.selected + 1 < app.results.len() {
                app.selected += 1;
            }
        }
        KeyCode::Char(c) => {
            if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                app.search_input.push(c);
                // Debounced search on every keystroke is too aggressive; search on Enter
                // or after idle handled below via a flag — keep Enter-only for now.
            }
        }
        _ => {}
    }
}

fn start_search(app: &mut App) {
    app.searching = true;
    let query = app.search_input.trim().to_string();
    app.last_query = query.clone();
    if query.is_empty() {
        app.searching = false;
        return;
    }
    let tx = app.tx.clone();
    let ctx = app.ctx.clone();
    tokio::spawn(async move {
        let res = providers::search(&ctx, &query).await;
        let _ = tx.send(AsyncMsg::SearchDone(res.map_err(|e| e.to_string())));
    });
}

async fn open_details(app: &mut App, meta: Meta) {
    app.screen = Screen::Details;
    app.current_meta = Some(meta.clone());
    app.current_season = None;
    app.current_episode = None;
    app.episode_selected = 0;
    app.pending_subtitle = None;
    app.poster = None;
    app.poster_proto = None;
    app.poster_meta_id = meta.id.clone().into();
    app.detail_msg = "loading details…".into();

    // For series, fetch full meta (episodes). For movies, fetch by id too.
    let tx = app.tx.clone();
    let ctx = app.ctx.clone();
    let kind = meta.kind.clone();
    let id = meta.id.clone();
    tokio::spawn(async move {
        let res = ctx.cinemeta.meta(&kind, &id).await;
        let _ = tx.send(AsyncMsg::MetaDone(res.map_err(|e| e.to_string())));
    });

    // Fetch poster.
    if let Some(url) = meta.poster.clone() {
        let tx = app.tx.clone();
        let client = app.ctx.client.clone();
        let mid = meta.id.clone();
        tokio::spawn(async move {
            let img = providers::cinemeta::fetch_image(&client, &url)
                .await
                .ok()
                .and_then(|b| image::load_from_memory(&b).ok());
            let _ = tx.send(AsyncMsg::PosterLoaded(img.map(|i| (mid, i))));
        });
    }
}

async fn details_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::Search;
        }
        KeyCode::Char('q') => app.quit = true,
        KeyCode::Up => {
            if app.current_meta.as_ref().map(|m| m.kind == "series").unwrap_or(false) {
                let max = app.current_meta.as_ref().map(|m| m.episodes.len()).unwrap_or(0);
                app.episode_selected = app.episode_selected.saturating_sub(1).min(max.saturating_sub(1));
            }
        }
        KeyCode::Down => {
            if let Some(m) = &app.current_meta {
                if m.kind == "series" {
                    let max = m.episodes.len();
                    if app.episode_selected + 1 < max {
                        app.episode_selected += 1;
                    }
                }
            }
        }
        KeyCode::Char('f') => {
            if let Some(m) = app.current_meta.clone() {
                app.toggle_favorite(&m);
            }
        }
        KeyCode::Char('r') => {
            if let Some(m) = app.current_meta.clone() {
                app.detail_msg = "refreshing…".into();
                let tx = app.tx.clone();
                let ctx = app.ctx.clone();
                let kind = m.kind.clone();
                let id = m.id.clone();
                tokio::spawn(async move {
                    let res = ctx.cinemeta.meta(&kind, &id).await;
                    let _ = tx.send(AsyncMsg::MetaDone(res.map_err(|e| e.to_string())));
                });
            }
        }
        KeyCode::Enter => {
            let meta = match app.current_meta.clone() {
                Some(m) => m,
                None => return,
            };
            if meta.kind == "series" {
                if let Some(ep) = meta.episodes.get(app.episode_selected).or(meta.episodes.first()) {
                    app.current_season = Some(ep.season);
                    app.current_episode = Some(ep.episode);
                }
            }
            start_stream_race(app);
        }
        _ => {}
    }
}

fn start_stream_race(app: &mut App) {
    let meta = match app.current_meta.clone() {
        Some(m) => m,
        None => return,
    };
    app.screen = Screen::StreamPicker;
    app.streams.clear();
    app.stream_selected = 0;
    app.racing = true;
    app.stream_status = "querying providers…".into();

    let ctx = app.ctx.clone();
    let cfg = app.providers_cfg.clone();
    let meta_arc = Arc::new(meta);
    let season = app.current_season;
    let episode = app.current_episode;
    let (stx, mut srx) = tokio::sync::mpsc::unbounded_channel::<providers::StreamEvent>();
    let fwd_tx = app.tx.clone();
    tokio::spawn(async move {
        providers::race_streams(ctx, cfg, meta_arc, season, episode, stx).await;
    });
    tokio::spawn(async move {
        while let Some(ev) = srx.recv().await {
            if fwd_tx.send(AsyncMsg::StreamEvent(ev)).is_err() {
                break;
            }
        }
    });
}

async fn stream_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.racing = false;
            app.screen = Screen::Details;
        }
        KeyCode::Up => app.stream_selected = app.stream_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.stream_selected + 1 < app.streams.len() {
                app.stream_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(stream) = app.streams.get(app.stream_selected).cloned() {
                // Go to subtitle picker.
                app.pending_subtitle = None;
                app.screen = Screen::SubtitlePicker;
                app.subtitle_selected = 0;
                app.subs_loading = true;
                load_subtitles(app, stream);
            }
        }
        _ => {}
    }
}

fn load_subtitles(app: &mut App, _stream: crate::types::StreamCandidate) {
    let meta = match app.current_meta.clone() {
        Some(m) => m,
        None => return,
    };
    let tx = app.tx.clone();
    let subs = app.subtitles.clone();
    let providers = app.providers_cfg.subtitle_providers.clone();
    let season = app.current_season;
    let episode = app.current_episode;
    tokio::spawn(async move {
        let tracks = subs.search(&providers, &meta, season, episode).await;
        let _ = tx.send(AsyncMsg::SubtitlesDone(tracks));
    });
}

async fn sub_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::StreamPicker;
        }
        KeyCode::Char('n') => {
            // Skip subtitles, go straight to player select.
            app.screen = Screen::PlayerSelect;
        }
        KeyCode::Up => app.subtitle_selected = app.subtitle_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.subtitle_selected + 1 < app.subtitle_tracks.len() {
                app.subtitle_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(track) = app.subtitle_tracks.get(app.subtitle_selected).cloned() {
                let tx = app.tx.clone();
                let subs = app.subtitles.clone();
                tokio::spawn(async move {
                    let res = subs.download(&track).await;
                    let _ = tx.send(AsyncMsg::SubtitleDownloaded(res.map_err(|e| e.to_string())));
                });
            } else {
                app.screen = Screen::PlayerSelect;
            }
        }
        _ => {}
    }
}

async fn player_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::SubtitlePicker;
        }
        KeyCode::Up => app.player_selected = app.player_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.player_selected + 1 < app.players.len() {
                app.player_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(player) = app.players.get(app.player_selected).cloned() {
                launch_player(app, player).await;
            }
        }
        _ => {}
    }
}

async fn launch_player(app: &mut App, player: player::DetectedPlayer) {
    let stream = match app.streams.get(app.stream_selected).cloned() {
        Some(s) => s,
        None => {
            app.status_msg = "no stream selected".into();
            return;
        }
    };
    let title = app
        .current_meta
        .as_ref()
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "drashyam".into());

    let req = player::PlayRequest {
        stream,
        title,
        subtitle_path: app.pending_subtitle.take(),
        start_at_secs: None,
    };
    match player::play(&player, &req).await {
        Ok(()) => {
            app.status_msg = format!("launched {}", player.kind.name());
            app.screen = Screen::Home;
            // Record history.
            if let Some(m) = app.current_meta.clone() {
                app.save_history_entry(&m, 0.0, None, app.current_season, app.current_episode);
            }
        }
        Err(e) => app.status_msg = format!("player launch failed: {e}"),
    }
}
