pub mod adapt;
pub mod client;
pub mod crypto;
pub mod models;
pub mod session;
pub mod title;

pub const STREAM_REFERER: &str = "https://sportslive.wine";

use client::{MovieBoxClient, ScraperError};
use models::{CatalogItem, ProviderError, Release};
use serde_json::{Value, json};

impl From<ScraperError> for ProviderError {
    fn from(err: ScraperError) -> Self {
        match err {
            ScraperError::Reqwest(e) => ProviderError::Network(e.to_string()),
            ScraperError::ApiStatus(429) => ProviderError::RateLimited(None),
            ScraperError::ApiStatus(404) => ProviderError::NotFound,
            ScraperError::ApiStatus(s) => ProviderError::Unavailable(format!("HTTP status {s}")),
            ScraperError::HostsExhausted => {
                ProviderError::Unavailable("All hosts exhausted".to_string())
            }
            ScraperError::Json(e) => ProviderError::Parsing(e.to_string()),
            ScraperError::MissingToken => ProviderError::Unavailable("Missing token".to_string()),
        }
    }
}

pub const PLACEHOLDER_ONLY_MESSAGE: &str =
    "MovieBox is serving a placeholder clip instead of this title";

fn placeholder_stream_count(payload: &Value) -> usize {
    payload
        .get("data")
        .unwrap_or(payload)
        .get("streams")
        .and_then(Value::as_array)
        .map_or(0, |streams| {
            streams
                .iter()
                .filter_map(|stream| stream.get("url").and_then(Value::as_str))
                .filter(|url| adapt::is_deprecation_notice_url(url))
                .count()
        })
}

fn empty_streams_error(
    placeholders: usize,
    play_info_error: Option<ScraperError>,
) -> ProviderError {
    if placeholders > 0 {
        ProviderError::Unavailable(PLACEHOLDER_ONLY_MESSAGE.to_string())
    } else if let Some(error) = play_info_error {
        ProviderError::from(error)
    } else {
        ProviderError::Unavailable("No stream sources available".to_string())
    }
}

fn episode_resource_path(subject_id: &str, season: usize, episode: usize) -> String {
    format!(
        "/wefeed-mobile-bff/subject-api/resource/v2?subjectId={subject_id}&page=1&perPage=20&all=0&startPosition=1&endPosition=1&pagerMode=2&resolution=0&se={season}&epFrom={episode}&epTo={episode}&isVip=true"
    )
}

pub fn resource_page_path(
    subject_id: &str,
    season: usize,
    episode: usize,
    resolution: u32,
    page: usize,
) -> String {
    let res_param = if resolution == 0 {
        String::new()
    } else {
        format!("&resolution={}", resolution)
    };

    if season == 0 && episode == 0 {
        format!(
            "/wefeed-mobile-bff/subject-api/resource?subjectId={}&page={}&perPage=20{}",
            subject_id, page, res_param
        )
    } else {
        format!(
            "/wefeed-mobile-bff/subject-api/resource?subjectId={}&se={}&ep={}&page={}&perPage=20{}",
            subject_id, season, episode, page, res_param
        )
    }
}

impl MovieBoxClient {
    pub async fn get_resource_position(
        &self,
        subject_id: &str,
        resource_id: &str,
        failed_url: &str,
    ) -> Result<Value, ScraperError> {
        self.get(&resource_position_path(subject_id, resource_id, failed_url))
            .await
    }

    pub async fn get_play_info(
        &self,
        subject_id: &str,
        season: usize,
        episode: usize,
    ) -> Result<Value, ScraperError> {
        let path = if season == 0 && episode == 0 {
            format!(
                "/wefeed-mobile-bff/subject-api/play-info/v2?subjectId={}",
                subject_id
            )
        } else {
            format!(
                "/wefeed-mobile-bff/subject-api/play-info/v2?subjectId={}&se={}&ep={}",
                subject_id, season, episode
            )
        };
        self.get(&path).await
    }

    pub async fn search(&self, query: &str, page: usize) -> Result<Value, ScraperError> {
        let payload = json!({
            "keyword": query,
            "page": page,
            "perPage": 15,
            "subjectType": 0
        });
        self.post("/wefeed-mobile-bff/subject-api/search/v2", &payload)
            .await
    }

    pub async fn get_details(&self, subject_id: &str) -> Result<Value, ScraperError> {
        let path = format!(
            "/wefeed-mobile-bff/subject-api/get?subjectId={}",
            subject_id
        );
        let mut details = self.get(&path).await?;

        let stype = details
            .get("subjectType")
            .and_then(|s| s.as_i64())
            .or_else(|| details.get("stype").and_then(|s| s.as_i64()))
            .unwrap_or(1);

        if stype == 2 {
            let season_path = format!(
                "/wefeed-mobile-bff/subject-api/season-info?subjectId={}",
                subject_id
            );
            if let Ok(season_info) = self.get(&season_path).await {
                if let Value::Object(ref mut map) = details {
                    map.insert("seasons".to_string(), season_info);
                }
            }
        }

        Ok(details)
    }

