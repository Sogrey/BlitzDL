//! yt-dlp integration with **managed binaries**: uses a `yt-dlp` from PATH
//! if available, otherwise downloads the official standalone executable
//! into the BlitzDL data directory on first use — end users never have to
//! install anything manually.
//!
//! Extraction protocol: `yt-dlp -J <url>` emits a JSON descriptor; we pick
//! the best `mp4`-container format whose URL is directly downloadable
//! (no DASH manifest), or the best HLS (`m3u8`) format which then flows
//! through the built-in HLS pipeline.

use std::path::PathBuf;
use std::process::Stdio;

use serde::Deserialize;

use crate::error::{Error, Result};

/// Where the managed binary lives (per-OS app data dir).
pub fn binary_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("blitzdl")
            .join("bin")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                home.join(".local").join("share")
            })
            .join("blitzdl")
            .join("bin")
    };
    let _ = std::fs::create_dir_all(&base);
    base
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else {
        "yt-dlp_linux"
    }
}

/// Official standalone download URL (GitHub latest release).
fn download_url() -> String {
    format!(
        "https://github.com/yt-dlp/yt-dlp/releases/latest/download/{}",
        binary_name()
    )
}

/// Override the download source, e.g. for CN mirrors.
/// `BLITZDL_YTDLP_MIRROR=https://mirror.example/yt-dlp/releases/latest/download/`
fn effective_download_url() -> String {
    if let Ok(mirror) = std::env::var("BLITZDL_YTDLP_MIRROR") {
        let m = mirror.trim_end_matches('/');
        return format!("{m}/{}", binary_name());
    }
    download_url()
}

/// Locate a usable yt-dlp: PATH first, then the managed copy; downloads the
/// managed copy on demand. `proxy` (from the task options) applies to both
/// the binary download and the extraction subprocess.
pub async fn ensure_binary(proxy: Option<&str>) -> Result<PathBuf> {
    // 1. system PATH
    let probe = if cfg!(windows) { "where" } else { "which" };
    if let Ok(out) = std::process::Command::new(probe).arg("yt-dlp").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = text.lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Ok(p);
                }
            }
        }
    }
    // 2. managed copy
    let managed = binary_dir().join(binary_name());
    if managed.exists() {
        return Ok(managed);
    }
    // 3. download (task proxy when set; otherwise env proxy applies)
    let url = effective_download_url();
    let bytes = download_managed(&url, proxy).await?;
    std::fs::write(&managed, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o755));
    }
    Ok(managed)
}

async fn download_managed(url: &str, proxy: Option<&str>) -> Result<Vec<u8>> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20));
    if let Some(p) = proxy {
        let parsed = reqwest::Proxy::all(p).map_err(|e| {
            Error::Other(anyhow::anyhow!("无效的代理地址 `{p}`：{e}"))
        })?;
        builder = builder.proxy(parsed);
    }
    let resp = builder
        .build()?
        .get(url)
        .timeout(std::time::Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| {
            Error::Other(anyhow::anyhow!(
                "下载 yt-dlp 失败（{url}）：{e}。可设置 BLITZDL_YTDLP_MIRROR 环境变量改用镜像源"
            ))
        })?;
    if !resp.status().is_success() {
        return Err(Error::Other(anyhow::anyhow!(
            "下载 yt-dlp 失败：HTTP {}（{url}）",
            resp.status()
        )));
    }
    let bytes = resp.bytes().await?.to_vec();
    // basic sanity: binaries are MBs, error pages are not
    if bytes.len() < 1_000_000 {
        return Err(Error::Other(anyhow::anyhow!(
            "下载 yt-dlp 失败：响应过小（{} 字节）",
            bytes.len()
        )));
    }
    Ok(bytes)
}

// ------------------------------------------------------------------ model --

#[derive(Debug, Deserialize)]
struct Format {
    #[allow(dead_code)]
    format_id: Option<String>,
    url: Option<String>,
    #[allow(dead_code)]
    ext: Option<String>,
    protocol: Option<String>,
    #[serde(default)]
    vcodec: Option<String>,
    #[allow(dead_code)]
    height: Option<u64>,
    tbr: Option<f64>,
    #[serde(default)]
    has_drm: bool,
}

#[derive(Debug, Deserialize)]
struct YtdlpJson {
    #[serde(default)]
    #[allow(dead_code)]
    _type: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    extractor: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    title: Option<String>,
    url: Option<String>,
    #[serde(default)]
    formats: Vec<Format>,
}

/// The picked target of an extraction.
#[derive(Debug, Clone)]
pub enum ExtractedMedia {
    /// An m3u8 playlist (best quality) — route to the HLS pipeline.
    Hls(String),
    /// A direct progressive file URL.
    File(String),
    /// A manifest (DASH) or otherwise unsupported best format.
    Unsupported(String),
}

