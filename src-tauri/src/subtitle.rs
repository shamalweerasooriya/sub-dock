//! OpenSubtitles.com REST API (v1) — search + download.

use anyhow::{anyhow, Context, Result};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{debug, warn};

const API_BASE: &str = "https://api.opensubtitles.com/api/v1";
const DEFAULT_UA: &str = "SubDock v0.1";

#[derive(Clone)]
pub struct OpenSubtitlesConfig {
    pub api_key: String,
    pub username: String,
    pub password: String,
    pub user_agent: String,
    pub language: String,
}

impl OpenSubtitlesConfig {
    pub fn from_env() -> Option<Self> {
        let api_key = std::env::var("OPENSUBTITLES_API_KEY").ok()?;
        if api_key.trim().is_empty() {
            return None;
        }
        let username = std::env::var("OPENSUBTITLES_USERNAME").unwrap_or_default();
        let password = std::env::var("OPENSUBTITLES_PASSWORD").unwrap_or_default();
        let language = std::env::var("SUBDOCK_SUB_LANG").unwrap_or_else(|_| "en".to_string());
        Some(Self {
            api_key,
            username,
            password,
            user_agent: std::env::var("OPENSUBTITLES_USER_AGENT").unwrap_or_else(|_| DEFAULT_UA.to_string()),
            language,
        })
    }

    pub fn has_login(&self) -> bool {
        !self.username.trim().is_empty() && !self.password.trim().is_empty()
    }
}

#[derive(Default)]
pub struct Session {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginResponse {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    data: Vec<SearchItem>,
}

#[derive(Debug, Deserialize)]
struct SearchItem {
    attributes: SearchAttributes,
}

#[derive(Debug, Deserialize)]
struct SearchAttributes {
    #[serde(default)]
    download_count: Option<i64>,
    #[serde(default)]
    ratings: Option<f32>,
    #[serde(default, rename = "from_trusted_sources")]
    from_trusted: Option<bool>,
    #[serde(default)]
    files: Vec<SubtitleFile>,
}

#[derive(Debug, Deserialize)]
struct SubtitleFile {
    file_id: i64,
    #[serde(default)]
    file_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DownloadCreateResponse {
    link: String,
    #[serde(default)]
    file_name: Option<String>,
}

fn default_headers(cfg: &OpenSubtitlesConfig, token: Option<&str>) -> Result<HeaderMap> {
    let mut h = HeaderMap::new();
    h.insert(
        "Api-Key",
        HeaderValue::from_str(&cfg.api_key).context("invalid Api-Key header")?,
    );
    h.insert(
        reqwest::header::USER_AGENT,
        HeaderValue::from_str(&cfg.user_agent).context("invalid User-Agent")?,
    );
    if let Some(t) = token {
        if !t.is_empty() {
            let v = format!("Bearer {t}");
            h.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&v).context("invalid Authorization")?,
            );
        }
    }
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(h)
}

async fn sleep_retry(attempt: u32) {
    let ms = 400u64.saturating_mul(2u64.saturating_pow(attempt.min(4)));
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

pub async fn login(client: &reqwest::Client, cfg: &OpenSubtitlesConfig, session: &mut Session) -> Result<()> {
    if !cfg.has_login() {
        return Err(anyhow!(
            "Set OPENSUBTITLES_USERNAME and OPENSUBTITLES_PASSWORD for downloads (required by OpenSubtitles API)."
        ));
    }
    let url = format!("{API_BASE}/login");
    let body = json!({ "username": cfg.username, "password": cfg.password });
    let mut last_err = anyhow!("login failed");
    for attempt in 0..3u32 {
        let res = client
            .post(&url)
            .headers(default_headers(cfg, None)?)
            .json(&body)
            .send()
            .await;
        match res {
            Ok(r) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if !status.is_success() {
                    warn!(status = %status, body = %text, "login non-success");
                    last_err = anyhow!("login HTTP {status}: {text}");
                    sleep_retry(attempt).await;
                    continue;
                }
                let parsed: LoginResponse = serde_json::from_str(&text)
                    .with_context(|| format!("login JSON: {text}"))?;
                let token = parsed
                    .token
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| anyhow!("login response missing token: {text}"))?;
                session.token = Some(token);
                debug!("OpenSubtitles login ok");
                return Ok(());
            }
            Err(e) => {
                last_err = anyhow::Error::new(e);
                sleep_retry(attempt).await;
            }
        }
    }
    Err(last_err)
}

