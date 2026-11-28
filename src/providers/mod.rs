pub mod cinemeta;
pub mod native_scraper;
pub mod remote_sync;
pub mod stremio;

use crate::types::{Meta, ProvidersConfig, StreamCandidate};
use anyhow::Result;
use futures::stream::{FuturesUnordered, StreamExt};
use std::sync::Arc;
use tokio::sync::mpsc;

/// Shared provider context built once at startup.
pub struct ProviderContext {
    pub client: reqwest::Client,
    pub cinemeta: cinemeta::Cinemeta,
    pub stremio: stremio::StremioClient,
    pub scraper: native_scraper::NativeScraper,
}

impl ProviderContext {
    pub fn new(client: reqwest::Client, cfg: &ProvidersConfig) -> Self {
        Self {
            cinemeta: cinemeta::Cinemeta::new(client.clone(), cfg.cinemeta_base.clone()),
            stremio: stremio::StremioClient::new(client.clone()),
            scraper: native_scraper::NativeScraper::new(client.clone()),
            client,
        }
    }
}

/// Events emitted by the stream-racing engine as results arrive.
#[derive(Debug)]
pub enum StreamEvent {
    /// A new candidate found (progressive UI update).
    Found(StreamCandidate),
    /// A provider finished (ok or failed); `remaining` sources still racing.
    ProviderDone { provider: String, remaining: usize },
    /// All providers finished.
    Finished { total: usize },
}

/// Race every configured stream source concurrently. Streams are yielded as
/// soon as each provider responds — slow/dead providers never block results.
///
/// `meta` must have `imdb_id` populated (resolved via cinemeta beforehand).
/// `season`/`episode` are `Some` for series episodes.
pub async fn race_streams(
    ctx: Arc<ProviderContext>,
    cfg: Arc<ProvidersConfig>,
    meta: Arc<Meta>,
    season: Option<u32>,
    episode: Option<u32>,
    tx: mpsc::UnboundedSender<StreamEvent>,
) {
    let query = stremio::query_for(&meta, season, episode);
    let scrape_q = native_scraper::ScrapeQuery {
        query: meta.name.clone(),
        imdb: meta.imdb_id.clone().or(Some(meta.id.clone())),
        tmdb: meta.moviedb_id.map(|t| t.to_string()),
        year: meta.year.clone(),
        kind: query.kind.clone(),
        id: meta.id.clone(),
        season,
        episode,
    };

    type BoxFut = std::pin::Pin<
        Box<dyn std::future::Future<Output = (String, Vec<StreamCandidate>)> + Send>,
    >;
    let mut set: FuturesUnordered<BoxFut> = FuturesUnordered::new();
    let mut providers_running = 0usize;

    // 1. Stremio addons — one racing task per addon for progressive results.
    for addon in cfg.stremio_addons.iter() {
        let client = ctx.client.clone();
        let addon = addon.clone();
        let q = query.clone();
        set.push(Box::pin(async move {
            let s = stremio::StremioClient::new(client);
            let v = s.query_addon(&addon, &q).await;
            (format!("stremio:{}", host_of(&addon)), v)
        }));
        providers_running += 1;
    }

    // 2. Native scrapers (one task per rule).
    for rule in cfg.scrapers.iter().filter(|r| r.enabled) {
        let scraper_client = ctx.client.clone();
        let rule = rule.clone();
        let q = scrape_q.clone();
        set.push(Box::pin(async move {
            let s = native_scraper::NativeScraper::new(scraper_client);
            let v = s.run(&rule, &q).await;
            (format!("native:{}", rule.name), v)
        }));
        providers_running += 1;
    }

    let mut total = 0usize;
    while let Some((provider, streams)) = set.next().await {
        providers_running = providers_running.saturating_sub(1);
        for s in streams {
            total += 1;
            let _ = tx.send(StreamEvent::Found(s));
        }
        let _ = tx.send(StreamEvent::ProviderDone {
            provider,
            remaining: providers_running,
        });
    }
    let _ = tx.send(StreamEvent::Finished { total });
}

fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("addon")
        .to_string()
}

/// Search wrapper: cinemeta movies+series in parallel, then relevance-sort
/// so titles matching the query rank above Cinemeta's raw ordering.
pub async fn search(ctx: &ProviderContext, query: &str) -> Result<Vec<Meta>> {
    let mut metas = cinemeta::search_all(&ctx.cinemeta, query, 10).await?;
    let q = query.trim().to_lowercase();
    metas.sort_by_cached_key(|m| relevance(&m.name.to_lowercase(), &q));
    Ok(metas)
}

/// Lower score = better match. Exact/prefix/substring matches first.
fn relevance(name: &str, q: &str) -> u8 {
    if q.is_empty() {
        return 9;
    }
    if name == q {
        0
    } else if name.starts_with(q) {
        1
    } else if name.contains(q) {
        2
    } else if q.split_whitespace().all(|w| name.contains(w)) {
        3
    } else {
        9
    }
}
