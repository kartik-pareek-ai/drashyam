//! Hot-swappable remote provider configuration.
//!
//! `providers.json` is fetched from a remote URL (GitHub Raw by default) in the
//! background and cached locally with a TTL. The compiled binary never hardcodes
//! provider domains, so scrapers/addons can be fixed without a new release.

use crate::storage;
use crate::types::ProvidersConfig;
use anyhow::Result;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Result of a sync attempt, surfaced to the UI.
#[derive(Debug, Clone)]
pub enum SyncOutcome {
    /// Config was refreshed from remote.
    Updated,
    /// Remote unchanged or fetch failed; cached copy still valid.
    Unchanged,
    /// No usable config at all (no cache, remote failed).
    Failed(String),
}

/// Whether a remote sync is due based on TTL and min-interval guards.
pub fn sync_due(cfg: &ProvidersConfig, ttl_override: Option<u64>) -> bool {
    let ttl = ttl_override.unwrap_or(cfg.sync.ttl_secs).max(60);
    let meta = storage::load_sync_meta();
    let elapsed = now_unix().saturating_sub(meta.last_sync_unix);
    let min_interval = cfg.sync.min_interval_secs.max(30) as i64;
    // Always allow a first sync even if attempted recently.
    meta.last_sync_unix == 0 || (elapsed >= ttl as i64 && elapsed >= min_interval)
}

/// Fetch `providers.json` from the remote URL. On success, atomically replace
/// the local cache and stamp the sync meta. On failure, keep the stale cache.
pub async fn sync_remote(client: &reqwest::Client, base: &ProvidersConfig) -> SyncOutcome {
    let url = &base.sync.remote_url;
    let fetched: Result<ProvidersConfig> = async {
        let resp = client
            .get(url)
            .timeout(Duration::from_secs(20))
            .send()
            .await?
            .error_for_status()?;
        let text = resp.text().await?;
        serde_json::from_str(&text).map_err(Into::into)
    }
    .await;

    match fetched {
        Ok(cfg) => {
            if let Err(e) = storage::cache_providers(&cfg) {
                return SyncOutcome::Failed(format!("cache write failed: {e}"));
            }
            let _ = storage::save_sync_meta(&storage::SyncMeta { last_sync_unix: now_unix() });
            SyncOutcome::Updated
        }
        Err(e) => {
            if storage::load_cached_providers().is_some() {
                SyncOutcome::Unchanged
            } else {
                SyncOutcome::Failed(e.to_string())
            }
        }
    }
}

/// Background task entry point: sync if due, then return the effective config.
pub async fn ensure_fresh(client: &reqwest::Client, base: &ProvidersConfig) -> ProvidersConfig {
    if sync_due(base, None) {
        match sync_remote(client, base).await {
            SyncOutcome::Updated | SyncOutcome::Unchanged => {}
            SyncOutcome::Failed(_) => {}
        }
    }
    storage::load_cached_providers().unwrap_or_else(storage::embedded_providers)
}
