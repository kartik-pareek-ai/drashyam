//! Localhost streaming proxy — injects auth headers upstream and rewrites
//! HLS/DASH manifests so every segment/playlist request flows back through
//! the proxy. Needed for players that cannot express arbitrary headers
//! (VLC has no generic `--http-header` flag) and for manifests whose
//! representations live on hosts that need scoped headers.
//!
//! Adapted from MovieBox-Tui's `proxy.rs` sidecar, but run in-process:
//! drashyam is already a tokio app, so a `TcpListener` on 127.0.0.1:0 is
//! enough — no self-respawn, no PORT handshake. The proxy is ephemeral:
//! a watchdog retires it after a few minutes with no active connections.

use anyhow::Result;
use futures::StreamExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const MAX_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_MANIFEST_BYTES: usize = 10 * 1024 * 1024;
const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(15);
const WATCHDOG_IDLE: Duration = Duration::from_secs(300);

/// Running proxy instance. Dropping the handle aborts the listener task.
pub struct ProxyHandle {
    pub port: u16,
    task: JoinHandle<()>,
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct ProxyContext {
    client: reqwest::Client,
    /// Headers injected on upstream requests to the original target host.
    auth_headers: Vec<(String, String)>,
    /// host[:port] of the original stream URL — the only host that receives
    /// the full auth header set (referer/origin/cookie stay scoped).
    target_host: Option<String>,
    port: u16,
    active: AtomicUsize,
    last_activity: Mutex<Instant>,
}

/// Bind a localhost proxy for `target_url`. `headers` are the stream's auth
/// headers (Referer/Origin/Cookie/...). Returns the port + a keep-alive
/// handle; `local_url` converts any upstream URL into a proxy URL.
pub async fn start(target_url: &str, headers: &HashMap<String, String>) -> Option<ProxyHandle> {
    let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let port = listener.local_addr().ok()?.port();

    let auth_headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let ctx = Arc::new(ProxyContext {
        client: reqwest::Client::builder()
            .user_agent("drashyam-proxy")
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default(),
        auth_headers,
        target_host: host_authority(target_url),
        port,
        active: AtomicUsize::new(0),
        last_activity: Mutex::new(Instant::now()),
    });

    let task = tokio::spawn(run_listener(listener, ctx));
    Some(ProxyHandle { port, task })
}

/// Rewrite an upstream http(s) URL to go through the proxy.
pub fn local_url(handle: &ProxyHandle, upstream: &str) -> Option<String> {
    let rest = upstream
        .strip_prefix("https://")
        .map(|r| format!("https/{r}"))
        .or_else(|| upstream.strip_prefix("http://").map(|r| format!("http/{r}")));
    rest.map(|r| format!("http://127.0.0.1:{}/{r}", handle.port))
}

/// Convenience: start a proxy and return the local URL for `target_url`.
pub async fn proxied_url(target_url: &str, headers: &HashMap<String, String>) -> Option<(ProxyHandle, String)> {
    let handle = start(target_url, headers).await?;
    let local = local_url(&handle, target_url)?;
    Some((handle, local))
}

async fn run_listener(listener: TcpListener, ctx: Arc<ProxyContext>) {
    loop {
        let accept = tokio::time::timeout(WATCHDOG_INTERVAL, listener.accept()).await;
        match accept {
            Ok(Ok((stream, _))) => {
                let _ = stream.set_nodelay(true);
                let c = ctx.clone();
                c.active.fetch_add(1, Ordering::Relaxed);
                *c.last_activity.lock().await = Instant::now();
                tokio::spawn(async move {
                    let _ = handle_connection(stream, &c).await;
                    c.active.fetch_sub(1, Ordering::Relaxed);
                    *c.last_activity.lock().await = Instant::now();
                });
            }
            Ok(Err(_)) => continue,
            Err(_) => {
                // Watchdog tick: retire after idle period with no connections.
                let idle = ctx.last_activity.lock().await.elapsed();
                if ctx.active.load(Ordering::Relaxed) == 0 && idle > WATCHDOG_IDLE {
                    return;
                }
            }
        }
    }
}

fn host_authority(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split('/').next()?;
    (!authority.is_empty()).then(|| authority.to_string())
}

async fn handle_connection(
    stream: TcpStream,
    ctx: &ProxyContext,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (reader, writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut writer = tokio::io::BufWriter::with_capacity(128 * 1024, writer);

    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).await? == 0 {
            return Ok(());
        }
        if request_line.len() > MAX_LINE_BYTES {
            return Ok(());
        }
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_string();
        let path_and_query = parts.next().unwrap_or("/").to_string();

        let mut range_header: Option<String> = None;
        let mut client_close = false;
        let mut count = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await? == 0 {
                break;
            }
            let t = line.trim();
            if t.is_empty() {
                break;
            }
            count += 1;
            if count > MAX_HEADERS || line.len() > MAX_LINE_BYTES {
                break;
            }
            if let Some((name, val)) = t.split_once(':') {
                let name = name.trim();
                if name.eq_ignore_ascii_case("range") {
                    range_header = Some(val.trim().to_string());
                } else if name.eq_ignore_ascii_case("connection")
                    && val.trim().eq_ignore_ascii_case("close")
                {
                    client_close = true;
                }
            }
        }

