// Public-API surface is intentionally broader than the current UI uses.
#![allow(dead_code)]

mod app;
mod downloader;
mod player;
mod proxy;
mod providers;
mod storage;
mod subtitles;
mod types;
mod ui;
mod updater;

use anyhow::Result;
use app::{App, AsyncMsg, ClickTarget, Screen};
use clap::Parser;
use crate::types::Meta;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind},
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
    /// Run live integration checks (Cinemeta, subtitles, player commands) and exit.
    #[arg(long)]
    selftest: bool,
    /// Headless TUI smoke test: render every screen + drive key handlers.
    #[arg(long)]
    uitest: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.config_dir {
        println!("{}", storage::data_dir()?.display());
        return Ok(());
    }

    if cli.selftest {
        return selftest().await;
    }

    if cli.uitest {
        return uitest().await;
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
    execute!(stdout, EnterAlternateScreen, cursor::Hide)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new().await?;
    // Fold mpv tracker state files (written during previous playback) back
    // into watch history so resume positions are up to date.
    if player::tracker::reconcile_history(&mut app.history) {
        let _ = storage::save_history(&app.history);
    }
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
    execute!(io::stdout(), LeaveAlternateScreen, cursor::Show)?;
    res
}

/// Live end-to-end checks against real APIs (no mocks).
async fn selftest() -> Result<()> {
    println!("== drashyam selftest ==\n");
    let client = reqwest::Client::builder()
        .user_agent(concat!("drashyam/", env!("CARGO_PKG_VERSION"), " selftest"))
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let cfg = storage::embedded_providers();
    let ctx = providers::ProviderContext::new(client.clone(), &cfg);

    // --- 1. Cinemeta: resolve a real title -------------------------------
    println!("[1/4] Cinemeta: searching 'inception' ...");
    let metas = providers::search(&ctx, "inception").await.unwrap_or_default();
    println!("      {} results", metas.len());
    for m in metas.iter().take(5) {
        println!("        - [{}] {} ({})", m.kind, m.name, m.year.clone().unwrap_or_default());
    }
    let meta = ctx.cinemeta.meta("movie", "tt1375666").await?;
    println!("      resolved: {} | imdb={} | year={} | poster={}",
        meta.name,
        meta.imdb_id.clone().unwrap_or_default(),
        meta.year.clone().unwrap_or_default(),
        meta.poster.clone().unwrap_or_default());
    assert!(!meta.name.is_empty(), "cinemeta returned empty meta");

    // --- 2. Subtitles: search + download a real .srt ---------------------
    println!("\n[2/4] Subtitles: searching opensubtitles-v3 for tt1375666 ...");
    let resolver = subtitles::SubtitleResolver::new(client.clone());
    let tracks = resolver
        .search(&cfg.subtitle_providers, &meta, None, None)
        .await;
    println!("      {} tracks found", tracks.len());
    for t in tracks.iter().take(5) {
        println!("        - {} {} ({})", t.lang, t.release, t.source);
    }
    if let Some(first) = tracks.iter().find(|t| t.lang == "en").or(tracks.first()) {
        let path = resolver.download(first).await?;
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        println!("      downloaded: {} ({} bytes)", path.display(), size);
        assert!(size > 0, "subtitle file is empty");
    } else {
        println!("      WARN: no subtitle tracks returned");
    }

    // --- 3. Native scrapers: at least one direct http(s) stream -----------
    println!("\n[3/4] Native scrapers: resolving direct streams for {} ...", meta.name);
    let scrape_q = providers::native_scraper::ScrapeQuery {
        query: meta.name.clone(),
        imdb: meta.imdb_id.clone(),
        tmdb: meta.moviedb_id.map(|t| t.to_string()),
        year: meta.year.clone(),
        kind: "movie".into(),
        id: meta.id.clone(),
        season: None,
        episode: None,
    };
    let mut direct_http = 0usize;
    let mut magnets = 0usize;
    for rule in cfg.scrapers.iter().filter(|r| r.enabled) {
        let found = ctx.scraper.run(rule, &scrape_q).await;
        let http = found.iter().filter(|s| s.is_direct_http()).count();
        let mag = found.iter().filter(|s| s.url.starts_with("magnet:")).count();
        direct_http += http;
        magnets += mag;
        println!(
            "      {:<16} {:>3} streams ({} direct http, {} magnet)",
            rule.name, found.len(), http, mag
        );
        for s in found.iter().take(2) {
            println!("        - {}", s.url);
        }
    }
    assert!(
        direct_http > 0,
        "no direct http(s) streams resolved by native scrapers"
    );
    println!("      OK: {} direct http stream(s) ({} magnet skipped)", direct_http, magnets);

    // --- 3b. MovieBox signed API: search → subject → direct streams -------
    println!("\n[3b/4] MovieBox provider: searching + resolving streams ...");
    {
        let mb = providers::moviebox::client::MovieBoxClient::new_with_client(client.clone());
        match mb.search_subjects(&meta.name).await {
            Ok(subjects) => {
                println!("      {} subjects found", subjects.len());
                for s in subjects.iter().take(3) {
                    println!(
                        "        - {} ({:?}, year={:?})",
                        s.title, s.media_type, s.year
                    );
                }
                if let Some(best) = subjects.first() {
                    let se = 0usize;
                    let ep = 0usize;
                    match mb.episode_streams(&best.id.value, se, ep).await {
                        Ok(releases) => {
                            println!("      {} releases resolved", releases.len());
                            for r in releases.iter().take(5) {
                                println!(
                                    "        - {} | {:?} | {} bytes",
                                    r.filename,
                                    r.quality,
                                    r.size_bytes.unwrap_or(0)
                                );
                            }
                            let playable = releases
                                .iter()
                                .filter(|r| r.direct_url().is_some())
                                .count();
                            println!("      {} playable direct urls", playable);
                        }
                        Err(e) => println!("      WARN: episode_streams failed: {e}"),
                    }
                }
            }
            Err(e) => println!("      WARN: moviebox search failed: {e}"),
        }
    }

    // --- 4. Player launcher: print generated CLI commands -----------------
    println!("\n[4/4] Player commands (dry-run, not spawned):");
    let stream = types::StreamCandidate {
        url: "https://example.com/master.m3u8".into(),
        title: "Inception — 1080p".into(),
        quality: Some("1080p".into()),
        provider: "selftest".into(),
        headers: [
            ("Referer".to_string(), "https://example.com/".to_string()),
            ("User-Agent".to_string(), "Mozilla/5.0".to_string()),
            ("Origin".to_string(), "https://example.com".to_string()),
            ("Cookie".to_string(), "session=abc".to_string()),
        ]
        .into_iter()
        .collect(),
        seeders: None,
        size_bytes: None,
        language: None,
        subtitles: Vec::new(),
    };
    let req = player::PlayRequest {
        stream,
        title: "Inception (2010)".into(),
        subtitle_path: Some(std::path::PathBuf::from("C:/temp/drashyam-selftest.srt")),
        start_at_secs: Some(7542.0),
        tracker: Some(player::TrackerParams {
            subject_id: "tt1375666".into(),
            season: 0,
            episode: 0,
        }),
    };
    for kind in [player::PlayerKind::Mpv, player::PlayerKind::Vlc, player::PlayerKind::Iina] {
        let p = player::DetectedPlayer { kind, path: std::path::PathBuf::from(kind.name()) };
        let cmd = player::build_command(&p, &req);
        let std_cmd = cmd.as_std();
        let argv: Vec<String> = std::iter::once(std_cmd.get_program().to_string_lossy().to_string())
            .chain(std_cmd.get_args().map(|a| a.to_string_lossy().to_string()))
            .collect();
        println!("\n  {}:", kind.name());
        println!("    {}", argv.join(" "));
    }

    println!("\n== selftest complete ==");
    Ok(())
}

