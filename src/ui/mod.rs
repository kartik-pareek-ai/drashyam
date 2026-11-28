pub mod art;

use crate::app::{App, ClickTarget, Screen, filtered_streams};
use crate::storage;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

const ACCENT: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;

pub fn render(f: &mut Frame, app: &mut App) {
    app.click_regions.clear();
    let area = f.area();
    // Update banner (non-intrusive, top line).
    let mut y_offset = 0u16;
    if let Some(u) = &app.update_info {
        let banner = Paragraph::new(Line::from(vec![
            Span::styled(" UPDATE ", Style::default().bg(Color::Yellow).fg(Color::Black)),
            Span::raw(format!(" drashyam {} → {} available — press U to update ", env!("CARGO_PKG_VERSION"), u.latest)),
        ]))
        .style(Style::default().bg(Color::Rgb(30, 30, 30)));
        let h = 1;
        f.render_widget(banner, Rect::new(area.x, area.y, area.width, h));
        y_offset = h;
    }
    let body = Rect::new(area.x, area.y + y_offset, area.width, area.height - y_offset);
    if body.height == 0 { return; }

    match app.screen {
        Screen::Home => home(f, app, body),
        Screen::Search => search(f, app, body),
        Screen::Favorites => favorites(f, app, body),
        Screen::Details => details(f, app, body),
        Screen::LanguagePicker => language_picker(f, app, body),
        Screen::QualityPicker => quality_picker(f, app, body),
        Screen::StreamPicker => stream_picker(f, app, body),
        Screen::SubtitlePicker => subtitle_picker(f, app, body),
        Screen::Downloads => downloads(f, app, body),
        Screen::Settings => settings(f, app, body),
        Screen::PlayerSelect => player_select(f, app, body),
    }
    status_bar(f, app, body);
}

fn status_bar(f: &mut Frame, app: &App, area: Rect) {
    if area.height < 2 { return; }
    let y = area.y + area.height - 1;
    let line = Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(&app.status_msg, Style::default().fg(Color::Green)),
        Span::raw("  "),
        Span::styled(footer_for(app.screen), Style::default().fg(DIM)),
    ]);
    f.render_widget(Paragraph::new(line), Rect::new(area.x, y, area.width, 1));
}

fn footer_for(s: Screen) -> &'static str {
    match s {
        Screen::Home => "j/k navigate · enter select · q quit",
        Screen::Search => "type to search · enter select · esc back",
        Screen::Favorites => "enter open · d delete · esc back",
        Screen::Details => "enter play · f favorite · r refresh · esc back",
        Screen::LanguagePicker => "enter select language · esc back",
        Screen::QualityPicker => "enter select quality · esc back",
        Screen::StreamPicker => "enter play · esc back · streams appear live",
        Screen::SubtitlePicker => "enter download+play · n no subs · esc back",
        Screen::Downloads => "esc back",
        Screen::Settings => "esc back",
        Screen::PlayerSelect => "enter play · esc cancel",
    }
}

fn home(f: &mut Frame, app: &mut App, area: Rect) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(3), Constraint::Length(6)])
        .split(area);

    let title = Paragraph::new(vec![
        Line::from(Span::styled(
            "DRASHYAM",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "stream movies, shows & anime — zero ads, zero telemetry",
            Style::default().fg(DIM),
        )),
    ])
    .block(Block::default().borders(Borders::ALL).title(" drashyam "));
    f.render_widget(title, v[0]);

    // Menu
    let items = vec![
        ListItem::new("Search"),
        ListItem::new("Favorites"),
        ListItem::new("Downloads"),
        ListItem::new("Settings"),
    ];
    let item_count = items.len();
    let mut state = ListState::default();
    state.select(Some(app.home_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" menu "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, item_count, app.home_selected, ClickTarget::Home);
    f.render_stateful_widget(list, v[1], &mut state);

    // Recent history strip
    let recent: Vec<ListItem> = app
        .history
        .iter()
        .take(5)
        .map(|h| {
            ListItem::new(format!(
                "{}  {}  ({:.0}%)",
                h.kind,
                h.name,
                h.duration_secs.map(|d| h.position_secs / d * 100.0).unwrap_or(0.0)
            ))
        })
        .collect();
    let recent_list = List::new(recent).block(
        Block::default().borders(Borders::ALL).title(" continue watching "),
    );
    f.render_widget(recent_list, v[2]);
}