        let Some(target_url) = extract_target_url(&path_and_query) else {
            writer
                .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            writer.flush().await?;
            return Ok(());
        };

        // Build upstream request. Full auth headers only go to the original
        // target host; other hosts (subtitle CDNs, foreign segment CDNs) get
        // at most UA/referer so cookies never leak cross-origin.
        let is_sub = path_and_query.starts_with("/sub/");
        let upstream_host = host_authority(&target_url);
        let inject_full = !is_sub && upstream_host.is_some() && upstream_host == ctx.target_host;

        let mut req = if method == "HEAD" {
            ctx.client.head(&target_url)
        } else {
            ctx.client.get(&target_url)
        };
        for (name, val) in &ctx.auth_headers {
            let lname = name.to_lowercase();
            let allowed = inject_full
                || lname == "user-agent"
                || lname == "referer"
                || lname == "referrer";
            if allowed {
                req = req.header(name.as_str(), val.as_str());
            }
        }
        if let Some(range) = range_header {
            req = req.header(reqwest::header::RANGE, range);
        }

        let upstream = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                let body = format!("drashyam proxy: upstream error: {e}");
                writer
                    .write_all(
                        format!(
                            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await?;
                writer.flush().await?;
                return Ok(());
            }
        };

        let status = upstream.status();
        let content_type = upstream
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let is_manifest = is_manifest_url(&target_url)
            || content_type.contains("mpegurl")
            || content_type.contains("dash+xml");

        if method != "HEAD" && status.is_success() && is_manifest {
            // Manifests are always buffered + rewritten; upstream is consumed.
            let bytes = upstream.bytes().await.unwrap_or_default();
            if bytes.is_empty() || bytes.len() > MAX_MANIFEST_BYTES {
                let body = "drashyam proxy: manifest unavailable or too large";
                writer
                    .write_all(
                        format!(
                            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n{}\r\n{body}",
                            body.len(),
                            conn_header(true)
                        )
                        .as_bytes(),
                    )
                    .await?;
                writer.flush().await?;
                return Ok(());
            }
            let hls = is_hls_manifest(&target_url, &content_type, &bytes);
            let body_text = String::from_utf8_lossy(&bytes);
            let rewritten = if hls {
                rewrite_m3u8(&body_text, &target_url, ctx.port)
            } else {
                rewrite_mpd(&body_text, ctx.port)
            };
            let body = rewritten.as_bytes();
            let out_ct = if hls {
                "application/vnd.apple.mpegurl"
            } else {
                "application/dash+xml"
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {out_ct}\r\nContent-Length: {}\r\n{}\r\n",
                body.len(),
                conn_header(client_close)
            );
            writer.write_all(hdr.as_bytes()).await?;
            writer.write_all(body).await?;
            writer.flush().await?;
            if client_close {
                return Ok(());
            }
            continue;
        }

        // Non-manifest (or HEAD): pass through status + selected headers,
        // then stream the body. Keep-alive only when Content-Length is known.
        let content_length = upstream
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok());
        let mut hdr = format!(
            "HTTP/1.1 {} {}\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("OK")
        );
        for (name, value) in upstream.headers() {
            let n = name.as_str();
            if matches!(
                n,
                "content-type" | "content-length" | "content-range" | "accept-ranges"
            ) {
                if let Ok(v) = value.to_str() {
                    hdr.push_str(&format!("{n}: {v}\r\n"));
                }
            }
        }
        hdr.push_str("Access-Control-Allow-Origin: *\r\n");
        let keep_alive = !client_close && content_length.is_some() && method != "HEAD";
        hdr.push_str(if keep_alive {
            "Connection: keep-alive\r\n\r\n"
        } else {
            "Connection: close\r\n\r\n"
        });
        writer.write_all(hdr.as_bytes()).await?;
        writer.flush().await?;

        if method == "HEAD" {
            if !keep_alive {
                return Ok(());
            }
            continue;
        }

        let mut stream = upstream.bytes_stream();
        loop {
            match tokio::time::timeout(CHUNK_IDLE_TIMEOUT, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    writer.write_all(&chunk).await?;
                    writer.flush().await?;
                }
                Ok(Some(Err(e))) => return Err(Box::new(e)),
                Ok(None) => break,
                Err(_) => break,
            }
        }
        writer.flush().await?;
        if !keep_alive {
            return Ok(());
        }
    }
}

