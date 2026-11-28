//! mpv Lua playback tracker — writes watch-progress state files that the app
//! reconciles into history on next launch (adapted from MovieBox-Tui's
//! tracker mechanism).
//!
//! Flow: before spawning mpv we write `drashyam_tracker.lua` into the config
//! dir and pass `--script=<path>` + `--script-opts=drashyam-*=...`. The script
//! observes `time-pos`/`duration` and atomically rewrites
//! `<data_dir>/playback/drashyam_<id>_<s>_<e>.json` every 5s, on pause, on
//! EOF and on shutdown. `reconcile_history` folds those files back into
//! `history.json` so the next playback can resume where the user left off.

use crate::storage::data_dir;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const TRACKER_LUA_CONTENT: &str = r#"local options = require 'mp.options'

local opts = {
    subject_id = "",
    season = 0,
    episode = 0,
    state_file = "",
}
options.read_options(opts, "drashyam")

local last_pos = 0
local last_dur = 0
local has_completed = false
local meta_title = ""
local seed_read = false
local last_written_pos = -1
local last_written_completed = false

local function read_seed_meta()
    if seed_read or opts.state_file == "" then return end
    seed_read = true
    local f = io.open(opts.state_file, "r")
    if not f then return end
    local content = f:read("*a")
    f:close()
    if not content then return end
    meta_title = content:match('"title":%s*"([^"]-)"') or ""
end

mp.observe_property("time-pos", "number", function(name, val)
    if val then last_pos = val end
end)

mp.observe_property("duration", "number", function(name, val)
    if val then last_dur = val end
end)

local function write_state(force_completed)
    if opts.state_file == "" then return end
    if last_dur <= 0 and last_pos <= 0 then return end
    if force_completed then has_completed = true end
    if last_dur > 0 and last_pos >= (0.90 * last_dur) then has_completed = true end

    local pos_floor = math.floor(last_pos + 0.5)
    local is_paused = mp.get_property_native("pause") == true
    if not force_completed and is_paused
        and pos_floor == last_written_pos
        and has_completed == last_written_completed then
        return
    end
    if not force_completed
        and math.abs(pos_floor - last_written_pos) < 1
        and has_completed == last_written_completed then
        return
    end

    read_seed_meta()
    local dur_val = "null"
    if last_dur > 0 then dur_val = string.format("%d", math.floor(last_dur + 0.5)) end

    local meta_json = ""
    if meta_title ~= "" then
        meta_json = string.format(',"title":%q', meta_title)
    end

    local json = string.format(
        '{"subject_id":%q,"season":%d,"episode":%d,"progress_seconds":%d,"duration_seconds":%s,"completed":%s,"timestamp":%d%s}',
        opts.subject_id,
        tonumber(opts.season) or 0,
        tonumber(opts.episode) or 0,
        math.floor(last_pos + 0.5),
        dur_val,
        has_completed and "true" or "false",
        os.time(),
        meta_json
    )

    local tmp_file = opts.state_file .. ".tmp"
    local f = io.open(tmp_file, "w")
    if f then
        f:write(json)
        f:flush()
        f:close()
        os.remove(opts.state_file)
        os.rename(tmp_file, opts.state_file)
        last_written_pos = pos_floor
        last_written_completed = has_completed
    end
end

mp.observe_property("pause", "bool", function(name, val)
    if val then write_state(false) end
end)

mp.register_event("end-file", function(event)
    if event and event.reason == "eof" then write_state(true) end
end)

mp.register_event("shutdown", function()
    write_state(false)
end)

mp.add_periodic_timer(5, function()
    write_state(false)
end)
"#;

/// State file the Lua script rewrites during playback.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackState {
    pub subject_id: String,
    #[serde(default)]
    pub season: u32,
    #[serde(default)]
    pub episode: u32,
    pub progress_seconds: u64,
    #[serde(default)]
    pub duration_seconds: Option<u64>,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub timestamp: u64,
    #[serde(default)]
    pub title: Option<String>,
}

