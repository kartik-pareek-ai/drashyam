//! Rule-driven native HTTP/HTML scrapers.
//!
//! Providers are fully declarative — defined in remote `providers.json` under
//! `scrapers[]`. Each rule provides a URL template, optional POST body, static
//! headers, and regex/JSON-path extractors. This keeps domain/decryption logic
//! out of the binary so providers can be patched remotely.

use crate::providers::cinemeta::urlencoding;
use crate::types::{ScraperRule, StreamCandidate};
use regex::Regex;
use serde_json::Value;
use std::time::Duration;

pub struct NativeScraper {
    client: reqwest::Client,
}

#[derive(Debug, Clone)]
pub struct ScrapeQuery {
    pub query: String,
    pub imdb: Option<String>,
    pub kind: String,
    pub id: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

impl NativeScraper {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    /// Render a URL/body template with query placeholders.
    fn render(template: &str, q: &ScrapeQuery) -> String {
        template
            .replace("{query}", &urlencoding(&q.query))
            .replace("{imdb}", q.imdb.as_deref().unwrap_or(""))
            .replace("{type}", &q.kind)
            .replace("{id}", &urlencoding(&q.id))
            .replace("{season}", &q.season.map(|s| s.to_string()).unwrap_or_default())
            .replace("{episode}", &q.episode.map(|e| e.to_string()).unwrap_or_default())
    }

    /// Run a single scraper rule against the query. Errors are swallowed into
    /// an empty vec so one bad provider never blocks the race.
    pub async fn run(&self, rule: &ScraperRule, q: &ScrapeQuery) -> Vec<StreamCandidate> {
        let url = Self::render(&rule.url_template, q);
        let timeout = Duration::from_secs(rule.timeout_secs.max(3));

        let mut req = match rule.method.to_uppercase().as_str() {
            "POST" => {
                let body = rule
                    .body_template
                    .as_deref()
                    .map(|b| Self::render(b, q))
                    .unwrap_or_default();
                self.client.post(&url).body(body)
            }
            _ => self.client.get(&url),
        }
        .timeout(timeout);

        for (k, v) in &rule.headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            _ => return Vec::new(),
        };

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = match resp.text().await {
            Ok(b) => b,
            Err(_) => return Vec::new(),
        };

        let mut urls: Vec<String> = Vec::new();

        // JSON path extraction (for API-style providers).
        if content_type.contains("json") || body.trim_start().starts_with('{') || body.trim_start().starts_with('[') {
            if let Ok(v) = serde_json::from_str::<Value>(&body) {
                for path in &rule.json_paths {
                    extract_json_paths(&v, path, &mut urls);
                }
            }
        }

        // Regex extraction over the raw body (HTML/JS pages).
        for pat in &rule.stream_patterns {
            match Regex::new(pat) {
                Ok(re) => {
                    for cap in re.captures_iter(&body).take(50) {
                        let found = cap
                            .get(1)
                            .or_else(|| cap.get(0))
                            .map(|m| m.as_str().to_string());
                        if let Some(u) = found {
                            if looks_like_stream(&u) {
                                urls.push(u);
                            }
                        }
                    }
                }
                Err(_) => continue,
            }
        }

        // De-dup, filter by quality keywords if configured.
        urls.sort();
        urls.dedup();
        let mut out = Vec::new();
        for u in urls {
            if !rule.quality_keywords.is_empty() {
                let hay = u.to_lowercase();
                if !rule
                    .quality_keywords
                    .iter()
                    .any(|k| hay.contains(&k.to_lowercase()))
                {
                    continue;
                }
            }
            out.push(StreamCandidate {
                url: u,
                title: format!("{} · {}", rule.name, host_of(&url)),
                quality: None,
                provider: format!("native:{}", rule.name),
                headers: rule.stream_headers.clone(),
                seeders: None,
                size_bytes: None,
                subtitles: Vec::new(),
            });
        }
        out.truncate(20);
        out
    }

    /// Race every enabled scraper concurrently.
    pub async fn race_all(
        &self,
        rules: &[ScraperRule],
        q: &ScrapeQuery,
    ) -> Vec<StreamCandidate> {
        use futures::stream::{FuturesUnordered, StreamExt};
        let mut set = FuturesUnordered::new();
        for rule in rules.iter().filter(|r| r.enabled) {
            set.push(self.run(rule, q));
        }
        let mut out = Vec::new();
        while let Some(v) = set.next().await {
            out.extend(v);
        }
        out
    }
}

/// Dot-path JSON extraction supporting `*` array wildcards:
/// "data.streams[*].url", "meta.info.imdb".
fn extract_json_paths(v: &Value, path: &str, out: &mut Vec<String>) {
    fn walk(v: &Value, segs: &[&str], out: &mut Vec<String>) {
        if segs.is_empty() {
            if let Some(s) = v.as_str() {
                if looks_like_stream(s) {
                    out.push(s.to_string());
                }
            } else if let Some(a) = v.as_array() {
                // If a wildcard terminated on an array of objects/strings, recurse one level.
                for item in a {
                    if let Some(s) = item.as_str() {
                        if looks_like_stream(s) {
                            out.push(s.to_string());
                        }
                    }
                }
            }
            return;
        }
        let (seg, rest) = (segs[0], &segs[1..]);
        if seg == "*" {
            if let Some(arr) = v.as_array() {
                for item in arr {
                    walk(item, rest, out);
                }
            }
            return;
        }
        if let Some(next) = v.get(seg) {
            walk(next, rest, out);
        }
    }
    let segs: Vec<&str> = path.split('.').collect();
    walk(v, &segs, out);
}

fn looks_like_stream(s: &str) -> bool {
    let l = s.to_lowercase();
    l.starts_with("http")
        && (l.contains(".m3u8")
            || l.contains(".mp4")
            || l.contains(".mkv")
            || l.contains("/hls/")
            || l.contains("master.m3u8")
            || l.contains("playlist"))
}

fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("?")
        .to_string()
}