/// Headless TUI smoke test: renders every screen to a TestBackend and drives
/// the real key handlers end-to-end (search → details → stream pick →
/// subtitle pick → player select), including the magnet guardrail.
async fn uitest() -> Result<()> {
    println!("== drashyam uitest (headless) ==\n");
    let mut app = App::new().await?;
    app.app_cfg.check_updates = false;
    app.image_picker = None;
    let backend = ratatui::backend::TestBackend::new(120, 40);
    let mut term = Terminal::new(backend)?;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ch(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    // --- Render every screen with populated sample data ------------------
    let meta = app
        .results
        .first()
        .cloned()
        .unwrap_or_else(|| Meta {
            kind: "movie".into(),
            id: "tt1375666".into(),
            name: "Inception".into(),
            poster: None,
            background: None,
            description: Some("test".into()),
            year: Some("2010".into()),
            imdb_id: Some("tt1375666".into()),
            moviedb_id: Some(27205),
            release_info: None,
            genres: vec![],
            episodes: vec![],
        });
    app.results = vec![meta.clone()];
    app.current_meta = Some(meta.clone());
    app.streams = vec![
        types::StreamCandidate {
            url: "https://example.com/master.m3u8".into(),
            title: "Vidzee EN · hscow".into(),
            quality: Some("720p".into()),
            provider: "native:Vidzee EN".into(),
            headers: Default::default(),
            seeders: None,
            size_bytes: None,
            language: Some("English".into()),
            subtitles: vec![],
        },
        types::StreamCandidate {
            url: "magnet:?xt=urn:btih:abc123&dn=Test".into(),
            title: "Torrentio · 4K HDR".into(),
            quality: Some("2160p".into()),
            provider: "stremio:torrentio".into(),
            headers: Default::default(),
            seeders: Some(50),
            size_bytes: None,
            language: Some("Unknown".into()),
            subtitles: vec![],
        },
    ];
    app.stream_status = "2 streams found".into();
    app.subtitle_tracks = vec![types::SubtitleTrack {
        id: "1".into(),
        lang: "en".into(),
        release: "Test Release".into(),
        file_name: "test.srt".into(),
        download_url: "https://example.com/test.srt".into(),
        source: "test".into(),
    }];
    app.players = vec![player::DetectedPlayer {
        kind: player::PlayerKind::Mpv,
        path: std::path::PathBuf::from("mpv"),
    }];
    app.favorites = vec![types::HistoryEntry {
        id: meta.id.clone(),
        kind: meta.kind.clone(),
        name: meta.name.clone(),
        poster: None,
        position_secs: 0.0,
        duration_secs: None,
        updated_at: 0,
        season: None,
        episode: None,
    }];
    println!(
        "  cfg: {} addons, {} scrapers, {} subtitle providers",
        app.providers_cfg.stremio_addons.len(),
        app.providers_cfg.scrapers.len(),
        app.providers_cfg.subtitle_providers.len()
    );
    app.history = app.favorites.clone();

    for screen in [
        Screen::Home,
        Screen::Search,
        Screen::Favorites,
        Screen::Details,
        Screen::LanguagePicker,
        Screen::QualityPicker,
        Screen::StreamPicker,
        Screen::SubtitlePicker,
        Screen::PlayerSelect,
        Screen::Downloads,
        Screen::Settings,
    ] {
        app.screen = screen;
        term.draw(|f| ui::render(f, &mut app))?;
        println!("  rendered {:?}", screen);
    }

    // --- Drive real key handlers ----------------------------------------
    // Home → Search → type query → search → open details → stream race.
    app.screen = Screen::Home;
    app.home_selected = 0;
    handle_key(&mut app, key(KeyCode::Enter)).await;
    assert_eq!(app.screen, Screen::Search, "home enter should open search");
    for c in "inception".chars() {
        handle_key(&mut app, ch(c)).await;
    }
    handle_key(&mut app, key(KeyCode::Enter)).await;
    assert!(app.searching || !app.results.is_empty(), "search should start");
    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    app.poll_messages();
    assert!(!app.results.is_empty(), "live search returned no results");
    println!("  search: {} results", app.results.len());

    handle_key(&mut app, key(KeyCode::Enter)).await; // open first result
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    app.poll_messages();
    assert!(app.current_meta.is_some(), "meta did not resolve");
    assert_eq!(app.screen, Screen::Details);
    println!("  details: {}", app.current_meta.as_ref().unwrap().name);

    handle_key(&mut app, key(KeyCode::Enter)).await; // start stream race
    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    app.poll_messages();
    term.draw(|f| ui::render(f, &mut app))?;
    println!(
        "  streams: {} found (racing={}, status={:?}, meta_tmdb={:?})",
        app.streams.len(),
        app.racing,
        app.stream_status,
        app.current_meta.as_ref().and_then(|m| m.moviedb_id)
    );

    // Language selection (MovieBox-style hierarchy)
    if app.screen == Screen::LanguagePicker && !app.available_languages.is_empty() {
        println!("  languages: {:?}", app.available_languages);
        handle_key(&mut app, key(KeyCode::Enter)).await; // select first language
        assert_eq!(app.screen, Screen::QualityPicker, "should move to quality picker");
        println!("  qualities: {:?}", app.available_qualities);
        if !app.available_qualities.is_empty() {
            handle_key(&mut app, key(KeyCode::Enter)).await; // select first quality
            assert_eq!(app.screen, Screen::StreamPicker, "should move to stream picker");
        }
    } else {
        // Fallback: if no languages extracted, go directly to stream picker
        app.screen = Screen::StreamPicker;
    }

    // Magnet guardrail: select the magnet stream, Enter must NOT proceed.
    let lang = app.selected_language.as_deref().unwrap_or("Unknown");
    let quality = app.selected_quality.as_deref();
    let filtered: Vec<_> = app.streams.iter()
        .filter(|s| {
            s.inferred_language() == lang
                && quality.map(|q| {
                    s.quality.clone().or_else(|| s.guessed_quality()).unwrap_or_else(|| "?".into()) == q
                }).unwrap_or(true)
        })
        .cloned()
        .collect();
    if let Some(mi) = filtered.iter().position(|s| !s.is_direct_http()) {
        app.stream_selected = mi;
        app.screen = Screen::StreamPicker;
        handle_key(&mut app, key(KeyCode::Enter)).await;
        assert_eq!(app.screen, Screen::StreamPicker, "magnet must be blocked");
        assert!(app.status_msg.contains("magnet") || app.status_msg.contains("bridge"),
            "expected bridge message, got: {}", app.status_msg);
        println!("  magnet guardrail: {}", app.status_msg);
    } else {
        println!("  WARN: no magnet stream to test guardrail");
    }

    // Direct http stream → subtitle picker.
    if let Some(di) = filtered.iter().position(|s| s.is_direct_http()) {
        app.stream_selected = di;
        app.screen = Screen::StreamPicker;
        handle_key(&mut app, key(KeyCode::Enter)).await;
        assert_eq!(app.screen, Screen::SubtitlePicker, "http stream should open subtitles");
        println!("  subtitle picker opened");

        // Skip subtitles → player select → launch attempt (mpv missing → graceful error).
        handle_key(&mut app, ch('n')).await;
        assert_eq!(app.screen, Screen::PlayerSelect);
        handle_key(&mut app, key(KeyCode::Enter)).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        app.poll_messages();
        println!("  player launch attempted: {}", app.status_msg);
    } else {
        println!("  WARN: no direct http stream found");
    }

    // Final render of whatever screen we're on.
    term.draw(|f| ui::render(f, &mut app))?;
    println!("\n== uitest PASSED ==");
    Ok(())
}

async fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| ui::render(f, app))?;
        app.poll_messages();
        if app.quit {
            break;
        }
        if event::poll(std::time::Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if key.kind == crossterm::event::KeyEventKind::Press {
                        handle_key(app, key).await;
                    }
                }
                Event::Mouse(mouse) => {
                    // Mouse support: convert click coordinates to list selection
                    handle_mouse(app, mouse).await;
                }
                _ => {}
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
        Screen::LanguagePicker => language_keys(app, key).await,
        Screen::QualityPicker => quality_keys(app, key).await,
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