fn scripts_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("scripts");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn playback_dir() -> Result<PathBuf> {
    let dir = data_dir()?.join("playback");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Write (or refresh) the tracker Lua script; returns its path.
pub fn ensure_tracker_script() -> Result<PathBuf> {
    let path = scripts_dir()?.join("drashyam_tracker.lua");
    let stale = fs::read_to_string(&path)
        .map(|c| c != TRACKER_LUA_CONTENT)
        .unwrap_or(true);
    if stale {
        fs::write(&path, TRACKER_LUA_CONTENT)?;
    }
    Ok(path)
}

/// Per-title state file path (subject = IMDb id, season/episode for series).
pub fn state_file_path(subject_id: &str, season: u32, episode: u32) -> Result<PathBuf> {
    Ok(playback_dir()?.join(format!(
        "drashyam_{}_{}_{}.json",
        sanitize_component(subject_id),
        season,
        episode
    )))
}

fn sanitize_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .take(120)
        .map(|c| {
            if c.is_control()
                || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ' ')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches(['.', ' ', '_']);
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

/// mpv `--script-opts` value carrying tracker parameters.
pub fn script_opts(subject_id: &str, season: u32, episode: u32, state_file: &std::path::Path) -> String {
    let sf = state_file.to_string_lossy().replace('\\', "/").replace(',', "_");
    let sid = subject_id.replace(',', "_");
    format!(
        "drashyam-subject_id={sid},drashyam-season={season},drashyam-episode={episode},drashyam-state_file={sf}"
    )
}

/// Seed the state file before launch so the Lua script can recover the title.
pub fn seed_state(subject_id: &str, season: u32, episode: u32, title: &str, progress: u64) -> Result<()> {
    let path = state_file_path(subject_id, season, episode)?;
    let state = PlaybackState {
        subject_id: subject_id.to_string(),
        season,
        episode,
        progress_seconds: progress,
        duration_seconds: None,
        completed: false,
        timestamp: now_unix(),
        title: Some(title.to_string()),
    };
    if let Ok(json) = serde_json::to_string(&state) {
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// Fold every pending playback state file into `history` (matched by
/// subject id = IMDb id + season/episode). Returns true if history changed.
pub fn reconcile_history(history: &mut Vec<crate::types::HistoryEntry>) -> bool {
    let dir = match playback_dir() {
        Ok(d) => d,
        Err(_) => return false,
    };
    let mut states: Vec<(PathBuf, PlaybackState)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(state) = serde_json::from_str::<PlaybackState>(&content) {
                    states.push((path, state));
                }
            }
        }
    }
    if states.is_empty() {
        return false;
    }
    states.sort_by_key(|(_, s)| s.timestamp);

    let mut modified = false;
    for (path, state) in states {
        // A completed watch restarts from zero next time.
        let pos = if state.completed {
            0.0
        } else {
            state.progress_seconds as f64
        };
        let dur = state.duration_seconds.map(|d| d as f64);
        let found = history.iter_mut().find(|h| {
            h.id == state.subject_id
                && h.season.unwrap_or(0) == state.season
                && h.episode.unwrap_or(0) == state.episode
        });
        if let Some(h) = found {
            h.position_secs = pos;
            if dur.is_some() {
                h.duration_secs = dur;
            }
            h.updated_at = state.timestamp as i64;
        } else {
            history.insert(
                0,
                crate::types::HistoryEntry {
                    id: state.subject_id.clone(),
                    kind: if state.season > 0 || state.episode > 0 {
                        "series".into()
                    } else {
                        "movie".into()
                    },
                    name: state.title.clone().unwrap_or_else(|| state.subject_id.clone()),
                    poster: None,
                    position_secs: pos,
                    duration_secs: dur,
                    updated_at: state.timestamp as i64,
                    season: (state.season > 0).then_some(state.season),
                    episode: (state.episode > 0).then_some(state.episode),
                },
            );
            history.truncate(200);
        }
        modified = true;
        // State consumed — remove so it isn't applied twice.
        let _ = fs::remove_file(&path);
    }
    modified
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
