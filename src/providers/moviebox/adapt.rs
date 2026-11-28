use super::models::{
    CatalogItem, MediaType, ProviderKind, ProviderMediaId, Release, SourceMirror, SubtitleOption,
    extract_4digit_year,
};
use base64::Engine;
pub fn captions_json_to_options(payload: &serde_json::Value) -> Vec<SubtitleOption> {
    let Some(captions) = payload
        .get("extCaptions")
        .or_else(|| payload.get("data").and_then(|d| d.get("extCaptions")))
        .and_then(|c| c.as_array())
    else {
        return Vec::new();
    };
    let mut seen_urls = std::collections::HashSet::new();
    captions
        .iter()
        .filter_map(|cap| {
            let url = cap.get("url").and_then(|u| u.as_str())?;
            if url.is_empty() || url.contains("aa348f2541d13ffe") {
                return None;
            }
            let size = cap
                .get("size")
                .and_then(|s| {
                    if let Some(n) = s.as_u64() {
                        Some(n)
                    } else if let Some(n) = s.as_i64() {
                        Some(n as u64)
                    } else {
                        s.as_str().and_then(|str_val| str_val.parse::<u64>().ok())
                    }
                })
                .unwrap_or(0);
            if size > 0 && size <= 50 {
                return None;
            }
            let raw_name = cap
                .get("lanName")
                .and_then(|n| n.as_str())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| cap.get("lan").and_then(|l| l.as_str()))
                .unwrap_or("Unknown");
            if raw_name.eq_ignore_ascii_case("in") && (size == 0 || size <= 100) {
                return None;
            }
            if !seen_urls.insert(url.to_string()) {
                return None;
            }
            Some(SubtitleOption {
                name: raw_name.to_string(),
                url: url.to_string(),
            })
        })
        .collect()
}

pub fn moviebox_subject_json_to_catalog_item(s: &serde_json::Value) -> Option<CatalogItem> {
    let id_str = s.get("subjectId").or_else(|| s.get("id")).and_then(|v| {
        if let Some(num) = v.as_i64() {
            Some(num.to_string())
        } else {
            v.as_str().map(|str_val| str_val.to_string())
        }
    })?;

    if id_str.is_empty() {
        return None;
    }

    let title = s
        .get("title")
        .or_else(|| s.get("name"))
        .and_then(|t| t.as_str())
        .unwrap_or("Unknown")
        .to_string();

    let stype = s
        .get("subjectType")
        .or_else(|| s.get("stype"))
        .and_then(|st| st.as_i64())
        .unwrap_or(1);

    let media_type = if stype == 2 {
        MediaType::Series
    } else {
        MediaType::Movie
    };

    let year = s
        .get("releaseDate")
        .or_else(|| s.get("year"))
        .or_else(|| s.get("releaseInfo"))
        .and_then(|y| y.as_str())
        .map(extract_4digit_year)
        .filter(|y| !y.is_empty());

    let poster_url = s
        .get("cover")
        .and_then(|c| c.get("url"))
        .or_else(|| s.get("coverUrl"))
        .or_else(|| s.get("poster"))
        .or_else(|| s.get("pic"))
        .and_then(|u| u.as_str())
        .map(|u| u.to_string());

    let season_count = s
        .get("season")
        .and_then(|sc| sc.as_u64())
        .map(|sc| sc as usize);

    Some(CatalogItem {
        id: ProviderMediaId {
            provider: ProviderKind::MovieBox,
            value: id_str,
        },
        title,
        media_type,
        year,
        poster_url,
        season_count,
    })
}