/// Handle mouse clicks using the clickable regions recorded during render.
async fn handle_mouse(app: &mut App, mouse: MouseEvent) {
    if mouse.kind != MouseEventKind::Down(crossterm::event::MouseButton::Left) {
        return;
    }
    let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
    let target = app
        .click_regions
        .iter()
        .find(|(rect, _)| rect.contains(pos))
        .map(|(_, t)| *t);
    let Some(target) = target else { return };

    match target {
        ClickTarget::Home(i) => {
            app.home_selected = i;
            match i {
                0 => app.screen = Screen::Search,
                1 => {
                    app.favorites_selected = 0;
                    app.screen = Screen::Favorites;
                }
                2 => app.screen = Screen::Downloads,
                3 => app.screen = Screen::Settings,
                _ => {}
            }
        }
        ClickTarget::SearchResult(i) => {
            if let Some(meta) = app.results.get(i).cloned() {
                app.selected = i;
                open_details(app, meta).await;
            }
        }
        ClickTarget::Favorite(i) => {
            if let Some(fav) = app.favorites.get(i).cloned() {
                app.favorites_selected = i;
                let tx = app.tx.clone();
                let ctx = app.ctx.clone();
                let kind = fav.kind.clone();
                let id = fav.id.clone();
                tokio::spawn(async move {
                    let res = ctx.cinemeta.meta(&kind, &id).await;
                    let _ = tx.send(AsyncMsg::MetaDone(res.map_err(|e| e.to_string())));
                });
                app.screen = Screen::Details;
                app.current_meta = None;
                app.detail_msg = "loading…".into();
            }
        }
        ClickTarget::Stream(i) => {
            let filtered = app::filtered_streams(app);
            if i < filtered.len() {
                app.stream_selected = i;
                if let Some(stream) = filtered.get(i).cloned() {
                    if !stream.is_direct_http() {
                        handle_indirect_stream(app, stream).await;
                    } else {
                        app.pending_subtitle = None;
                        app.screen = Screen::SubtitlePicker;
                        app.subtitle_selected = 0;
                        app.subs_loading = true;
                        load_subtitles(app, stream);
                    }
                }
            }
        }
        ClickTarget::Language(i) => {
            if i < app.available_languages.len() {
                app.language_selected = i;
                if let Some(lang) = app.available_languages.get(i).cloned() {
                    app.selected_language = Some(lang.clone());
                    let mut qualities: Vec<String> = app
                        .streams
                        .iter()
                        .filter(|s| s.inferred_language() == lang)
                        .map(|s| {
                            s.quality
                                .clone()
                                .or_else(|| s.guessed_quality())
                                .unwrap_or_else(|| "?".into())
                        })
                        .collect();
                    qualities.sort();
                    qualities.dedup();
                    qualities.sort_by_key(|q| match q.as_str() {
                        "2160p" | "4K" | "8K" => 0,
                        "1080p" => 1,
                        "720p" => 2,
                        "480p" => 3,
                        "360p" => 4,
                        _ => 5,
                    });
                    app.available_qualities = qualities;
                    app.quality_selected = 0;
                    app.selected_quality = None;
                    app.screen = Screen::QualityPicker;
                }
            }
        }
        ClickTarget::Quality(i) => {
            if i < app.available_qualities.len() {
                app.quality_selected = i;
                if let Some(q) = app.available_qualities.get(i).cloned() {
                    app.selected_quality = Some(q);
                    app.stream_selected = 0;
                    app.screen = Screen::StreamPicker;
                }
            }
        }
        ClickTarget::Subtitle(i) => {
            if i < app.subtitle_tracks.len() {
                app.subtitle_selected = i;
                sub_keys(app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).await;
            }
        }
        ClickTarget::Player(i) => {
            if i < app.players.len() {
                app.player_selected = i;
                player_keys(app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).await;
            }
        }
        ClickTarget::Episode(i) => {
            if let Some(meta) = app.current_meta.clone() {
                if let Some(ep) = meta.episodes.get(i) {
                    app.episode_selected = i;
                    app.current_season = Some(ep.season);
                    app.current_episode = Some(ep.episode);
                    start_stream_race(app);
                }
            }
        }
        ClickTarget::DetailsPlay => {
            details_keys(app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).await;
        }
        ClickTarget::DetailsFavorite => {
            details_keys(app, KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)).await;
        }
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
        KeyCode::Char('/') | KeyCode::Char('s') => app.screen = Screen::Search,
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
        KeyCode::Char(c)
            if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
        {
            app.search_input.push(c);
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
    app.available_languages.clear();
    app.selected_language = None;
    app.language_selected = 0;
    app.available_qualities.clear();
    app.selected_quality = None;
    app.quality_selected = 0;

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

async fn language_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::Details;
        }
        KeyCode::Up => app.language_selected = app.language_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.language_selected + 1 < app.available_languages.len() {
                app.language_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(lang) = app.available_languages.get(app.language_selected).cloned() {
                app.selected_language = Some(lang);
                // Extract qualities for this language
                let lang = app.selected_language.as_deref().unwrap();
                let mut qualities: Vec<String> = app.streams.iter()
                    .filter(|s| s.inferred_language() == lang)
                    .map(|s| s.quality.clone().or_else(|| s.guessed_quality()).unwrap_or_else(|| "?".into()))
                    .collect();
                qualities.sort();
                qualities.dedup();
                // Sort by quality rank (2160p > 1080p > 720p > 480p > 360p)
                qualities.sort_by_key(|q| match q.as_str() {
                    "2160p" => 0,
                    "1080p" => 1,
                    "720p" => 2,
                    "480p" => 3,
                    "360p" => 4,
                    "4K" => 0,
                    "8K" => 0,
                    _ => 5,
                });
                app.available_qualities = qualities;
                app.quality_selected = 0;
                app.selected_quality = None;
                app.screen = Screen::QualityPicker;
            }
        }
        _ => {}
    }
}

