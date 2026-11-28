//! Auto-subtitle resolver.
//!
//! Queries configured subtitle providers (Wyzie Subs by default) by IMDb id
//! (+ season/episode for series), lets the user pick a track, downloads the
//! subtitle file into the local cache dir, and returns a path the player
//! can consume via --sub-file / --http-header-fields etc.

use crate::providers::cinemeta::urlencoding;
use crate::storage;
use crate::types::{Meta, SubtitleProviderConfig, SubtitleTrack};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

pub struct SubtitleResolver {
    client: reqwest::Client,
}

impl SubtitleResolver {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    fn subtitle_dir() -> Result<PathBuf> {
        let d = storage::data_dir()?.join("subs");
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    /// Search all enabled providers concurrently; results tagged with source.
    pub async fn search(
        &self,
        providers: &[SubtitleProviderConfig],
        meta: &Meta,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Vec<SubtitleTrack> {
        let imdb = meta.imdb_id.clone().unwrap_or_else(|| meta.id.clone());
        let mut out = Vec::new();
        for p in providers.iter().filter(|p| p.enabled) {
            let futs = self.search_provider(p, &imdb, season, episode, meta);
            if let Ok(mut v) = futs.await {
                out.append(&mut v);
            }
        }
        out
    }

    async fn search_provider(
        &self,
        p: &SubtitleProviderConfig,
        imdb: &str,
        season: Option<u32>,
        episode: Option<u32>,
        _meta: &Meta,
    ) -> Result<Vec<SubtitleTrack>> {
        let season_episode = match (season, episode) {
            (Some(s), Some(e)) => format!("&season={}&episode={}", s, e),
            _ => String::new(),
        };
        let path = p
            .search_path
            .replace("{imdb}", imdb)
            .replace("{season_episode}", &season_episode);
        let url = format!("{}{}", p.base_url.trim_end_matches('/'), path);

        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(12))
            .send()
            .await?
            .error_for_status()?;
        let v: Value = resp.json().await?;

        let mut tracks = Vec::new();
        // Wyzie returns {"subtitles":[{id,lang,release,...}]} or a bare array.
        let arr = v
            .get("subtitles")
            .and_then(|x| x.as_array())
            .or_else(|| v.as_array());
        if let Some(items) = arr {
            for item in items.iter().take(100) {
                let id = item
                    .get("id")
                    .and_then(|x| x.as_str())
                    .map(String::from)
                    .unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                let lang = item
                    .get("lang")
                    .and_then(|x| x.as_str())
                    .unwrap_or("und")
                    .to_string();
                let release = item
                    .get("release")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let dl = format!(
                    "{}{}",
                    p.base_url.trim_end_matches('/'),
                    p.download_path.replace("{sub_id}", &urlencoding(&id))
                );
                tracks.push(SubtitleTrack {
                    id,
                    lang,
                    release,
                    file_name: String::new(),
                    download_url: dl,
                    source: p.name.clone(),
                });
            }
        }
        Ok(tracks)
    }

    /// Download a subtitle track to the local cache and return its path.
    pub async fn download(&self, track: &SubtitleTrack) -> Result<PathBuf> {
        let resp = self
            .client
            .get(&track.download_url)
            .timeout(Duration::from_secs(20))
            .send()
            .await?
            .error_for_status()?;
        let bytes = resp.bytes().await?;

        let safe_lang = track.lang.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let safe_rel: String = track
            .release
            .chars()
            .take(40)
            .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
            .collect();
        let ext = if track.download_url.contains(".vtt") { "vtt" } else { "srt" };
        let name = format!("{}_{}_{}.{}", track.source, safe_lang, safe_rel, ext);
        let path = Self::subtitle_dir()?.join(name);
        std::fs::write(&path, &bytes).context("write subtitle file")?;
        Ok(path)
    }
}