pub fn moviebox_search_json_to_catalog(payload: &serde_json::Value) -> Vec<CatalogItem> {
    let mut items = Vec::new();
    let subjects = payload
        .get("data")
        .and_then(|d| d.get("results"))
        .or_else(|| payload.get("results"))
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .and_then(|first| first.get("subjects"))
        .and_then(|s| s.as_array());

    let subjects_slice = match subjects {
        Some(s) => s.as_slice(),
        None => {
            if let Some(list) = payload
                .get("data")
                .and_then(|d| d.get("list"))
                .or_else(|| payload.get("list"))
                .and_then(|l| l.as_array())
            {
                list.as_slice()
            } else {
                &[]
            }
        }
    };

    for s in subjects_slice {
        if let Some(item) = moviebox_subject_json_to_catalog_item(s) {
            items.push(item);
        }
    }

    items
}

pub fn moviebox_resource_item_to_release(item: &serde_json::Value) -> Release {
    if let Some(r) = item
        .get("_addon_release")
        .and_then(|val| serde_json::from_value::<Release>(val.clone()).ok())
    {
        return r;
    }

    let filename = item
        .get("fileName")
        .or_else(|| item.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Release")
        .to_string();

    let resolution = item.get("resolution").and_then(|r| {
        if let Some(n) = r.as_u64() {
            Some(format!("{n}p"))
        } else if let Some(n) = r.as_i64() {
            Some(format!("{n}p"))
        } else {
            r.as_str().map(|s| s.to_string())
        }
    });

    let codec = item
        .get("codecName")
        .or_else(|| item.get("codec"))
        .and_then(|c| c.as_str())
        .map(|s| s.to_string());

    let language = item
        .get("language")
        .or_else(|| item.get("lanName"))
        .and_then(|l| l.as_str())
        .map(|s| s.to_string());

    let size_bytes = item.get("size").and_then(|s| {
        if let Some(n) = s.as_u64() {
            Some(n)
        } else if let Some(n) = s.as_i64() {
            Some(n as u64)
        } else if let Some(str_val) = s.as_str() {
            str_val.parse::<u64>().ok()
        } else {
            None
        }
    });

    let season = item.get("se").and_then(|v| {
        if let Some(n) = v.as_u64() {
            Some(n as usize)
        } else if let Some(n) = v.as_i64() {
            Some(n as usize)
        } else {
            v.as_str().and_then(|s| s.parse().ok())
        }
    });

    let episode = item.get("ep").and_then(|v| {
        if let Some(n) = v.as_u64() {
            Some(n as usize)
        } else if let Some(n) = v.as_i64() {
            Some(n as usize)
        } else {
            v.as_str().and_then(|s| s.parse().ok())
        }
    });
    let resource_id = item
        .get("resourceId")
        .or_else(|| item.get("id"))
        .and_then(|v| {
            if let Some(num) = v.as_i64() {
                Some(num.to_string())
            } else if let Some(num) = v.as_u64() {
                Some(num.to_string())
            } else {
                v.as_str().map(|s| s.to_string())
            }
        });

    let mut mirrors = Vec::new();
    let resource_link = item
        .get("resourceLink")
        .or_else(|| item.get("url"))
        .and_then(|l| l.as_str())
        .filter(|s| !s.is_empty())
        .filter(|s| !is_deprecation_notice_url(s));
    if let Some(link) = resource_link {
        let label = item
            .get("uploadBy")
            .or_else(|| item.get("source"))
            .and_then(|u| u.as_str())
            .unwrap_or("Direct")
            .to_string();

        mirrors.push(SourceMirror {
            label,
            resolver_url: link.to_string(),
            headers: vec![],
            direct_file: false,
        });
    }

    Release {
        provider: ProviderKind::MovieBox,
        filename,
        quality: resolution,
        codec,
        language,
        size_bytes,
        season,
        episode,
        mirrors,
        resource_id,
    }
}

pub fn moviebox_resource_position_json_to_release(
    payload: &serde_json::Value,
    original: &Release,
    user_agent: &str,
) -> Option<Release> {
    let resource_id = original.resource_id.as_deref()?;
    let data = payload.get("data").unwrap_or(payload);
    let items = data.get("list")?.as_array()?;
    for item in items {
        let candidate = moviebox_resource_item_to_release(item);
        if candidate.resource_id.as_deref() != Some(resource_id)
            || candidate.season != original.season
            || candidate.episode != original.episode
        {
            continue;
        }
        let Some(url) = candidate.direct_url() else {
            continue;
        };
        let Ok(parsed) = url::Url::parse(url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let mut release = original.clone();
        release.mirrors = candidate.mirrors;
        if candidate.size_bytes.is_some() {
            release.size_bytes = candidate.size_bytes;
        }
        for mirror in &mut release.mirrors {
            mirror.direct_file = true;
            mirror.headers = vec![("User-Agent".to_string(), user_agent.to_string())];
        }
        return Some(release);
    }
    None
}

pub fn moviebox_detector_json_to_releases(
    details: &serde_json::Value,
    season: usize,
    episode: usize,
    user_agent: &str,
) -> Vec<Release> {
    let data = details.get("data").unwrap_or(details);
    let Some(detectors) = data.get("resourceDetectors").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("");

    let mut items = Vec::new();
    for detector in detectors {
        let list = detector
            .get("resolutionList")
            .and_then(|v| v.as_array())
            .filter(|list| !list.is_empty());
        if let Some(list) = list {
            items.extend(list.iter().cloned());
            continue;
        }
        let Some(download_url) = detector.get("downloadUrl").and_then(|v| v.as_str()) else {
            continue;
        };
        let source = detector
            .get("resourceLink")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mut item = serde_json::json!({
            "title": title,
            "resourceLink": download_url,
            "se": 0,
            "ep": 0,
        });
        for (from, to) in [
            ("firstSize", "size"),
            ("codecName", "codecName"),
            ("resourceId", "resourceId"),
            ("uploadBy", "uploadBy"),
        ] {
            if let Some(value) = detector.get(from) {
                item[to] = value.clone();
            }
        }
        if let Some(resolution) = resolution_from_source_link(source) {
            item["resolution"] = resolution.into();
        }
        items.push(item);
    }

    let mut releases = Vec::new();
    for item in &items {
        let mut release = moviebox_resource_item_to_release(item);
        if release.season.unwrap_or(0) != season || release.episode.unwrap_or(0) != episode {
            continue;
        }
        let Some(url) = release.direct_url() else {
            continue;
        };
        if !url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
            continue;
        }
        for mirror in &mut release.mirrors {
            mirror.direct_file = true;
            mirror.headers = vec![("User-Agent".to_string(), user_agent.to_string())];
        }
        releases.push(release);
    }
    releases
}

fn resolution_from_source_link(link: &str) -> Option<u64> {
    let upper = link.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    upper.match_indices('P').find_map(|(idx, _)| {
        let start = bytes[..idx]
            .iter()
            .rposition(|b| !b.is_ascii_digit())
            .map_or(0, |pos| pos + 1);
        let digits = &upper[start..idx];
        (3..=4)
            .contains(&digits.len())
            .then(|| digits.parse().ok())
            .flatten()
    })
}

/// Extract a language name from bracketed tags in a raw title
/// (e.g. "Inception [Hindi]" → Some("Hindi")).
fn language_tag_in(raw: &str) -> Option<String> {
    const TAGS: &[(&str, &str)] = &[
        ("hindi", "Hindi"),
        ("english", "English"),
        ("tamil", "Tamil"),
        ("telugu", "Telugu"),
        ("malayalam", "Malayalam"),
        ("kannada", "Kannada"),
        ("bengali", "Bengali"),
        ("marathi", "Marathi"),
        ("punjabi", "Punjabi"),
        ("gujarati", "Gujarati"),
        ("dub", "Dub"),
        ("multi", "Multi"),
    ];
    let lower = raw.to_lowercase();
    for (key, lang) in TAGS {
        if lower.contains(&format!("[{key}")) || lower.contains(&format!("({key}")) {
            return Some((*lang).to_string());
        }
    }
    // Bare suffix tags like "Movie - Hindi".
    for (key, lang) in TAGS {
        if lower.contains(&format!(" - {key}")) || lower.contains(&format!("_{key}")) {
            return Some((*lang).to_string());
        }
    }
    None
}

pub fn is_deprecation_notice_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("1c7de0bd3393702d9191801f15f88f8d")
        || lower.contains("9a0461bc39da389663bf3dbb17091d3f")
        || lower.contains("b164fbfb4347792950bdfbfb563d39d9")
        || lower.contains("/notice.mp4")
        || (lower.contains("macdn.aoneroom.com") && lower.contains("/other/"))
}

