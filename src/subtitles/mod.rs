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
        meta: &Meta,
    ) -> Result<Vec<SubtitleTrack>> {
        if p.kind == "stremio" {
            return self.search_stremio(p, imdb, season, episode, meta).await;
        }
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

    /// Stremio-protocol subtitle addon (e.g. OpenSubtitles v3):
    /// GET {base}/subtitles/{type}/{id}.json where series id is `imdb:s:e`.
    async fn search_stremio(
        &self,
        p: &SubtitleProviderConfig,
        imdb: &str,
        season: Option<u32>,
        episode: Option<u32>,
        meta: &Meta,
    ) -> Result<Vec<SubtitleTrack>> {
        let kind = if meta.kind == "series" { "series" } else { "movie" };
        let id = match (kind, season, episode) {
            ("series", Some(s), Some(e)) => format!("{}:{}:{}", imdb, s, e),
            _ => imdb.to_string(),
        };
        let url = format!(
            "{}/subtitles/{}/{}.json",
            p.base_url.trim_end_matches('/'),
            kind,
            urlencoding(&id)
        );
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(12))
            .send()
            .await?
            .error_for_status()?;
        let v: Value = resp.json().await?;

        let mut tracks = Vec::new();
        if let Some(items) = v.get("subtitles").and_then(|x| x.as_array()) {
            for item in items.iter().take(100) {
                let (Some(sub_url), Some(raw_lang)) = (
                    item.get("url").and_then(|x| x.as_str()),
                    item.get("lang").and_then(|x| x.as_str()),
                ) else {
                    continue;
                };
                let release = item
                    .get("movieReleaseName")
                    .and_then(|x| x.as_str())
                    .or_else(|| item.get("releaseGroup").and_then(|x| x.as_str()))
                    .unwrap_or("")
                    .to_string();
                tracks.push(SubtitleTrack {
                    id: item
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or(sub_url)
                        .to_string(),
                    lang: normalize_lang(raw_lang),
                    release,
                    file_name: item
                        .get("subtitleFileName")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    download_url: sub_url.to_string(),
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

/// Normalize ISO-639 codes: stremio addons return 3-letter ("eng"), wyzie
/// returns 2-letter ("en"). Keep 2-letter, map common 3-letter codes.
fn normalize_lang(lang: &str) -> String {
    let l = lang.to_lowercase();
    match l.as_str() {
        "eng" => "en".into(),
        "hin" => "hi".into(),
        "spa" => "es".into(),
        "fre" | "fra" => "fr".into(),
        "ara" => "ar".into(),
        "por" => "pt".into(),
        "ben" => "bn".into(),
        "tam" => "ta".into(),
        "tel" => "te".into(),
        "urd" => "ur".into(),
        "pan" => "pa".into(),
        "mar" => "mr".into(),
        "guj" => "gu".into(),
        "kan" => "kn".into(),
        "mal" => "ml".into(),
        "ori" => "or".into(),
        "asm" => "as".into(),
        "nep" => "ne".into(),
        "rus" => "ru".into(),
        "jpn" => "ja".into(),
        "kor" => "ko".into(),
        "zho" | "chi" => "zh".into(),
        "deu" | "ger" => "de".into(),
        "ita" => "it".into(),
        "nld" | "dut" => "nl".into(),
        "pol" => "pl".into(),
        "tur" => "tr".into(),
        "tha" => "th".into(),
        "vie" => "vi".into(),
        "ind" => "id".into(),
        "msa" | "may" => "ms".into(),
        "fil" | "tgl" => "tl".into(),
        "ukr" => "uk".into(),
        "ell" | "gre" => "el".into(),
        "heb" => "he".into(),
        "fas" | "per" => "fa".into(),
        _ => l.chars().take(2).collect(),
    }
}
