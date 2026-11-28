//! Cross-platform media player detection and header-aware spawning.
//!
//! Supports VLC, mpv, and IINA on Windows, macOS, Linux, and Android/Termux.
//! Players are launched detached with per-player CLI flags for HTTP headers
//! (Referer/User-Agent/Origin/Cookie) and subtitle files.

use crate::storage::AppConfig;
use crate::types::StreamCandidate;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub mod tracker;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerKind {
    Mpv,
    Vlc,
    Iina,
}

impl PlayerKind {
    pub fn name(&self) -> &'static str {
        match self {
            PlayerKind::Mpv => "mpv",
            PlayerKind::Vlc => "vlc",
            PlayerKind::Iina => "iina",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectedPlayer {
    pub kind: PlayerKind,
    pub path: PathBuf,
}

/// Candidate binary names per platform.
fn candidate_names(kind: PlayerKind) -> &'static [&'static str] {
    match kind {
        PlayerKind::Mpv => &["mpv", "mpv.exe"],
        PlayerKind::Vlc => &["vlc", "vlc.exe"],
        PlayerKind::Iina => &["iina", "iina-cli", "open -a IINA"],
    }
}

/// Detect which players are installed, honoring user preference order.
pub async fn detect_players(cfg: &AppConfig) -> Vec<DetectedPlayer> {
    let mut found: Vec<DetectedPlayer> = Vec::new();
    for pref in &cfg.player_preference {
        let kind = match pref.as_str() {
            "mpv" => PlayerKind::Mpv,
            "vlc" => PlayerKind::Vlc,
            "iina" => PlayerKind::Iina,
            _ => continue,
        };
        for name in candidate_names(kind) {
            // Skip compound commands like "open -a IINA" for direct exec.
            if name.contains(' ') {
                continue;
            }
            if which(name).await {
                found.push(DetectedPlayer {
                    kind,
                    path: PathBuf::from(name),
                });
                break;
            }
        }
        // PATH lookup missed — probe well-known install locations (VLC is
        // rarely on PATH on Windows; mpv/IINA live inside .app bundles).
        if !found.iter().any(|p| p.kind == kind) {
            for path in well_known_paths(kind) {
                if path.is_file() {
                    found.push(DetectedPlayer { kind, path });
                    break;
                }
            }
        }
    }
    // macOS IINA fallback: check /Applications.
    #[cfg(target_os = "macos")]
    {
        let app = Path::new("/Applications/IINA.app/Contents/MacOS/iina-cli");
        if app.exists()
            && !found.iter().any(|p| p.kind == PlayerKind::Iina)
        {
            found.push(DetectedPlayer { kind: PlayerKind::Iina, path: app.to_path_buf() });
        }
    }
    found
}

/// Well-known install paths per platform for players that aren't on PATH.
fn well_known_paths(kind: PlayerKind) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match kind {
        PlayerKind::Vlc => {
            if cfg!(windows) {
                for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
                    if let Ok(base) = std::env::var(var) {
                        out.push(Path::new(&base).join("VideoLAN\\VLC\\vlc.exe"));
                    }
                }
            } else if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Applications/VLC.app/Contents/MacOS/VLC"));
            } else {
                out.push(PathBuf::from("/usr/bin/vlc"));
                out.push(PathBuf::from("/usr/local/bin/vlc"));
                out.push(PathBuf::from("/snap/bin/vlc"));
            }
        }
        PlayerKind::Mpv => {
            if cfg!(windows) {
                for var in ["ProgramFiles", "LOCALAPPDATA"] {
                    if let Ok(base) = std::env::var(var) {
                        out.push(Path::new(&base).join("mpv\\mpv.exe"));
                    }
                }
                out.push(PathBuf::from("C:\\mpv\\mpv.exe"));
            } else if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Applications/mpv.app/Contents/MacOS/mpv"));
                out.push(PathBuf::from("/opt/homebrew/bin/mpv"));
            } else {
                out.push(PathBuf::from("/usr/bin/mpv"));
                out.push(PathBuf::from("/usr/local/bin/mpv"));
                out.push(PathBuf::from(
                    "/home/user/.local/share/flatpak/exports/bin/io.mpv.Mpv",
                ));
            }
        }
        PlayerKind::Iina => {
            if cfg!(target_os = "macos") {
                out.push(PathBuf::from("/Applications/IINA.app/Contents/MacOS/iina-cli"));
            }
        }
    }
    out
}