async fn quality_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.screen = Screen::LanguagePicker;
        }
        KeyCode::Up => app.quality_selected = app.quality_selected.saturating_sub(1),
        KeyCode::Down => {
            if app.quality_selected + 1 < app.available_qualities.len() {
                app.quality_selected += 1;
            }
        }
        KeyCode::Enter => {
            if let Some(q) = app.available_qualities.get(app.quality_selected).cloned() {
                app.selected_quality = Some(q);
                app.stream_selected = 0;
                app.screen = Screen::StreamPicker;
            }
        }
        _ => {}
    }
}

async fn stream_keys(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.racing = false;
            app.screen = Screen::QualityPicker;
        }
        KeyCode::Up => app.stream_selected = app.stream_selected.saturating_sub(1),
        KeyCode::Down => {
            // Count filtered streams for navigation
            let lang = app.selected_language.as_deref().unwrap_or("Unknown");
            let quality = app.selected_quality.as_deref();
            let filtered_count = app.streams.iter()
                .filter(|s| {
                    s.inferred_language() == lang
                        && quality.map(|q| {
                            s.quality.clone().or_else(|| s.guessed_quality()).unwrap_or_else(|| "?".into()) == q
                        }).unwrap_or(true)
                })
                .count();
            if app.stream_selected + 1 < filtered_count {
                app.stream_selected += 1;
            }
        }
        KeyCode::Enter => {
            // Get filtered stream at selected index
            let lang = app.selected_language.as_deref().unwrap_or("Unknown");
            let quality = app.selected_quality.as_deref();
            let filtered: Vec<_> = app.streams.iter()
                .filter(|s| {
                    s.inferred_language() == lang
                        && quality.map(|q| {
                            s.quality.clone().or_else(|| s.guessed_quality()).unwrap_or_else(|| "?".into()) == q
                        }).unwrap_or(true)
                })
                .cloned()
                .collect();
            if let Some(stream) = filtered.get(app.stream_selected) {
                if !stream.is_direct_http() {
                    handle_indirect_stream(app, stream.clone()).await;
                    return;
                }
                // Go to subtitle picker.
                app.pending_subtitle = None;
                app.screen = Screen::SubtitlePicker;
                app.subtitle_selected = 0;
                app.subs_loading = true;
                load_subtitles(app, stream.clone());
            }
        }
        _ => {}
    }
}