fn conn_header(client_close: bool) -> &'static str {
    if client_close {
        "Connection: close\r\n"
    } else {
        "Connection: keep-alive\r\n"
    }
}

/// Decode `/https/host/path?query`, `/http/...` and `/sub/<pct-encoded>`
/// proxy paths back into absolute upstream URLs.
fn extract_target_url(path_and_query: &str) -> Option<String> {
    let raw = path_and_query.strip_prefix('/')?;
    if let Some(rest) = raw.strip_prefix("sub/") {
        let decoded = percent_decode(rest)?;
        return (decoded.starts_with("http://") || decoded.starts_with("https://"))
            .then_some(decoded);
    }
    if let Some(rest) = raw.strip_prefix("https/") {
        return Some(format!("https://{rest}"));
    }
    if let Some(rest) = raw.strip_prefix("http/") {
        return Some(format!("http://{rest}"));
    }
    None
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn is_manifest_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd") || path.contains("/manifest")
}

fn is_hls_manifest(_url: &str, content_type: &str, body: &[u8]) -> bool {
    content_type.contains("mpegurl")
        || body.starts_with(b"#EXTM3U")
        || body.windows(7).any(|w| w == b"#EXTM3U")
}

/// Resolve `uri` (absolute, protocol-relative, or relative) against the
/// manifest URL, then wrap it as a proxy URL. Returns None for non-http(s).
fn wrap_uri(manifest_url: &str, uri: &str, port: u16) -> Option<String> {
    let uri = uri.trim();
    if uri.is_empty() || uri.starts_with('#') || uri.starts_with("data:") {
        return None;
    }
    let base = reqwest::Url::parse(manifest_url).ok()?;
    let abs = base.join(uri).ok()?;
    let scheme = abs.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = abs.host_str()?;
    let port_part = abs.port().map(|p| format!(":{p}")).unwrap_or_default();
    let mut out = format!("http://127.0.0.1:{port}/{scheme}/{host}{port_part}{}", abs.path());
    if let Some(q) = abs.query() {
        out.push('?');
        out.push_str(q);
    }
    Some(out)
}

/// Rewrite every media/crypto URI in an HLS playlist through the proxy.
fn rewrite_m3u8(body: &str, manifest_url: &str, port: u16) -> String {
    let mut out = String::with_capacity(body.len() + 256);
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed.starts_with('#') {
            // Attributes like URI="..." inside EXT-X-KEY / EXT-X-MAP / EXT-X-MEDIA.
            if trimmed.contains("URI=\"") {
                let mut rebuilt = String::with_capacity(trimmed.len() + 64);
                let mut rest = trimmed;
                while let Some(pos) = rest.find("URI=\"") {
                    rebuilt.push_str(&rest[..pos + 5]);
                    let after = &rest[pos + 5..];
                    let end = after.find('"').unwrap_or(after.len());
                    let uri = &after[..end];
                    if let Some(w) = wrap_uri(manifest_url, uri, port) {
                        rebuilt.push_str(&w);
                    } else {
                        rebuilt.push_str(uri);
                    }
                    rest = &after[end..];
                }
                rebuilt.push_str(rest);
                out.push_str(&rebuilt);
            } else {
                out.push_str(trimmed);
            }
        } else if !trimmed.trim().is_empty() {
            match wrap_uri(manifest_url, trimmed.trim(), port) {
                Some(w) => out.push_str(&w),
                None => out.push_str(trimmed.trim()),
            }
        } else {
            out.push_str(trimmed);
        }
        out.push('\n');
    }
    out
}

/// Rewrite absolute http(s) URLs inside a DASH MPD through the proxy.
fn rewrite_mpd(body: &str, port: u16) -> String {
    let mut out = String::with_capacity(body.len() + 256);
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'h'
            && (body[i..].starts_with("http://") || body[i..].starts_with("https://"))
        {
            let start = i;
            let mut end = i;
            while end < bytes.len() {
                let c = bytes[end];
                if c == b'"' || c == b'\'' || c == b'<' || c == b'>' || c.is_ascii_whitespace() {
                    break;
                }
                end += 1;
            }
            let url = &body[start..end];
            match wrap_mpd_url(url, port) {
                Some(w) => out.push_str(&w),
                None => out.push_str(url),
            }
            i = end;
        } else {
            // Copy one UTF-8 char safely.
            let ch_len = utf8_len(bytes[i]);
            out.push_str(&body[i..(i + ch_len).min(body.len())]);
            i += ch_len;
        }
    }
    out
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b < 0xE0 {
        2
    } else if b < 0xF0 {
        3
    } else {
        4
    }
}