fn to_dash_mpd(url_str: &str) -> Option<String> {
    let base = url_str.trim_end_matches('*').trim_end_matches('/');
    if !base.is_empty()
        && (base.starts_with("http://") || base.starts_with("https://"))
        && base.contains("/dash/")
    {
        Some(format!("{base}/index.mpd"))
    } else {
        None
    }
}

fn decode_b64_padded(mut s: String) -> Option<Vec<u8>> {
    let padding = (4 - s.len() % 4) % 4;
    if padding > 0 {
        s.push_str(&"=".repeat(padding));
    }
    base64::engine::general_purpose::STANDARD
        .decode(s.as_bytes())
        .ok()
}

pub fn resolve_dash_manifest_from_policy(sign_cookie: &str) -> Option<String> {
    for part in sign_cookie.split(';') {
        let trimmed = part.trim();
        if let Some(idx) = trimmed.find("urlprefix=") {
            let prefix_part = &trimmed[idx + "urlprefix=".len()..];
            let b64_token = prefix_part.split(':').next().unwrap_or(prefix_part).trim();
            let normalized: String = b64_token
                .chars()
                .map(|c| match c {
                    '-' => '+',
                    '_' => '/',
                    other => other,
                })
                .collect();
            if let Some(decoded_bytes) = decode_b64_padded(normalized) {
                if let Ok(url_str) = String::from_utf8(decoded_bytes) {
                    if let Some(mpd) = to_dash_mpd(&url_str) {
                        return Some(mpd);
                    }
                }
            }
        }
        if let Some(policy_raw) = trimmed.strip_prefix("CloudFront-Policy=") {
            let policy_clean = policy_raw.trim();
            let normalized: String = policy_clean
                .chars()
                .map(|c| match c {
                    '-' => '+',
                    '_' => '=',
                    '~' => '/',
                    other => other,
                })
                .collect();

            let Some(decoded_bytes) = decode_b64_padded(normalized) else {
                continue;
            };

            let Ok(json) = serde_json::from_slice::<serde_json::Value>(&decoded_bytes) else {
                continue;
            };

            let Some(resource) = json
                .get("Statement")
                .and_then(|s| s.as_array())
                .and_then(|arr| arr.first())
                .and_then(|st| st.get("Resource"))
                .and_then(|r| r.as_str())
            else {
                continue;
            };

            if let Some(mpd) = to_dash_mpd(resource) {
                return Some(mpd);
            }
        }
    }
    None
}

