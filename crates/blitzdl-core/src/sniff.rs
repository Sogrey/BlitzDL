//! Media link sniffing: turn an arbitrary HTML page URL into a downloadable
//! media URL (direct file or m3u8), without any external tools.
//!
//! Coverage is intentionally conservative: `<video>`/`<source>` tags and
//! plain-text occurrences of `.m3u8` / `.mp4` / `.flv` URLs in the HTML
//! (many pages embed their stream URLs in inline JSON). Pages behind
//! JavaScript players or signed APIs need [`crate::ytdlp`] instead.

use crate::engine::{build_client, DownloadOptions};
use crate::error::{Error, Result};

/// A media target resolved from an arbitrary page URL.
#[derive(Debug, Clone)]
pub struct ResolvedMedia {
    /// The final URL to download (playlist or file).
    pub url: String,
    /// Whether the URL is an HLS playlist (routes to the HLS pipeline).
    pub is_hls: bool,
    /// How it was resolved: "direct" | "sniff" | "yt-dlp".
    pub resolved_by: &'static str,
    /// Page title when yt-dlp provided one (for nicer file names).
    pub title: Option<String>,
}

/// Resolve an arbitrary URL into a downloadable media target:
/// 1. playlist URLs pass through as HLS;
/// 2. HTML pages get scanned for embedded media links;
/// 3. pages whose streams can't be found in the markup fall back to a
///    managed yt-dlp extraction (auto-downloads the binary on first use
///    unless `allow_ytdlp` is false).
pub async fn resolve_media(
    opts: &DownloadOptions,
    allow_ytdlp: bool,
) -> Result<ResolvedMedia> {
    if crate::hls::is_hls_url(&opts.url) {
        return Ok(ResolvedMedia {
            url: opts.url.clone(),
            is_hls: true,
            resolved_by: "direct",
            title: None,
        });
    }
    let client = build_client(opts)?;
    let resp = crate::hls::apply_headers(client.get(&opts.url), opts).send().await?;
    if !resp.status().is_success() {
        return Err(Error::Other(anyhow::anyhow!(
            "页面请求失败：HTTP {}",
            resp.status()
        )));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.contains("mpegurl") {
        return Ok(ResolvedMedia {
            url: opts.url.clone(),
            is_hls: true,
            resolved_by: "direct",
            title: None,
        });
    }
    if !content_type.contains("html") {
        // Not a page, not a playlist: a plain direct download.
        return Ok(ResolvedMedia {
            url: opts.url.clone(),
            is_hls: false,
            resolved_by: "direct",
            title: None,
        });
    }
    let text = resp.text().await?;
    if let Some(sniffed) = scan_html(&text) {
        return Ok(match sniffed {
            Sniffed::Hls(u) => ResolvedMedia {
                url: u,
                is_hls: true,
                resolved_by: "sniff",
                title: None,
            },
            Sniffed::File(u) => ResolvedMedia {
                url: u,
                is_hls: false,
                resolved_by: "sniff",
                title: None,
            },
        });
    }
    if allow_ytdlp {
        let media = crate::ytdlp::extract(&opts.url, opts.proxy.as_deref()).await?;
        let (url, is_hls) = match &media {
            crate::ytdlp::ExtractedMedia::Hls(u) => (u.clone(), true),
            crate::ytdlp::ExtractedMedia::File(u) => (u.clone(), false),
            crate::ytdlp::ExtractedMedia::Unsupported(_) => {
                return Err(Error::Other(anyhow::anyhow!(
                    "最佳画质为 DASH 清单（.mpd），暂不支持，请选择较低清晰度的 m3u8/mp4"
                )));
            }
        };
        return Ok(ResolvedMedia {
            url,
            is_hls,
            resolved_by: "yt-dlp",
            title: None,
        });
    }
    Err(Error::Other(anyhow::anyhow!(
        "页面中未发现可下载的视频直链（未启用 yt-dlp 解析）"
    )))
}


/// A resolved media target.
#[derive(Debug, Clone)]
pub enum Sniffed {
    /// A direct media playlist (HLS).
    Hls(String),
    /// A direct file URL.
    File(String),
}

/// Fetch the page and scan for media URLs.
pub async fn sniff(
    client: &reqwest::Client,
    url: &str,
) -> Result<Option<Sniffed>> {
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Only sniff HTML documents.
    if !content_type.contains("html") {
        return Ok(None);
    }
    let text = resp.text().await?;
    Ok(scan_html(&text))
}

/// Extract media URLs from an HTML document. Prefer m3u8 over flat files:
/// every candidate is collected first, then playlists win, then direct files.
pub fn scan_html(html: &str) -> Option<Sniffed> {
    let attr_values = extract_attr_values(html, &["video", "source"], "src");
    let raw_urls = extract_url_like(html);
    // m3u8 anywhere → best-quality pipeline
    for u in attr_values.iter().chain(raw_urls.iter()) {
        if is_m3u8(u) {
            return Some(Sniffed::Hls(u.clone()));
        }
    }
    // fall back to direct files: tags first, then raw text
    for u in attr_values.iter().chain(raw_urls.iter()) {
        if is_direct_file(u) {
            return Some(Sniffed::File(u.clone()));
        }
    }
    None
}

fn is_m3u8(u: &str) -> bool {
    let lower = u.to_ascii_lowercase();
    lower.starts_with("http") && (lower.contains(".m3u8") || lower.contains(".m3u"))
}

fn is_direct_file(u: &str) -> bool {
    let lower = u.to_ascii_lowercase();
    if !lower.starts_with("http") {
        return false;
    }
    [".mp4", ".flv", ".mkv", ".webm", ".mov"]
        .iter()
        .any(|ext| lower.split('?').next().unwrap_or("").ends_with(ext))
}

/// `<tag ... src="value">` extraction for the given tag names.
fn extract_attr_values(html: &str, tags: &[&str], attr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    for tag in tags {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(&format!("<{tag}")) {
            let start = from + pos;
            let end = lower[start..].find('>').map(|o| start + o + 1).unwrap_or(lower.len());
            for quote in ['"', '\''] {
                let needle = format!("{attr}={quote}");
                if let Some(p) = lower[start..end].find(&needle) {
                    let vstart = start + p + needle.len();
                    if let Some(vend_rel) = html[vstart..].find(quote) {
                        out.push(html[vstart..vstart + vend_rel].to_string());
                    }
                }
            }
            from = end;
        }
    }
    out
}

/// All http(s) URL-like substrings (query strings kept, punctuation trimmed).
fn extract_url_like(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in html.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>' || c == ',') {
        let mut w: String = word.trim_matches(|c: char| "()[]{};".contains(c)).to_string();
        if w.starts_with("http://") || w.starts_with("https://") {
            // strip trailing JSON/punctuation
            while let Some(last) = w.chars().last() {
                if "\\,)\"'}]".contains(last) {
                    w.pop();
                } else {
                    break;
                }
            }
            if w.len() > 8 {
                out.push(w);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_video_tag_mp4() {
        let html = r#"<html><body><video src="https://cdn.example.com/a.mp4" controls></video></body></html>"#;
        match scan_html(html) {
            Some(Sniffed::File(u)) => assert_eq!(u, "https://cdn.example.com/a.mp4"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn finds_m3u8_in_json() {
        let html = r#"{"player":{"url":"https://v.example.com/hls/index.m3u8?sign=abc","type":"hls"}}"#;
        match scan_html(html) {
            Some(Sniffed::Hls(u)) => assert_eq!(u, "https://v.example.com/hls/index.m3u8?sign=abc"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn prefers_m3u8_over_mp4() {
        let html = r#"<source src="https://cdn.example.com/720.mp4"><script>var h="https://x.example/master.m3u8"</script>"#;
        assert!(matches!(scan_html(html), Some(Sniffed::Hls(_))));
    }

    #[test]
    fn no_media_returns_none() {
        assert!(scan_html("<html><p>hello</p></html>").is_none());
    }
}