fn wrap_mpd_url(url: &str, port: u16) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .map(|r| format!("https/{r}"))
        .or_else(|| url.strip_prefix("http://").map(|r| format!("http/{r}")))?;
    Some(format!("http://127.0.0.1:{port}/{rest}"))
}

/// True when the URL looks like a DASH manifest (.mpd / dash path).
pub fn is_dash_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_lowercase();
    path.ends_with(".mpd") || path.contains("/dash/") || path.contains("manifest.mpd")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_target_url() {
        assert_eq!(
            extract_target_url("/https/cdn.example.com/dash/index.mpd?x=1").as_deref(),
            Some("https://cdn.example.com/dash/index.mpd?x=1")
        );
        assert_eq!(
            extract_target_url("/http/example.com/v.mp4").as_deref(),
            Some("http://example.com/v.mp4")
        );
        assert_eq!(
            extract_target_url("/sub/https%3A%2F%2Fex.com%2Fs.srt").as_deref(),
            Some("https://ex.com/s.srt")
        );
        assert_eq!(extract_target_url("/nope"), None);
    }

    #[test]
    fn test_wrap_uri_relative() {
        let m = "https://cdn.example.com/hls/index.m3u8?token=abc";
        let w = wrap_uri(m, "seg1.ts", 8080).unwrap();
        assert_eq!(w, "http://127.0.0.1:8080/https/cdn.example.com/hls/seg1.ts");
        let w2 = wrap_uri(m, "../key.key", 8080).unwrap();
        assert_eq!(w2, "http://127.0.0.1:8080/https/cdn.example.com/key.key");
        assert!(wrap_uri(m, "data:text/plain,x", 8080).is_none());
    }

    #[test]
    fn test_rewrite_m3u8() {
        let body = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4,\nseg_001.ts\nhttps://other.cdn/x.ts\n";
        let out = rewrite_m3u8(body, "https://a.com/live/index.m3u8", 9999);
        assert!(out.contains("http://127.0.0.1:9999/https/a.com/live/key.bin"));
        assert!(out.contains("http://127.0.0.1:9999/https/a.com/live/seg_001.ts"));
        assert!(out.contains("http://127.0.0.1:9999/https/other.cdn/x.ts"));
        assert!(out.contains("#EXTM3U"));
    }

    /// Live smoke test against a public HLS stream — run explicitly with
    /// `cargo test live_proxy -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_proxy_fetches_hls() {
        let upstream = "https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8";
        let headers = HashMap::new();
        let (handle, local) = proxied_url(upstream, &headers).await.expect("proxy start");
        let resp = reqwest::get(&local).await.expect("playlist fetch");
        assert!(resp.status().is_success());
        let body = resp.text().await.unwrap();
        assert!(body.contains("#EXTM3U"));
        // Every variant URI must have been rewritten through the proxy.
        let variant = body
            .lines()
            .find(|l| l.contains("127.0.0.1") && l.contains(".m3u8"))
            .expect("rewritten variant line")
            .to_string();
        // Nested playlist must also come back rewritten (media segments).
        let resp2 = reqwest::get(&variant).await.expect("variant fetch");
        assert!(resp2.status().is_success());
        let body2 = resp2.text().await.unwrap();
        let seg = body2
            .lines()
            .find(|l| l.contains("127.0.0.1") && !l.starts_with('#'))
            .expect("segment line");
        let seg_resp = reqwest::get(seg).await.expect("segment fetch");
        assert!(seg_resp.status().is_success());
        drop(handle);
    }

    #[test]
    fn test_rewrite_mpd() {
        let body = r#"<MPD><Period><AdaptationSet><Representation><BaseURL>https://cdn.example.com/v/</BaseURL><SegmentTemplate media="https://cdn.example.com/v/$Number$.m4s"/></Representation></AdaptationSet></Period></MPD>"#;
        let out = rewrite_mpd(body, 7777);
        assert!(out.contains("http://127.0.0.1:7777/https/cdn.example.com/v/"));
        assert!(out.contains("http://127.0.0.1:7777/https/cdn.example.com/v/$Number$.m4s"));
    }
}