fn search(f: &mut Frame, app: &mut App, area: Rect) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(3)])
        .split(area);

    let hint = if app.searching { "searching…" } else { "type & press enter" };
    let input = Paragraph::new(format!("> {}", app.search_input))
        .block(Block::default().borders(Borders::ALL).title(format!(" search ({}) ", hint)));
    f.render_widget(input, v[0]);

    let items: Vec<ListItem> = app
        .results
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let marker = if i == app.selected { "> " } else { "  " };
            ListItem::new(format!(
                "{}[{}] {} — {}",
                marker,
                m.kind,
                m.name,
                m.year.clone().unwrap_or_default()
            ))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" results "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, app.results.len(), app.selected, ClickTarget::SearchResult);
    f.render_stateful_widget(list, v[1], &mut state);
}

fn details(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(meta) = app.current_meta.clone() else {
        let p = Paragraph::new("loading…").block(Block::default().borders(Borders::ALL));
        f.render_widget(p, area);
        return;
    };

    let h = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(30), Constraint::Min(20)])
        .split(area);

    // Poster pane
    let poster_area = h[0];
    if let Some(proto) = app.poster_proto.as_mut() {
        art::render(f, proto, poster_area);
    } else {
        let p = Paragraph::new(meta.poster.clone().unwrap_or_default())
            .block(Block::default().borders(Borders::ALL).title(" poster "));
        f.render_widget(p, poster_area);
    }

    // Info pane
    let mut lines = vec![
        Line::from(Span::styled(&meta.name, Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))),
        Line::from(""),
        Line::from(vec![
            Span::styled("type: ", Style::default().fg(DIM)),
            Span::raw(&meta.kind),
        ]),
        Line::from(vec![
            Span::styled("year: ", Style::default().fg(DIM)),
            Span::raw(meta.year.clone().unwrap_or_else(|| "?".into())),
        ]),
        Line::from(vec![
            Span::styled("imdb: ", Style::default().fg(DIM)),
            Span::raw(meta.imdb_id.clone().unwrap_or_else(|| "?".into())),
        ]),
        Line::from(vec![
            Span::styled("genres: ", Style::default().fg(DIM)),
            Span::raw(meta.genres.join(", ")),
        ]),
        Line::from(""),
    ];
    if let Some(d) = &meta.description {
        for chunk in textwrap_chunks(d, 60) {
            lines.push(Line::from(Span::styled(chunk, Style::default().fg(Color::White))));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        &app.detail_msg,
        Style::default().fg(Color::Yellow),
    )));

    let info = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" details "));
    f.render_widget(info, h[1]);

    // Episodes list for series, rendered in a bottom panel.
    if meta.kind == "series" && !meta.episodes.is_empty() {
        let ep_h = (area.height / 3).min(12);
        let ep_area = Rect::new(area.x, area.y + area.height - ep_h - 1, area.width, ep_h);
        let eps: Vec<ListItem> = meta
            .episodes
            .iter()
            .enumerate()
            .take(30)
            .map(|(i, e)| {
                let marker = if i == app.episode_selected { "> " } else { "  " };
                ListItem::new(format!("{}S{}E{} — {}", marker, e.season, e.episode, e.title))
            })
            .collect();
        let ep_list = List::new(eps).block(
            Block::default().borders(Borders::ALL).title(" episodes (enter to play) "),
        );
        let ep_inner = Rect::new(ep_area.x + 1, ep_area.y + 1, ep_area.width.saturating_sub(2), ep_area.height.saturating_sub(2));
        register_list_regions(app, ep_inner, meta.episodes.len().min(30), app.episode_selected, ClickTarget::Episode);
        f.render_widget(ep_list, ep_area);
    }
}