/// Build search query from parsed title + optional year.
pub fn build_search_query(title: &str, year: Option<u32>) -> String {
    let t = title.trim();
    match year {
        Some(y) => format!("{t} {y}"),
        None => t.to_string(),
    }
}

pub async fn search_best_file_id(
    client: &reqwest::Client,
    cfg: &OpenSubtitlesConfig,
    query: &str,
) -> Result<(i64, String)> {
    let url = format!("{API_BASE}/subtitles");
    let mut last_err = anyhow!("search failed");
    for attempt in 0..3u32 {
        let res = client
            .get(&url)
            .headers(default_headers(cfg, None)?)
            .query(&[("languages", cfg.language.as_str()), ("query", query)])
            .send()
            .await;
        match res {
            Ok(r) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if !status.is_success() {
                    last_err = anyhow!("search HTTP {status}: {text}");
                    sleep_retry(attempt).await;
                    continue;
                }
                let parsed: SearchResponse =
                    serde_json::from_str(&text).with_context(|| format!("search JSON: {text}"))?;
                let best = pick_best(parsed.data);
                let (id, name) = best.ok_or_else(|| anyhow!("no subtitles for query: {query}"))?;
                return Ok((id, name));
            }
            Err(e) => {
                last_err = anyhow::Error::new(e);
                sleep_retry(attempt).await;
            }
        }
    }
    Err(last_err)
}

fn pick_best(items: Vec<SearchItem>) -> Option<(i64, String)> {
    let mut scored: Vec<(i64, String, i64, bool)> = Vec::new();
    for it in items {
        let attrs = it.attributes;
        let dc = attrs.download_count.unwrap_or(0);
        let trusted = attrs.from_trusted.unwrap_or(false);
        let rating = attrs.ratings.unwrap_or(0.0);
        for f in attrs.files {
            let name = f.file_name.unwrap_or_else(|| "subtitle.srt".to_string());
            // Prefer download count, then trusted, then rating.
            let sort_key = dc.saturating_mul(1_000_000)
                + if trusted { 100_000 } else { 0 }
                + (rating * 1000.0) as i64;
            scored.push((sort_key, name, f.file_id, trusted));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().next().map(|(_, name, id, _)| (id, name))
}

pub async fn download_subtitle_srt(
    client: &reqwest::Client,
    cfg: &OpenSubtitlesConfig,
    session: &mut Session,
    file_id: i64,
    video_path: &Path,
) -> Result<PathBuf> {
    let token = session
        .token
        .clone()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| anyhow!("not logged in; call login() first"))?;

    let url = format!("{API_BASE}/download");
    let body = json!({ "file_id": file_id });
    let mut last_err = anyhow!("download create failed");
    for attempt in 0..3u32 {
        let res = client
            .post(&url)
            .headers(default_headers(cfg, Some(&token))?)
            .json(&body)
            .send()
            .await;
        match res {
            Ok(r) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if status == 401 {
                    // token expired
                    session.token = None;
                    return Err(anyhow!("download unauthorized (401); token may have expired"));
                }
                if !status.is_success() {
                    last_err = anyhow!("download HTTP {status}: {text}");
                    sleep_retry(attempt).await;
                    continue;
                }
                let parsed: DownloadCreateResponse = serde_json::from_str(&text)
                    .with_context(|| format!("download JSON: {text}"))?;
                let bytes = fetch_bytes_with_retry(client, &parsed.link, 3).await?;
                let out = srt_path_next_to_video(video_path);
                tokio::fs::write(&out, &bytes)
                    .await
                    .with_context(|| format!("write {}", out.display()))?;
                return Ok(out);
            }
            Err(e) => {
                last_err = anyhow::Error::new(e);
                sleep_retry(attempt).await;
            }
        }
    }
    Err(last_err)
}

async fn fetch_bytes_with_retry(client: &reqwest::Client, link: &str, tries: u32) -> Result<Vec<u8>> {
    let mut last_err = anyhow!("fetch subtitle link failed");
    for attempt in 0..tries {
        match client.get(link).send().await {
            Ok(r) => {
                let status = r.status();
                if !status.is_success() {
                    last_err = anyhow!("GET subtitle link HTTP {status}");
                    sleep_retry(attempt).await;
                    continue;
                }
                let bytes = r.bytes().await?.to_vec();
                return Ok(bytes);
            }
            Err(e) => {
                last_err = anyhow::Error::new(e);
                sleep_retry(attempt).await;
            }
        }
    }
    Err(last_err)
}

fn srt_path_next_to_video(video: &Path) -> PathBuf {
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "video".to_string());
    video
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}.srt"))
}