async fn which(name: &str) -> bool {
    // `where` on Windows, `which` elsewhere; also bare PATH lookup via Command.
    let prog = if cfg!(windows) { "where" } else { "which" };
    Command::new(prog)
        .arg(name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Headers normalized for player CLI usage.
#[derive(Debug, Default)]
pub struct PlayHeaders {
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    pub origin: Option<String>,
    pub cookie: Option<String>,
    pub extra: Vec<(String, String)>,
}

impl PlayHeaders {
    pub fn from_map(map: &HashMap<String, String>) -> Self {
        let mut h = PlayHeaders::default();
        for (k, v) in map {
            match k.to_lowercase().as_str() {
                "referer" | "referrer" => h.referer = Some(v.clone()),
                "user-agent" | "user_agent" => h.user_agent = Some(v.clone()),
                "origin" => h.origin = Some(v.clone()),
                "cookie" => h.cookie = Some(v.clone()),
                other => h.extra.push((other.to_string(), v.clone())),
            }
        }
        h
    }

    /// mpv --http-header-fields value: "Key: Value,Key2: Value2"
    fn mpv_fields(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(r) = &self.referer { parts.push(format!("Referer: {}", r)); }
        if let Some(u) = &self.user_agent { parts.push(format!("User-Agent: {}", u)); }
        if let Some(o) = &self.origin { parts.push(format!("Origin: {}", o)); }
        if let Some(c) = &self.cookie { parts.push(format!("Cookie: {}", c)); }
        for (k, v) in &self.extra { parts.push(format!("{}: {}", k, v)); }
        if parts.is_empty() { None } else { Some(parts.join(",")) }
    }

    /// VLC flags (each header as --http-<name> is not supported; VLC uses
    /// --http-referrer / --http-user-agent / --http-cookie etc.)
    fn vlc_args(&self, cmd: &mut Command) {
        if let Some(r) = &self.referer { cmd.arg(format!("--http-referrer={}", r)); }
        if let Some(u) = &self.user_agent { cmd.arg(format!("--http-user-agent={}", u)); }
        if let Some(o) = &self.origin { cmd.arg(format!("--http-origin={}", o)); }
        if let Some(c) = &self.cookie { cmd.arg(format!("--http-cookie={}", c)); }
        for (k, v) in &self.extra {
            let name = k.replace('_', "-");
            cmd.arg(format!("--http-{}={}", name, v));
        }
    }
}

/// Detect a local torrent→HTTP bridge on PATH. `peerflix` is preferred — it
/// serves a magnet over local HTTP for browser/player playback.
pub async fn torrent_bridge() -> Option<&'static str> {
    for (names, label) in [
        (&["peerflix", "peerflix.exe"][..], "peerflix"),
        (&["webtorrent", "webtorrent.exe"][..], "webtorrent"),
    ] {
        for name in names {
            if which(name).await {
                return Some(label);
            }
        }
    }
    None
}

/// Launch options for a playback attempt.
pub struct PlayRequest {
    pub stream: StreamCandidate,
    pub title: String,
    pub subtitle_path: Option<PathBuf>,
    pub start_at_secs: Option<f64>,
    /// mpv Lua tracker params — enables watch-position reporting for resume.
    pub tracker: Option<TrackerParams>,
}

/// Identity used for the playback state file (subject = IMDb id).
#[derive(Debug, Clone)]
pub struct TrackerParams {
    pub subject_id: String,
    pub season: u32,
    pub episode: u32,
}

/// Build the exact player command (program + args) for a playback request.
/// Exposed for `--selftest` dry-run printing and unit testing.
pub fn build_command(player: &DetectedPlayer, req: &PlayRequest) -> Command {
    let headers = PlayHeaders::from_map(&req.stream.headers);
    let mut cmd = Command::new(&player.path);

    // Common: detach so TUI keeps running / terminal is freed.
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    match player.kind {
        PlayerKind::Mpv => {
            if let Some(f) = headers.mpv_fields() {
                cmd.arg(format!("--http-header-fields={}", f));
            }
            if let Some(sub) = &req.subtitle_path {
                cmd.arg(format!("--sub-file={}", sub.display()));
            }
            cmd.arg(format!("--force-media-title={}", req.title));
            // Stream resilience: reconnect on flaky CDNs, don't linger idle.
            cmd.arg("--stream-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5");
            cmd.arg("--idle=no").arg("--keep-open=no");
            if let Some(t) = req.start_at_secs {
                cmd.arg(format!("--start={:.0}", t));
            }
            if let Some(tr) = &req.tracker {
                add_tracker_args(&mut cmd, "--", tr);
            }
            cmd.arg(&req.stream.url);
        }
        PlayerKind::Vlc => {
            headers.vlc_args(&mut cmd);
            if let Some(sub) = &req.subtitle_path {
                cmd.arg(format!("--sub-file={}", sub.display()));
            }
            cmd.arg(format!("--meta-title={}", req.title));
            if let Some(t) = req.start_at_secs {
                cmd.arg(format!("--start-time={:.0}", t));
            }
            cmd.arg(&req.stream.url);
        }
        PlayerKind::Iina => {
            // IINA wraps mpv options with --mpv-<opt>.
            if let Some(f) = headers.mpv_fields() {
                cmd.arg(format!("--mpv-http-header-fields={}", f));
            }
            if let Some(sub) = &req.subtitle_path {
                cmd.arg(format!("--mpv-sub-file={}", sub.display()));
            }
            if let Some(t) = req.start_at_secs {
                cmd.arg(format!("--mpv-start={:.0}", t));
            }
            if let Some(tr) = &req.tracker {
                add_tracker_args(&mut cmd, "--mpv-", tr);
            }
            cmd.arg(&req.stream.url);
        }
    }

    cmd
}

/// Attach the mpv Lua tracker (`--script` + `--script-opts`) so playback
/// progress is reported back into drashyam's history for resume.
fn add_tracker_args(cmd: &mut Command, prefix: &str, tr: &TrackerParams) {
    if let (Ok(script), Ok(state_file)) = (
        tracker::ensure_tracker_script(),
        tracker::state_file_path(&tr.subject_id, tr.season, tr.episode),
    ) {
        let script_str = script.to_string_lossy().replace('\\', "/");
        cmd.arg(format!("{prefix}script={script_str}"));
        cmd.arg(format!(
            "{prefix}script-opts={}",
            tracker::script_opts(&tr.subject_id, tr.season, tr.episode, &state_file)
        ));
    }
}

/// Spawn the player detached. Returns once the child process is spawned.
pub async fn play(player: &DetectedPlayer, req: &PlayRequest) -> Result<()> {
    let mut cmd = build_command(player, req);

    // Detach: on Unix use setsid via pre_exec is overkill; spawn + don't await.
    let child = cmd.spawn().context("failed to spawn player")?;
    // Intentionally leak the Child handle — player is a long-running detached
    // GUI process; dropping Child does NOT kill the process on any platform.
    drop(child);
    Ok(())
}