fn textwrap_chunks(s: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        if cur.len() + word.len() + 1 > width {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() { cur.push(' '); }
        cur.push_str(word);
    }
    if !cur.is_empty() { out.push(cur); }
    out
}

/// Register clickable rows for a bordered list. `inner` is the list's inner
/// area (inside borders); each item occupies one row. Accounts for ratatui's
/// auto-scroll offset so clicks map to the right item.
fn register_list_regions(
    app: &mut App,
    inner: Rect,
    count: usize,
    selected: usize,
    make: impl Fn(usize) -> ClickTarget,
) {
    if inner.height == 0 || count == 0 {
        return;
    }
    let h = inner.height as usize;
    let offset = if count > h {
        selected.saturating_sub(h - 1)
    } else {
        0
    };
    for i in offset..(offset + h).min(count) {
        let row = inner.y + (i - offset) as u16;
        app.click_regions.push((
            Rect::new(inner.x, row, inner.width, 1),
            make(i),
        ));
    }
}

fn language_picker(f: &mut Frame, app: &mut App, area: Rect) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);

    let status = if app.racing {
        format!("⏳ {} — {} languages found", app.stream_status, app.available_languages.len())
    } else {
        format!("{} languages available", app.available_languages.len())
    };
    f.render_widget(
        Paragraph::new(status).style(Style::default().fg(ACCENT)),
        v[0],
    );

    let items: Vec<ListItem> = app
        .available_languages
        .iter()
        .enumerate()
        .map(|(i, lang)| {
            let marker = if i == app.language_selected { "> " } else { "  " };
            let count = app.streams.iter().filter(|s| s.inferred_language() == *lang).count();
            ListItem::new(format!("{}{} ({} streams)", marker, lang, count))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.language_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" select language "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, app.available_languages.len(), app.language_selected, ClickTarget::Language);
    f.render_stateful_widget(list, v[1], &mut state);
}

fn quality_picker(f: &mut Frame, app: &mut App, area: Rect) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);

    let lang = app.selected_language.as_deref().unwrap_or("Unknown");
    let status = format!("Language: {} — {} qualities available", lang, app.available_qualities.len());
    f.render_widget(
        Paragraph::new(status).style(Style::default().fg(ACCENT)),
        v[0],
    );

    let items: Vec<ListItem> = app
        .available_qualities
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let marker = if i == app.quality_selected { "> " } else { "  " };
            let count = app.streams.iter()
                .filter(|s| {
                    s.inferred_language() == lang
                        && (s.quality.clone().or_else(|| s.guessed_quality()).unwrap_or_else(|| "?".into()) == *q)
                })
                .count();
            ListItem::new(format!("{}{} ({} streams)", marker, q, count))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.quality_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" select quality "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, app.available_qualities.len(), app.quality_selected, ClickTarget::Quality);
    f.render_stateful_widget(list, v[1], &mut state);
}

fn stream_picker(f: &mut Frame, app: &mut App, area: Rect) {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);

    let status = if app.racing {
        format!("⏳ {} — {} streams so far", app.stream_status, app.streams.len())
    } else {
        app.stream_status.clone()
    };
    f.render_widget(
        Paragraph::new(status).style(Style::default().fg(ACCENT)),
        v[0],
    );

    // Filter streams by selected language and quality
    let filtered = filtered_streams(app);

    let items: Vec<ListItem> = filtered
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let marker = if i == app.stream_selected { "> " } else { "  " };
            let q = s
                .quality
                .clone()
                .or_else(|| s.guessed_quality())
                .unwrap_or_else(|| "?".into());
            let (tag, color) = if s.is_direct_http() {
                ("[HTTP]", Color::Green)
            } else {
                ("[MAGNET]", Color::Yellow)
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{}{} ", marker, tag), Style::default().fg(color)),
                Span::raw(format!("{} | {} | {}", s.title, q, s.provider)),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.stream_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" streams "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, filtered.len(), app.stream_selected, ClickTarget::Stream);
    f.render_stateful_widget(list, v[1], &mut state);
}

