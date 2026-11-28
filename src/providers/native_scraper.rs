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
    pub tmdb: Option<String>,
    pub year: Option<String>,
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
            .replace("{tmdb}", q.tmdb.as_deref().unwrap_or(""))
            .replace("{year}", q.year.as_deref().unwrap_or(""))
            .replace("{type}", &q.kind)
            .replace("{id}", &urlencoding(&q.id))
            .replace("{season}", &q.season.map(|s| s.to_string()).unwrap_or_default())
            .replace("{episode}", &q.episode.map(|e| e.to_string()).unwrap_or_default())
    }

    /// Run a single scraper rule against the query. Errors are swallowed into
    /// an empty vec so one bad provider never blocks the race.
    pub async fn run(&self, rule: &ScraperRule, q: &ScrapeQuery) -> Vec<StreamCandidate> {
        // Kind filter: rules may restrict themselves to movies or series.
        if !rule.media_types.is_empty() && !rule.media_types.iter().any(|t| t == &q.kind) {
            return Vec::new();
        }
        // TMDB-keyed rules are useless without a moviedb_id.
        if rule.url_template.contains("{tmdb}") && q.tmdb.is_none() {
            return Vec::new();
        }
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
                            if may_be_stream(&u) {
                                urls.push(u);
                            }
                        }
                    }
                }
                Err(_) => continue,
            }
        }

        // Optional per-candidate URL filter (episode matching, language, ...).
        let must_match = rule
            .url_must_match
            .as_deref()
            .and_then(|p| Regex::new(&Self::render(p, q)).ok());

        // De-dup, filter by quality keywords if configured, best quality first.
        urls.sort();
        urls.dedup();
        urls.sort_by_cached_key(|u| quality_rank(u));
        let mut out = Vec::new();
        for u in urls {
            // Resolve protocol-relative/absolute-path/relative URLs against the
            // request URL so directory-listing scrapers yield playable links.
            let u = resolve_url(&url, &u);
            // Strict gate: only emit absolute http(s) streams or magnets.
            if !(looks_like_stream(&u) || u.starts_with("magnet:")) {
                continue;
            }
            if let Some(re) = &must_match {
                if !re.is_match(&u) {
                    continue;
                }
            }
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
            let cand = StreamCandidate {
                quality: guess_quality(&u),
                url: u,
                title: format!("{} · {}", rule.name, host_of(&url)),
                provider: format!("native:{}", rule.name),
                headers: rule.stream_headers.clone(),
                seeders: None,
                size_bytes: None,
                language: None,
                subtitles: Vec::new(),
            };
            out.push(cand);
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
                if may_be_stream(s) {
                    out.push(s.to_string());
                }
            } else if let Some(a) = v.as_array() {
                // If a wildcard terminated on an array of objects/strings, recurse one level.
                for item in a {
                    if let Some(s) = item.as_str() {
                        if may_be_stream(s) {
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

/// Loose pre-filter applied to raw extracted strings (may be relative URLs).
fn may_be_stream(s: &str) -> bool {
    let l = s.to_lowercase();
    l.starts_with("http")
        || l.starts_with("magnet:")
        || l.contains(".m3u8")
        || l.contains(".mp4")
        || l.contains(".mkv")
        || l.contains(".avi")
        || l.contains(".webm")
        || l.contains("/hls/")
        || l.contains("master.m3u8")
        || l.contains("playlist")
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

/// Resolve an extracted URL against the request URL:
/// absolute URLs pass through; "/path" joins the origin; bare/relative paths
/// resolve against the request's directory (handles "./" and "../").
fn resolve_url(request_url: &str, found: &str) -> String {
    let f = found.trim();
    if f.starts_with("http://") || f.starts_with("https://") || f.starts_with("magnet:") {
        return f.to_string();
    }
    // Split request into scheme://authority + path.
    let (origin, base_dir) = match request_url.split_once("://") {
        Some((scheme, rest)) => {
            let authority = rest.split('/').next().unwrap_or("");
            let path = rest.get(authority.len()..).unwrap_or("/");
            let dir = match path.rfind('/') {
                Some(i) => &path[..=i],
                None => "/",
            };
            (format!("{}://{}", scheme, authority), dir.to_string())
        }
        None => return f.to_string(),
    };
    if let Some(p) = f.strip_prefix('/') {
        return format!("{}/{}", origin, p);
    }
    // Relative: normalize "./" and "../" against base_dir.
    let mut segs: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in f.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    format!("{}/{}", origin, segs.join("/"))
}

/// Lower rank = better quality (used to sort candidates).
fn quality_rank(url: &str) -> u8 {
    let hay = url.to_lowercase();
    if hay.contains("2160p") || hay.contains("4k") {
        0
    } else if hay.contains("1080p") {
        1
    } else if hay.contains("720p") {
        2
    } else if hay.contains("480p") {
        3
    } else {
        4
    }
}

/// Best-effort quality tag from the resolved URL ("1080p", "4K", ...).
fn guess_quality(url: &str) -> Option<String> {
    let hay = url.to_lowercase();
    for q in ["2160p", "1080p", "720p", "480p", "360p"] {
        if hay.contains(q) {
            return Some(q.to_string());
        }
    }
    if hay.contains("4k") {
        return Some("4K".into());
    }
    if hay.contains("8k") {
        return Some("8K".into());
    }
    None
}
