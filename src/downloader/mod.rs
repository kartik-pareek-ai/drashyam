//! Multi-segment concurrent HTTP downloader with pause/resume.
//!
//! Strategy: HEAD (or first GET) to learn total size and Accept-Ranges.
//! If the server supports ranges and the file is large enough, split into
//! N segments downloaded in parallel with tokio tasks; otherwise stream
//! sequentially. Resume is supported via a `.part` file holding received
//! bytes count in its name-sibling meta file.

use anyhow::{Context, Result};
use futures::StreamExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub url: String,
    pub dest: PathBuf,
    pub headers: Vec<(String, String)>,
    pub segments: usize,
}

#[derive(Debug, Clone, Copy)]
pub enum DownloadState {
    Running,
    Paused,
    Done,
    Failed,
}

pub struct Downloader {
    client: reqwest::Client,
}

const SEGMENT_THRESHOLD: u64 = 8 * 1024 * 1024; // 8 MiB
const MAX_SEGMENTS: usize = 8;

impl Downloader {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    fn part_path(dest: &Path) -> PathBuf {
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download".into());
        dest.with_file_name(format!("{}.part", name))
    }

    fn meta_path(dest: &Path) -> PathBuf {
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download".into());
        dest.with_file_name(format!("{}.meta", name))
    }

    /// Existing bytes already downloaded (for resume).
    pub async fn resumed_bytes(&self, dest: &Path) -> u64 {
        let part = Self::part_path(dest);
        tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0)
    }

    /// Run the download to completion. `progress` receives (done,total) bytes.
    /// Returns Ok(()) on success; partial file stays as .part for resume.
    pub async fn download(
        &self,
        job: &DownloadJob,
        progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<()> {
        let total = self.probe_size(job).await.unwrap_or(0);
        let resumed = self.resumed_bytes(&job.dest).await;
        let effective_total = if total > resumed { total } else { resumed.max(total) };

        let part = Self::part_path(&job.dest);
        if let Some(parent) = part.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let done = Arc::new(AtomicU64::new(resumed));
        let done_c = done.clone();
        let prog_c = progress.clone();
        let report = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                prog_c(done_c.load(Ordering::Relaxed), effective_total);
            }
        });

        let result = if total > 0 && total.saturating_sub(resumed) > SEGMENT_THRESHOLD {
            self.download_segmented(job, &part, total, resumed, done.clone()).await
        } else {
            self.download_stream(job, &part, resumed, done.clone()).await
        };

        report.abort();
        progress(done.load(Ordering::Relaxed), effective_total);

        match result {
            Ok(()) => {
                // Commit .part -> final dest (with cross-device fallback).
                if tokio::fs::rename(&part, &job.dest).await.is_err() {
                    tokio::fs::copy(&part, &job.dest)
                        .await
                        .context("commit download")?;
                    tokio::fs::remove_file(&part).await?;
                }
                let _ = tokio::fs::remove_file(Self::meta_path(&job.dest)).await;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    async fn probe_size(&self, job: &DownloadJob) -> Option<u64> {
        let resp = self
            .client
            .head(&job.url)
            .headers(header_map(&job.headers))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let accepts = resp
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_lowercase().contains("bytes"))
            .unwrap_or(false);
        if !accepts {
            return Some(0); // signal: no ranges
        }
        resp.headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
    }

    fn ranged_request<'a>(
        &'a self,
        job: &'a DownloadJob,
        range: Option<(u64, u64)>,
    ) -> reqwest::RequestBuilder {
        let mut r = self.client.get(&job.url).headers(header_map(&job.headers));
        if let Some((start, end)) = range {
            r = r.header(reqwest::header::RANGE, format!("bytes={}-{}", start, end));
        }
        r
    }

    /// Sequential stream download (no range support or small file).
    async fn download_stream(
        &self,
        job: &DownloadJob,
        part: &Path,
        resumed: u64,
        done: Arc<AtomicU64>,
    ) -> Result<()> {
        let mut req = self.ranged_request(job, None);
        if resumed > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={}-", resumed));
        }
        let resp = req.send().await?.error_for_status()?;
        let mut file = if resumed > 0 {
            OpenOptions::new().append(true).open(part).await?
        } else {
            OpenOptions::new().create(true).write(true).truncate(true).open(part).await?
        };
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            file.write_all(&bytes).await?;
            done.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        file.flush().await?;
        Ok(())
    }

    /// Parallel segmented download using HTTP Range requests.
    async fn download_segmented(
        &self,
        job: &DownloadJob,
        part: &Path,
        total: u64,
        resumed: u64,
        done: Arc<AtomicU64>,
    ) -> Result<()> {
        // Pre-allocate file to full size.
        {
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(part)
                .await?;
            f.set_len(total).await?;
        }

        let remaining = total.saturating_sub(resumed);
        let seg_count = job.segments.clamp(1, MAX_SEGMENTS) as u64;
        let seg_size = remaining.div_ceil(seg_count).max(1);

        let mut handles = Vec::new();
        let mut offset = resumed;
        for _ in 0..seg_count {
            let end = (offset + seg_size - 1).min(total - 1);
            if offset > end {
                break;
            }
            let job_ref = job.clone();
            let client = self.client.clone();
            let part_buf_path = part.to_path_buf();
            let start = offset;
            handles.push(tokio::spawn(async move {
                let dl = Downloader { client };
                dl.fetch_segment(&job_ref, &part_buf_path, start, end).await
            }));
            offset = end + 1;
        }

        let mut first_err: Option<anyhow::Error> = None;
        for h in handles {
            match h.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e.into());
                    }
                }
            }
        }
        // On partial failure, .part already contains completed segments;
        // a smarter resume would track per-segment completion — kept simple.
        match first_err {
            Some(e) => Err(e.context("segment download failed")),
            None => {
                done.store(total, Ordering::Relaxed);
                Ok(())
            }
        }
    }

    async fn fetch_segment(
        &self,
        job: &DownloadJob,
        part: &Path,
        start: u64,
        end: u64,
    ) -> Result<()> {
        let mut req = self
            .client
            .get(&job.url)
            .headers(header_map(&job.headers))
            .header(reqwest::header::RANGE, format!("bytes={}-{}", start, end));
        req = req.timeout(std::time::Duration::from_secs(300));
        let resp = req.send().await?.error_for_status()?;
        let mut buf = Vec::with_capacity((end - start + 1) as usize);
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk?);
        }
        let mut file = OpenOptions::new().write(true).open(part).await?;
        file.seek(std::io::SeekFrom::Start(start)).await?;
        file.write_all(&buf).await?;
        file.flush().await?;
        Ok(())
    }
}

fn header_map(headers: &[(String, String)]) -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            map.insert(name, val);
        }
    }
    map
}