fn subtitle_picker(f: &mut Frame, app: &mut App, area: Rect) {
    let status = if app.subs_loading { "loading subtitles…".to_string() } else { format!("{} tracks", app.subtitle_tracks.len()) };
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);
    f.render_widget(Paragraph::new(status).style(Style::default().fg(ACCENT)), v[0]);

    let items: Vec<ListItem> = app
        .subtitle_tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let marker = if i == app.subtitle_selected { "> " } else { "  " };
            ListItem::new(format!("{}{} — {} ({})", marker, t.lang, t.release, t.source))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.subtitle_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" subtitles "));
    let inner = Rect::new(v[1].x + 1, v[1].y + 1, v[1].width.saturating_sub(2), v[1].height.saturating_sub(2));
    register_list_regions(app, inner, app.subtitle_tracks.len(), app.subtitle_selected, ClickTarget::Subtitle);
    f.render_stateful_widget(list, v[1], &mut state);
}

fn favorites(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .favorites
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let marker = if i == app.favorites_selected { "> " } else { "  " };
            ListItem::new(format!("{}[{}] {}", marker, h.kind, h.name))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.favorites_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" favorites "));
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2));
    register_list_regions(app, inner, app.favorites.len(), app.favorites_selected, ClickTarget::Favorite);
    f.render_stateful_widget(list, area, &mut state);
}

fn downloads(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .downloads
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let (done, total) = app.download_progress.get(i).copied().unwrap_or((0, 0));
            let pct = if total > 0 { done as f64 / total as f64 * 100.0 } else { 0.0 };
            let name = d.dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            ListItem::new(format!("{} — {:.1}% ({:.1}/{:.1} MB)", name, pct, done as f64 / 1e6, total as f64 / 1e6))
        })
        .collect();
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" downloads "));
    f.render_widget(list, area);
}

fn settings(f: &mut Frame, app: &mut App, area: Rect) {
    let lines = vec![
        Line::from(Span::styled("DRASHYAM SETTINGS", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))),
        Line::from(""),
        Line::from(format!("config dir: {}", storage::data_dir().map(|p| p.display().to_string()).unwrap_or_default())),
        Line::from(format!("providers: {} stremio addons, {} scrapers",
            app.providers_cfg.stremio_addons.len(), app.providers_cfg.scrapers.len())),
        Line::from(format!("players detected: {}", app.players.iter().map(|p| p.kind.name()).collect::<Vec<_>>().join(", "))),
        Line::from(format!("update repo: {}", app.providers_cfg.update.repo)),
        Line::from(""),
        Line::from(Span::styled("edit ~/.config/drashyam/config.json to add addons,", Style::default().fg(DIM))),
        Line::from(Span::styled("change player preference, or set download_dir.", Style::default().fg(DIM))),
    ];
    let p = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" settings ")).wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn player_select(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .players
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let marker = if i == app.player_selected { "> " } else { "  " };
            ListItem::new(format!("{}{} ({})", marker, p.kind.name(), p.path.display()))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.player_selected));
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(" choose player "));
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2));
    register_list_regions(app, inner, app.players.len(), app.player_selected, ClickTarget::Player);
    f.render_stateful_widget(list, area, &mut state);
}

/// Small centered dialog helper (unused reserved for confirmations).
#[allow(dead_code)]
fn dialog<'a>(f: &mut Frame, area: Rect, title: &str, lines: Vec<Line<'a>>) {
    let w = 50.min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let dlg = Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title));
    f.render_widget(Clear, Rect::new(x, y, w, h));
    f.render_widget(dlg, Rect::new(x, y, w, h));
}