pub fn moviebox_play_info_json_to_releases(
    payload: &serde_json::Value,
    season: usize,
    episode: usize,
    user_agent: &str,
) -> Vec<Release> {
    let data = payload.get("data").unwrap_or(payload);
    let raw_title_prefix = data
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("MovieBox Stream");
    let title_prefix = super::title::clean_moviebox_title(raw_title_prefix);
    // Language tags like "[Hindi]" are stripped from the display title but
    // still identify the audio track — keep them on the release.
    let release_language = language_tag_in(raw_title_prefix);
    let Some(streams) = data.get("streams").and_then(|s| s.as_array()) else {
        return Vec::new();
    };

    let mut releases = Vec::new();

    for stream in streams {
        let stream_id = stream.get("id").and_then(|v| {
            if let Some(n) = v.as_i64() {
                Some(n.to_string())
            } else if let Some(n) = v.as_u64() {
                Some(n.to_string())
            } else {
                v.as_str().map(|s| s.to_string())
            }
        });
        let format_type = stream
            .get("format")
            .and_then(|f| f.as_str())
            .unwrap_or("MP4");
        let codec = stream
            .get("codecName")
            .or_else(|| stream.get("codec"))
            .and_then(|c| c.as_str())
            .map(|s| s.to_string());
        let size_bytes = stream.get("size").and_then(|s| {
            if let Some(n) = s.as_u64() {
                Some(n)
            } else if let Some(n) = s.as_i64() {
                Some(n as u64)
            } else if let Some(str_val) = s.as_str() {
                str_val.parse::<u64>().ok()
            } else {
                None
            }
        });

        let resolutions_str = stream
            .get("resolutions")
            .or_else(|| data.get("displayResolutions"))
            .and_then(|r| r.as_str())
            .unwrap_or("1080,720,480");

        let sign_cookie = stream
            .get("signCookie")
            .and_then(|c| c.as_str())
            .unwrap_or("");

        let stream_url = stream.get("url").and_then(|u| u.as_str()).unwrap_or("");

        let manifest_url = resolve_dash_manifest_from_policy(sign_cookie).or_else(|| {
            if is_deprecation_notice_url(stream_url) {
                None
            } else if stream_url.starts_with("http") {
                Some(stream_url.to_string())
            } else {
                None
            }
        });
        let Some(playable_url) = manifest_url else {
            continue;
        };

        let mut headers = vec![
            ("Referer".to_string(), super::STREAM_REFERER.to_string()),
            ("User-Agent".to_string(), user_agent.to_string()),
        ];
        if !sign_cookie.is_empty() {
            let clean_cookie = sign_cookie
                .trim_end_matches(';')
                .split(';')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("; ");
            headers.push(("Cookie".to_string(), clean_cookie));
        }
        let mut parsed_resolutions = resolutions_str
            .split(',')
            .filter_map(|s| s.trim().parse::<u32>().ok())
            .collect::<Vec<_>>();
        parsed_resolutions.sort_unstable_by(|a, b| b.cmp(a));
        parsed_resolutions.dedup();

        let res_list = if parsed_resolutions.is_empty() {
            vec![1080]
        } else {
            parsed_resolutions
        };

        let codec_disp = codec.as_deref().unwrap_or(format_type);

        let highest_res = res_list.first().copied().unwrap_or(1080) as f64;

        for res in res_list {
            let res_label = format!("{res}p");
            let filename = if season > 0 && episode > 0 {
                format!("{title_prefix} S{season:02}E{episode:02} {res_label} {codec_disp}")
            } else {
                format!("{title_prefix} {res_label} {codec_disp}")
            };

            let mirror = SourceMirror {
                label: format!("{res_label} {codec_disp}"),
                resolver_url: playable_url.clone(),
                headers: headers.clone(),
                direct_file: true,
            };

            let scaled_size = size_bytes.map(|total| {
                if (res as f64) >= highest_res || highest_res <= 0.0 {
                    total
                } else {
                    let scale = (res as f64 / highest_res).powf(1.6);
                    (total as f64 * scale.clamp(0.15, 1.0)) as u64
                }
            });

            releases.push(Release {
                provider: ProviderKind::MovieBox,
                filename,
                quality: Some(res_label),
                codec: codec.clone(),
                language: release_language.clone(),
                size_bytes: scaled_size,
                season: if season > 0 { Some(season) } else { None },
                episode: if episode > 0 { Some(episode) } else { None },
                mirrors: vec![mirror],
                resource_id: stream_id.clone(),
            });
        }
    }

    releases
}

pub fn moviebox_resource_json_to_releases(payload: &serde_json::Value) -> Vec<Release> {
    let items = if let Some(list) = payload.get("list").and_then(|l| l.as_array()) {
        list.as_slice()
    } else if let Some(arr) = payload.as_array() {
        arr.as_slice()
    } else {
        &[]
    };
    items
        .iter()
        .map(moviebox_resource_item_to_release)
        .filter(|r| !r.mirrors.is_empty())
        .collect()
}
