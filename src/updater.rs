//! In-app self-updater: checks GitHub Releases for a newer drashyam binary.

use anyhow::Result;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub latest: String,
    pub download_url: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    assets: Option<Vec<GhAsset>>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Check latest release for `owner/repo`. Returns None if up-to-date or on error.
pub async fn check_update(client: &reqwest::Client, repo: &str, current: &str) -> Option<UpdateInfo> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let resp = client
        .get(&url)
        .header("User-Agent", "drashyam")
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let rel: GhRelease = resp.json().await.ok()?;
    let latest = rel.tag_name.trim_start_matches('v').to_string();
    if latest == current.trim_start_matches('v') {
        return None;
    }

    // Pick the asset matching this platform, if any.
    let asset = rel.assets.as_ref().and_then(|assets| {
        let target = target_asset_name();
        assets
            .iter()
            .find(|a| a.name == target)
            .or_else(|| assets.iter().find(|a| a.name.contains(&target_asset_key())))
            .map(|a| a.browser_download_url.clone())
    });

    Some(UpdateInfo {
        latest,
        download_url: asset.or(rel.html_url),
        notes: rel.body.map(|b| b.chars().take(400).collect()),
    })
}

fn target_asset_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn target_asset_name() -> String {
    let os = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => other,
    };
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    format!("drashyam-{}-{}.{}", os, arch, ext)
}

/// Download a release asset to `dest`.
pub async fn download_release_asset(
    client: &reqwest::Client,
    url: &str,
    dest: &std::path::Path,
) -> Result<()> {
    let resp = client.get(url).send().await?.error_for_status()?;
    let bytes = resp.bytes().await?;
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(dest, bytes)?;
    Ok(())
}