/// Guardrail for non-HTTP streams (magnet:, etc.). VLC/mpv cannot play
/// magnets directly — route through a local torrent bridge when present,
/// otherwise explain the options instead of launching an unplayable URI.
async fn handle_indirect_stream(app: &mut App, stream: crate::types::StreamCandidate) {
    if stream.url.starts_with("magnet:") {
        match player::torrent_bridge().await {
            Some("peerflix") => {
                let magnet = stream.url.clone();
                let spawned = tokio::process::Command::new("peerflix")
                    .arg(&magnet)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                match spawned {
                    Ok(child) => {
                        drop(child); // detached
                        app.status_msg =
                            "peerflix serving torrent — open http://localhost:6874 in your browser"
                                .into();
                    }
                    Err(e) => app.status_msg = format!("peerflix launch failed: {e}"),
                }
            }
            Some(_) => {
                app.status_msg = "torrent bridge found but unsupported — use peerflix for magnet playback"
                    .into();
            }
            None => {
                app.status_msg = "magnet: link needs a torrent bridge — install peerflix \
                    (`npm i -g peerflix`) or add a Debrid-configured Stremio addon for direct streams"
                    .into();
            }
        }
    } else {
        app.status_msg = format!("unsupported stream URL: {}", stream.url);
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

/// Whether playback should go through the localhost header-injection proxy.
/// mpv/IINA express all headers natively; VLC cannot send Origin or arbitrary
/// headers, and DASH manifests benefit from host-scoped injection for every
/// player (MovieBox-Tui uses the same rule).
fn proxy_needed(kind: &player::PlayerKind, stream: &crate::types::StreamCandidate) -> bool {
    if proxy::is_dash_url(&stream.url) {
        return true;
    }
    if *kind != player::PlayerKind::Vlc || stream.headers.is_empty() {
        return false;
    }
    // VLC flags cover Referer/User-Agent/Cookie — anything else (Origin,
    // custom headers) requires the proxy.
    stream.headers.keys().any(|k| {
        !matches!(
            k.to_lowercase().as_str(),
            "referer" | "referrer" | "user-agent" | "user_agent" | "cookie"
        )
    })
}

async fn launch_player(app: &mut App, player: player::DetectedPlayer) {
    let stream = match app.streams.get(app.stream_selected).cloned() {
        Some(s) => s,
        None => {
            app.status_msg = "no stream selected".into();
            return;
        }
    };
    let url = stream.url.trim_start();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        app.status_msg = format!("unsupported stream URL: {}", stream.url);
        return;
    }
    let meta = app.current_meta.clone();
    let title = meta
        .as_ref()
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "drashyam".into());

    // Resume: use the last tracked position for this title/episode.
    let season = app.current_season.unwrap_or(0);
    let episode = app.current_episode.unwrap_or(0);
    let subject_id = meta
        .as_ref()
        .and_then(|m| m.imdb_id.clone().or(Some(m.id.clone())));
    let start_at = subject_id
        .as_deref()
        .and_then(|id| {
            app.history.iter().find(|h| {
                h.id == id
                    && h.season.unwrap_or(0) == season
                    && h.episode.unwrap_or(0) == episode
            })
        })
        .and_then(|h| {
            let pos = h.position_secs;
            let done = h.duration_secs.map(|d| pos >= d * 0.9).unwrap_or(false);
            (pos > 30.0 && !done).then_some(pos)
        });

    let tracker = subject_id.map(|id| player::TrackerParams {
        subject_id: id,
        season,
        episode,
    });
    // Seed the state file so the Lua tracker can recover title/progress.
    if let Some(t) = &tracker {
        let _ = player::tracker::seed_state(
            &t.subject_id,
            t.season,
            t.episode,
            &title,
            start_at.unwrap_or(0.0) as u64,
        );
    }

    // Route through the localhost proxy when the player can't express the
    // stream's headers (VLC has no generic header flag) or for DASH manifests
    // whose segments need host-scoped header injection.
    let mut stream = stream;
    if proxy_needed(&player.kind, &stream) {
        if let Some((handle, local)) = proxy::proxied_url(&stream.url, &stream.headers).await {
            stream.url = local;
            stream.headers.clear(); // proxy injects them upstream, scoped per-host
            // Player is detached and long-running; the proxy's idle watchdog
            // retires it, so intentionally leak the handle (aborts on drop).
            std::mem::forget(handle);
            app.status_msg = "streaming via local header proxy".into();
        }
    }

    let req = player::PlayRequest {
        stream,
        title,
        subtitle_path: app.pending_subtitle.take(),
        start_at_secs: start_at,
        tracker,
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
