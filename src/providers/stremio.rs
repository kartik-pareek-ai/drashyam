//! Stremio addon protocol client.
//!
//! Any addon exposing `/manifest.json` and `/stream/{type}/{id}.json` can be
//! plugged in via providers.json `stremio_addons` or user config.
//!
//! Stream ids follow the Stremio convention:
//!   movie:  {imdb_id}            e.g. tt0133093
//!   series: {imdb_id}:{season}:{episode}

use crate::types::StreamCandidate;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

pub struct StremioClient {
    client: reqwest::Client,
}

/// What we are looking up.
#[derive(Debug, Clone)]
pub struct StreamQuery {
    pub kind: String,          // "movie" | "series"
    pub imdb_id: String,       // tt...
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub title_hint: String,
}

impl StremioClient {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    fn id_for(q: &StreamQuery) -> String {
        match (q.kind.as_str(), q.season, q.episode) {
            ("series", Some(s), Some(e)) => format!("{}:{}:{}", q.imdb_id, s, e),
            _ => q.imdb_id.clone(),
        }
    }

    /// Query a single addon for streams. Never fails hard — returns empty vec
    /// on network/protocol errors so racing stays resilient.
    pub async fn query_addon(&self, addon_base: &str, q: &StreamQuery) -> Vec<StreamCandidate> {
        // Accept both addon roots ("https://x.fun") and full manifest URLs
        // ("https://x.fun/manifest.json") from providers.json / user config.
        let base = addon_base.trim_end_matches('/');
        let base = base
            .strip_suffix("/manifest.json")
            .unwrap_or(base)
            .trim_end_matches('/');
        let manifest_ok = self
            .client
            .get(format!("{}/manifest.json", base))
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        if !manifest_ok {
            return Vec::new();
        }

        let id = Self::id_for(q);
        let url = format!("{}/stream/{}/{}.json", base, q.kind, id);
        let resp = match self
            .client
            .get(&url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return Vec::new(),
        };
        let v: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };

        let mut out = Vec::new();
        if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
            for s in streams {
                if let Some(c) = parse_stream(s, base) {
                    out.push(c);
                }
            }
        }
        out
    }

    /// Race all addons concurrently; returns candidates as they resolve.
    pub async fn query_all(&self, addons: &[String], q: &StreamQuery) -> Vec<StreamCandidate> {
        use futures::stream::{FuturesUnordered, StreamExt};
        let mut set = FuturesUnordered::new();
        for addon in addons {
            set.push(self.query_addon(addon, q));
        }
        let mut out = Vec::new();
        while let Some(v) = set.next().await {
            out.extend(v);
        }
        out
    }
}

fn parse_stream(v: &Value, _addon_base: &str) -> Option<StreamCandidate> {
    let url = v
        .get("url")
        .and_then(|u| u.as_str())
        .map(String::from)
        .or_else(|| {
            // infoHash torrents -> magnet
            let ih = v.get("infoHash").and_then(|x| x.as_str())?;
            let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("video");
            Some(format!("magnet:?xt=urn:btih:{}&dn={}", ih, name))
        })?;

    let behavior_hints = v.get("behaviorHints");
    let mut headers = HashMap::new();
    if let Some(hints) = behavior_hints {
        if let Some(req_headers) = hints.get("proxyHeaders").and_then(|x| x.as_object()) {
            for (k, val) in req_headers {
                if let Some(s) = val.as_str() {
                    headers.insert(k.clone(), s.to_string());
                }
            }
        }
    }

    let title = v
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("stream")
        .to_string();
    let quality = v
        .get("description")
        .and_then(|x| x.as_str())
        .map(String::from);

    let provider = format!(
        "stremio:{}",
        host_of_url(&url).unwrap_or_else(|| "addon".into())
    );
    Some(StreamCandidate {
        url,
        title,
        quality,
        provider,
        headers,
        seeders: v.get("seeders").and_then(|x| x.as_u64()),
        size_bytes: None,
        language: None,
        subtitles: Vec::new(),
    })
}

fn host_of_url(u: &str) -> Option<String> {
    // cheap host extraction without url crate
    let rest = u.split("://").nth(1)?;
    let host = rest.split('/').next()?;
    Some(host.split(':').next()?.to_string())
}

/// Convenience: build StreamQuery from a Meta + optional episode.
pub fn query_for(meta: &crate::types::Meta, season: Option<u32>, episode: Option<u32>) -> StreamQuery {
    StreamQuery {
        kind: if meta.kind == "series" { "series".into() } else { "movie".into() },
        imdb_id: meta.imdb_id.clone().unwrap_or_else(|| meta.id.clone()),
        season,
        episode,
        title_hint: meta.name.clone(),
    }
}

/// Parse Stremio `subtitles` array inside stream objects (if present).
pub fn subtitles_from_stream(v: &Value) -> Vec<crate::types::SubtitleTrack> {
    let mut out = Vec::new();
    if let Some(subs) = v.get("subtitles").and_then(|x| x.as_array()) {
        for s in subs {
            if let (Some(url), Some(lang)) = (
                s.get("url").and_then(|x| x.as_str()),
                s.get("lang").and_then(|x| x.as_str()),
            ) {
                out.push(crate::types::SubtitleTrack {
                    id: url.to_string(),
                    lang: lang.to_string(),
                    release: s.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    file_name: String::new(),
                    download_url: url.to_string(),
                    source: "stremio".into(),
                });
            }
        }
    }
    out
}