impl ExtractedMedia {
    pub fn url(&self) -> &str {
        match self {
            ExtractedMedia::Hls(u) | ExtractedMedia::File(u) | ExtractedMedia::Unsupported(u) => u,
        }
    }
}

/// Extract the best downloadable media URL for a page URL via yt-dlp.
/// `proxy` is forwarded both to the managed-binary download and to the
/// `--proxy` flag of the extraction subprocess itself.
pub async fn extract(url: &str, proxy: Option<&str>) -> Result<ExtractedMedia> {
    let bin = ensure_binary(proxy).await?;
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.arg("-J")
        .arg("--no-warnings")
        .arg("--no-playlist");
    if let Some(p) = proxy {
        cmd.arg("--proxy").arg(p);
    }
    let out = cmd
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| Error::Other(anyhow::anyhow!("yt-dlp 执行失败: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let brief = err.lines().last().unwrap_or("unknown error").to_string();
        return Err(Error::Other(anyhow::anyhow!("yt-dlp: {brief}")));
    }
    let json: YtdlpJson = serde_json::from_slice(&out.stdout)
        .map_err(|e| Error::Other(anyhow::anyhow!("yt-dlp 输出解析失败: {e}")))?;

    // A single direct URL without a formats list.
    if json.formats.is_empty() {
        if let Some(u) = json.url {
            if u.contains(".m3u8") {
                return Ok(ExtractedMedia::Hls(u));
            }
            return Ok(ExtractedMedia::File(u));
        }
        return Err(Error::Other(anyhow::anyhow!("yt-dlp 未返回可下载链接")));
    }

    // Pick best format. Preference:
    //   1. non-DRM, real video codec
    //   2. protocol m3u8* → HLS; https/http + mp4 ext → File
    //   3. highest tbr (bitrate), then height
    let mut candidates: Vec<&Format> = json
        .formats
        .iter()
        .filter(|f| !f.has_drm)
        .filter(|f| f.url.is_some())
        .filter(|f| f.vcodec.as_deref().map(|v| v != "none").unwrap_or(true))
        .collect();
    candidates.sort_by(|a, b| {
        b.tbr
            .partial_cmp(&a.tbr)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Prefer an m3u8 format first (native HLS pipeline).
    if let Some(f) = candidates
        .iter()
        .find(|f| f.protocol.as_deref().unwrap_or("").starts_with("m3u8"))
    {
        if let Some(u) = &f.url {
            return Ok(ExtractedMedia::Hls(u.clone()));
        }
    }
    if let Some(f) = candidates
        .iter()
        .find(|f| matches!(f.protocol.as_deref(), Some("https") | Some("http")))
    {
        if let Some(u) = &f.url {
            return Ok(ExtractedMedia::File(u.clone()));
        }
    }
    if let Some(f) = candidates.first() {
        if let Some(u) = &f.url {
            return Ok(ExtractedMedia::Unsupported(u.clone()));
        }
    }
    Err(Error::Other(anyhow::anyhow!("没有可用的视频流")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytdlp_json_and_prefers_m3u8() {
        let raw = r#"{
            "_type":"video",
            "title":"demo",
            "formats":[
                {"format_id":"137","url":"https://v/x.mp4","ext":"mp4","protocol":"https","vcodec":"avc1","height":720,"tbr":2000.0},
                {"format_id":"hls","url":"https://v/master.m3u8","ext":"mp4","protocol":"m3u8_native","vcodec":"avc1","height":1080,"tbr":5000.0},
                {"format_id":"audio","url":"https://v/a.m4a","ext":"m4a","protocol":"https","vcodec":"none","height":null,"tbr":128.0}
            ]
        }"#;
        let json: YtdlpJson = serde_json::from_str(raw).unwrap();
        let mut candidates: Vec<&Format> = json
            .formats
            .iter()
            .filter(|f| f.url.is_some())
            .filter(|f| f.vcodec.as_deref().map(|v| v != "none").unwrap_or(true))
            .collect();
        candidates.sort_by(|a, b| b.tbr.partial_cmp(&a.tbr).unwrap());
        let pick = candidates
            .iter()
            .find(|f| f.protocol.as_deref().unwrap_or("").starts_with("m3u8"))
            .unwrap();
        assert_eq!(pick.url.as_deref(), Some("https://v/master.m3u8"));
    }

    #[test]
    fn download_url_contains_binary_name() {
        assert!(download_url().contains("github.com"));
        assert!(download_url().contains(binary_name()));
    }
}