    pub async fn fetch_resource_page(
        &self,
        subject_id: &str,
        season: usize,
        episode: usize,
        resolution: u32,
        page: usize,
    ) -> Result<(Vec<Value>, Value), ScraperError> {
        let path = resource_page_path(subject_id, season, episode, resolution, page);

        let res = self.get(&path).await?;

        let items = res
            .get("list")
            .and_then(|l| l.as_array())
            .cloned()
            .unwrap_or_default();

        let pager = res.get("pager").cloned().unwrap_or_else(|| json!({}));

        Ok((items, pager))
    }

    /// Search MovieBox catalog and return candidate subjects for a title query.
    pub async fn search_subjects(&self, query: &str) -> Result<Vec<CatalogItem>, ScraperError> {
        let json = self.search(query, 1).await?;
        Ok(adapt::moviebox_search_json_to_catalog(&json))
    }

    /// Resolve playable releases for a subject + episode.
    pub async fn episode_streams(
        &self,
        id: &str,
        season: usize,
        episode: usize,
    ) -> Result<Vec<Release>, ProviderError> {
        let resource_path = episode_resource_path(id, season, episode);
        let details_path = format!("/wefeed-mobile-bff/subject-api/get?subjectId={id}");
        let (details_res, play_info_res, resources_res) = tokio::join!(
            self.get(&details_path),
            self.get_play_info(id, season, episode),
            self.get(&resource_path)
        );

        let mut releases = Vec::new();
        let mut seen_urls = std::collections::HashSet::new();
        let mut placeholders = 0;
        let mut play_info_error = None;

        match details_res {
            Ok(json) => {
                for rel in adapt::moviebox_detector_json_to_releases(
                    &json,
                    season,
                    episode,
                    self.user_agent(),
                ) {
                    if let Some(url) = rel.direct_url() {
                        let base = url.split('?').next().unwrap_or(url).to_string();
                        if !base.is_empty() && !seen_urls.insert(base) {
                            continue;
                        }
                    }
                    releases.push(rel);
                }
            }
            Err(error) => log::warn!("moviebox subject details failed: {error}"),
        }

        match play_info_res {
            Ok(json) => {
                placeholders += placeholder_stream_count(&json);
                for rel in adapt::moviebox_play_info_json_to_releases(
                    &json,
                    season,
                    episode,
                    self.user_agent(),
                ) {
                    if let Some(url) = rel.direct_url() {
                        let base = url.split('?').next().unwrap_or(url).to_string();
                        if !base.is_empty() && !seen_urls.insert(base) {
                            continue;
                        }
                    }
                    releases.push(rel);
                }
            }
            Err(error) => {
                log::warn!("moviebox play-info failed: {error}");
                play_info_error = Some(error);
            }
        }

        let items = match resources_res {
            Ok(payload) => payload
                .get("list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Err(error) if releases.is_empty() => {
                log::warn!("moviebox resource listing failed: {error}");
                let page = episode.saturating_sub(1) / 20 + 1;
                self.fetch_resource_page(id, season, episode, 0, page)
                    .await
                    .map_err(ProviderError::from)?
                    .0
            }
            Err(error) => {
                log::warn!("moviebox resource listing failed: {error}");
                Vec::new()
            }
        };
        for item in items {
            let mut rel = adapt::moviebox_resource_item_to_release(&item);
            if (season != 0 || episode != 0)
                && (rel.season != Some(season) || rel.episode != Some(episode))
            {
                continue;
            }
            if rel.mirrors.is_empty() {
                let origin = item
                    .get("resourceLink")
                    .or_else(|| item.get("url"))
                    .and_then(Value::as_str)
                    .filter(|url| adapt::is_deprecation_notice_url(url));
                let (Some(resource_id), Some(origin)) = (rel.resource_id.as_deref(), origin) else {
                    continue;
                };
                placeholders += 1;
                let payload = match self.get_resource_position(id, resource_id, origin).await {
                    Ok(payload) => payload,
                    Err(error) => {
                        log::warn!("moviebox direct file recovery failed: {error}");
                        continue;
                    }
                };
                let Some(recovered) = adapt::moviebox_resource_position_json_to_release(
                    &payload,
                    &rel,
                    self.user_agent(),
                ) else {
                    continue;
                };
                rel = recovered;
            }
            if let Some(url) = rel.direct_url() {
                let base = url.split('?').next().unwrap_or(url).to_string();
                if !base.is_empty() && !seen_urls.insert(base) {
                    continue;
                }
            }
            releases.push(rel);
        }

        if releases.is_empty() {
            log::warn!(
                "moviebox returned no playable files for {id} s{season}e{episode} ({placeholders} placeholder clips)"
            );
            return Err(empty_streams_error(placeholders, play_info_error));
        }

        releases.sort_by(|left, right| {
            right
                .resolution_u64()
                .cmp(&left.resolution_u64())
                .then_with(|| right.size_bytes.cmp(&left.size_bytes))
        });

        Ok(releases)
    }
}

fn resource_position_path(subject_id: &str, resource_id: &str, failed_url: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("subjectId", subject_id)
        .append_pair("resourceId", resource_id)
        .append_pair("failUrl", failed_url)
        .append_pair("failCode", "404")
        .append_pair("resourceNum", "0")
        .append_pair("isVip", "true")
        .finish();
    format!("/wefeed-mobile-bff/subject-api/resource-position/v2?{query}")
}
