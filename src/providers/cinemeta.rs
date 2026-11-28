//! Cinemeta client — keyless metadata engine used for search, details,
//! season/episode listing, and IMDb ID resolution.
//!
//! API shape (public, no auth):
//!   GET {base}/catalog/{type}/top/search={query}.json
//!   GET {base}/catalog/{type}/{id}.json
//!   GET {base}/meta/{type}/{id}.json
//! where type is movie|series.

use crate::types::{Episode, Meta};
use anyhow::{Context, Result};
use serde_json::Value;
use std::time::Duration;

pub struct Cinemeta {
    client: reqwest::Client,
    base: String,
}

impl Cinemeta {
    pub fn new(client: reqwest::Client, base: String) -> Self {
        Self { client, base: base.trim_end_matches('/').to_string() }
    }

    async fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base, path);
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .with_context(|| format!("cinemeta request failed: {url}"))?
            .error_for_status()?;
        Ok(resp.json().await?)
    }

    /// Search catalog. Returns up to `limit` metas.
    pub async fn search(&self, kind: &str, query: &str, limit: usize) -> Result<Vec<Meta>> {
        let q = urlencoding(query);
        let path = format!("/catalog/{}/top/search={}.json", kind, q);
        let v = self.get_json(&path).await?;
        let mut out = Vec::new();
        if let Some(metas) = v.pointer("/metas") {
            if let Some(arr) = metas.as_array() {
                for m in arr.iter().take(limit) {
                    if let Some(meta) = parse_meta(m) {
                        out.push(meta);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Fetch full meta (incl. episodes for series) by cinemeta id or imdb id.
    pub async fn meta(&self, kind: &str, id: &str) -> Result<Meta> {
        let path = format!("/meta/{}/{}.json", kind, id);
        let v = self.get_json(&path).await?;
        let meta_v = v.get("meta").cloned().unwrap_or(v);
        parse_meta(&meta_v).context("cinemeta returned no meta")
    }

    /// Resolve an IMDb id (tt...) into a full Meta for the given kind.
    pub async fn resolve_imdb(&self, kind: &str, imdb: &str) -> Result<Meta> {
        self.meta(kind, imdb).await
    }
}

/// Search across both movies and series concurrently. Fails only when BOTH
/// kinds error — a single-kind outage still yields partial results.
pub async fn search_all(
    cinemeta: &Cinemeta,
    query: &str,
    limit_per_kind: usize,
) -> Result<Vec<Meta>> {
    let (movies, series) = tokio::join!(
        cinemeta.search("movie", query, limit_per_kind),
        cinemeta.search("series", query, limit_per_kind),
    );
    let mut out = Vec::new();
    match (movies, series) {
        (Ok(m), Ok(s)) => {
            out.extend(m);
            out.extend(s);
        }
        (Ok(m), Err(_)) => out.extend(m),
        (Err(_), Ok(s)) => out.extend(s),
        (Err(me), Err(se)) => {
            return Err(anyhow::anyhow!("cinemeta unreachable: {me:#} / {se:#}"));
        }
    }
    // Stable interleave-free ordering: movies then series; cap total.
    out.truncate(limit_per_kind * 2);
    Ok(out)
}

/// Expand a series Meta's video list into flat episodes.
pub fn episodes_of(meta: &Meta) -> Vec<Episode> {
    meta.episodes.clone()
}

fn parse_meta(v: &Value) -> Option<Meta> {
    let id = v.get("id")?.as_str()?.to_string();
    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let kind = v
        .get("type")
        .and_then(|x| x.as_str())
        .unwrap_or("movie")
        .to_string();

    let mut episodes = Vec::new();
    if let Some(videos) = v.get("videos").and_then(|x| x.as_array()) {
        for vid in videos {
            let season = vid.get("season").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let episode = vid.get("episode").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            episodes.push(Episode {
                season,
                episode,
                title: vid
                    .get("title")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                released: vid
                    .get("released")
                    .and_then(|x| x.as_str())
                    .map(String::from),
                overview: vid
                    .get("overview")
                    .and_then(|x| x.as_str())
                    .map(String::from),
            });
        }
    }

    Some(Meta {
        kind,
        id,
        name,
        poster: v.get("poster").and_then(|x| x.as_str()).map(String::from),
        background: v.get("background").and_then(|x| x.as_str()).map(String::from),
        description: v.get("description").and_then(|x| x.as_str()).map(String::from),
        year: v
            .get("year")
            .or_else(|| v.get("releaseInfo"))
            .and_then(|x| x.as_str())
            .map(String::from),
        imdb_id: v.get("imdb_id").and_then(|x| x.as_str()).map(String::from),
        moviedb_id: v
            .get("moviedb_id")
            .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64))),
        release_info: v.get("release_info").and_then(|x| x.as_str()).map(String::from),
        genres: v
            .get("genres")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|g| g.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        episodes,
    })
}

/// Fetch posters for a list of metas concurrently, returning (id -> bytes) is
/// intentionally left to the caller via reqwest; this helper just builds URLs.
pub fn poster_url(meta: &Meta) -> Option<&str> {
    meta.poster.as_deref()
}

/// Minimal percent-encoding for query/path segments (RFC 3986 unreserved kept).
pub fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Download a poster image to bytes (used by the art renderer).
pub async fn fetch_image(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.bytes().await?.to_vec())
}
