//! HLS (HTTP Live Streaming) downloader — `m3u8 → mp4/ts`.
//!
//! Pipeline for one VOD task:
//! 1. Fetch the playlist; if it is a **master** playlist
//!    (`#EXT-X-STREAM-INF`), pick the highest-bandwidth variant and fetch
//!    its media playlist.
//! 2. Parse the media playlist into segments (`#EXTINF` URIs), the optional
//!    `#EXT-X-MAP` init segment (fMP4) and `#EXT-X-KEY` (AES-128) specs.
//!    VOD is required (`#EXT-X-ENDLIST`); live playlists are rejected.
//! 3. Download segments **concurrently** (sharing the task `Throttle`), each
//!    decrypted on the fly with AES-128-CBC when a key is present, stored
//!    as `<output>.parts/NNNNNN.ts` — the parts directory doubles as the
//!    resume state: existing non-empty parts are skipped.
//! 4. Concatenate (init first for fMP4) into a single transport stream, then
//!    optionally remux with `ffmpeg -c copy` when the output name is
//!    `*.mp4`; without ffmpeg the `.ts` is kept (playable as-is).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aes::cipher::{generic_array::GenericArray, BlockDecryptMut, KeyIvInit};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::engine::{
    build_client, CancelToken, ChunkProgress, DownloadOptions, EngineEvent, Outcome, TaskStats,
    UNKNOWN_SIZE,
};
use crate::error::{Error, Result};
use crate::throttle::Throttle;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

const SEGMENT_RETRY_BACKOFF: Duration = Duration::from_millis(500);
const SEGMENT_BACKOFF_MAX: Duration = Duration::from_secs(8);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(300);

// ---------------------------------------------------------------- playlist --

#[derive(Debug, Clone, PartialEq, Eq)]
enum Encryption {
    None,
    /// `#EXT-X-KEY: METHOD=AES-128, URI=..., IV=0x...`
    Aes128 { uri: String, iv: Option<[u8; 16]> },
}

#[derive(Debug, Clone)]
struct Segment {
    /// Media sequence number (drives the default AES-128 IV).
    seq: u64,
    uri: String,
    key: Encryption,
}

#[derive(Debug, Clone)]
struct MediaPlaylist {
    /// (seq, uri) of the `#EXT-X-MAP` init segment (fMP4).
    init: Option<(u64, String)>,
    segments: Vec<Segment>,
    is_vod: bool,
    has_byterange: bool,
}

/// Parse attribute lists like `METHOD=AES-128,URI="key.key",IV=0xabc`.
fn parse_attrs(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(eq) = line[i..].find('=') else { break };
        let eq = i + eq;
        let name = line[i..eq].trim().to_string();
        let mut j = eq + 1;
        let value = if bytes.get(j) == Some(&b'"') {
            // quoted value: search the closing quote AFTER the opening one
            let end = line[j + 1..]
                .find('"')
                .map(|off| j + 1 + off)
                .unwrap_or(line.len());
            let v = line[j + 1..end.min(line.len())].to_string();
            j = (end + 1).min(line.len());
            v
        } else {
            let end = line[j..].find(',').map(|off| j + off).unwrap_or(line.len());
            let v = line[j..end].trim().to_string();
            j = (end + 1).min(line.len());
            v
        };
        out.push((name, value));
        i = j;
        // skip the separator comma before the next attribute
        while i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn parse_iv(hex_text: &str) -> Option<[u8; 16]> {
    let h = hex_text
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if h.len() != 32 {
        return None;
    }
    let mut iv = [0u8; 16];
    for (i, chunk) in h.as_bytes().chunks(2).enumerate() {
        iv[i] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(iv)
}

/// Resolve a (possibly relative) playlist URI against its base URL.
fn resolve_uri(base: &str, uri: &str) -> String {
    if uri.contains("://") {
        return uri.to_string();
    }
    match reqwest::Url::parse(base).ok().and_then(|u| u.join(uri).ok()) {
        Some(joined) => joined.to_string(),
        None => uri.to_string(),
    }
}

/// Master playlist → best (highest bandwidth) variant URI.
fn parse_master(text: &str, base: &str) -> Option<(u64, String)> {
    let mut best: Option<(u64, String)> = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if !line.starts_with("#EXT-X-STREAM-INF") {
            continue;
        }
        let attrs = parse_attrs(line.trim_start_matches("#EXT-X-STREAM-INF:"));
        let bw = attr(&attrs, "BANDWIDTH")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let Some(uri) = lines
            .by_ref()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| resolve_uri(base, l))
        else {
            continue;
        };
        if best.as_ref().map(|(b, _)| bw > *b).unwrap_or(true) {
            best = Some((bw, uri));
        }
    }
    best
}

fn parse_media(text: &str, base: &str) -> MediaPlaylist {
    let mut init: Option<(u64, String)> = None;
    let mut segments: Vec<Segment> = Vec::new();
    let mut key = Encryption::None;
    let mut is_vod = false;
    let mut has_byterange = false;
    let mut media_seq: u64 = 0;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-MEDIA-SEQUENCE") {
            media_seq = line.split(':').nth(1).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        } else if line.starts_with("#EXT-X-KEY") {
            let attrs = parse_attrs(line.trim_start_matches("#EXT-X-KEY:"));
            match attr(&attrs, "METHOD") {
                Some("NONE") => key = Encryption::None,
                Some("AES-128") => {
                    key = Encryption::Aes128 {
                        uri: attr(&attrs, "URI")
                            .map(|u| resolve_uri(base, u))
                            .unwrap_or_default(),
                        iv: attr(&attrs, "IV").and_then(parse_iv),
                    };
                }
                // SAMPLE-AES and exotic methods are out of scope.
                _ => key = Encryption::None,
            }
        } else if line.starts_with("#EXT-X-MAP") {
            let attrs = parse_attrs(line.trim_start_matches("#EXT-X-MAP:"));
            if let Some(u) = attr(&attrs, "URI") {
                init = Some((0, resolve_uri(base, u)));
            }
        } else if line.starts_with("#EXT-X-BYTERANGE") {
            has_byterange = true;
        } else if line.starts_with("#EXT-X-ENDLIST") {
            is_vod = true;
        } else if !line.starts_with('#') {
            segments.push(Segment {
                seq: media_seq + segments.len() as u64,
                uri: resolve_uri(base, line),
                key: key.clone(),
            });
        }
    }
    MediaPlaylist {
        init,
        segments,
        is_vod,
        has_byterange,
    }
}

// ---------------------------------------------------------------- decrypt --

/// HLS AES-128-CBC: each segment is independently encrypted; the IV
/// defaults to the segment's media sequence number (big-endian 16 bytes).
/// Payloads are 16-byte multiples; a rare trailing partial block from
/// sloppy packagers is passed through untouched.
fn decrypt_segment(data: &[u8], key: &[u8; 16], iv: [u8; 16]) -> Vec<u8> {
    let mut buf = data.to_vec();
    let full = buf.len() / 16 * 16;
    let tail = buf.split_off(full);
    let mut dec = Aes128CbcDec::new_from_slices(key, &iv).expect("16-byte key & iv");
    for chunk in buf.chunks_exact_mut(16) {
        let block = GenericArray::from_mut_slice(chunk);
        dec.decrypt_block_mut(block);
    }
    buf.extend_from_slice(&tail);
    buf
}

fn seq_iv(seq: u64) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[8..].copy_from_slice(&seq.to_be_bytes());
    iv
}

// ---------------------------------------------------------------- runner ---

/// URL points at an HLS playlist (by extension).
pub fn is_hls_url(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or("");
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".m3u8") || lower.ends_with(".m3u")
}

/// Run an HLS VOD download task. `opts.output` is the FINAL target path
/// (`.mp4` triggers ffmpeg remux, anything else keeps the joined stream).
pub async fn run_hls_download(
    opts: &DownloadOptions,
    events: mpsc::UnboundedSender<EngineEvent>,
    cancel: CancelToken,
) -> Result<Outcome> {
    let _ = events.send(EngineEvent::Resolving);
    let started = Instant::now();
    let client = build_client(opts)?;

    // Resolve output path (HLS must produce a file; directory targets get
    // the playlist's name).
    let output = if opts.output_is_dir {
        let name = playlist_basename(&opts.url);
        opts.output.join(name)
    } else {
        opts.output.clone()
    };

    // Throttle resolution mirrors the engine: shared bucket wins.
    let throttle = match &opts.shared_throttle {
        Some(t) => t.clone(),
        None => match opts.speed_limit_bps {
            Some(bps) if bps > 0 => Throttle::with_rate(bps),
            _ => Throttle::unlimited(),
        },
    };

    // ---- fetch playlist (master → media) -------------------------------------
    let mut playlist_url = opts.url.clone();
    let mut text = fetch_text(&client, opts, &playlist_url).await?;
    if text.contains("#EXT-X-STREAM-INF") {
        let Some((_bw, uri)) = parse_master(&text, &playlist_url) else {
            return Err(Error::Other(anyhow::anyhow!(
                "master playlist declares no variant"
            )));
        };
        playlist_url = uri;
        text = fetch_text(&client, opts, &playlist_url).await?;
    }
    let playlist = parse_media(&text, &playlist_url);
    if playlist.has_byterange {
        return Err(Error::Other(anyhow::anyhow!(
            "playlist uses EXT-X-BYTERANGE segments, not supported yet"
        )));
    }
    if !playlist.is_vod {
        return Err(Error::Other(anyhow::anyhow!(
            "live stream detected (no EXT-X-ENDLIST); only VOD is supported"
        )));
    }
    if playlist.segments.is_empty() {
        return Err(Error::Other(anyhow::anyhow!("playlist has no segments")));
    }

    // ---- fetch AES key if needed ---------------------------------------------
    let mut aes_key: Option<Vec<u8>> = None;
    let has_encrypted = playlist
        .segments
        .iter()
        .any(|s| !matches!(s.key, Encryption::None));
    let key_uri = playlist
        .segments
        .iter()
        .find_map(|s| match &s.key {
            Encryption::Aes128 { uri, .. } => Some(uri.clone()),
            _ => None,
        });
    if let Some(ku) = key_uri {
        if has_encrypted {
            if ku.is_empty() {
                return Err(Error::Other(anyhow::anyhow!(
                    "AES-128 key URI missing in playlist"
                )));
            }
            let key_bytes = fetch_bytes(&client, opts, &throttle, &ku).await?;
            if key_bytes.len() != 16 {
                return Err(Error::Other(anyhow::anyhow!(
                    "AES-128 key must be 16 bytes, got {}",
                    key_bytes.len()
                )));
            }
            aes_key = Some(key_bytes);
        }
    }

    // ---- plan ------------------------------------------------------------------
    let parts_dir = parts_dir_for(&output);
    tokio::fs::create_dir_all(&parts_dir).await?;
    let total_segments = playlist.segments.len();
    let filename = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video.mp4".into());

    let _ = events.send(EngineEvent::Resolved {
        filename: filename.clone(),
        output: output.display().to_string(),
        // Unknown up front; grows as segments arrive.
        total: UNKNOWN_SIZE,
        supports_range: false,
        resumed: false,
        threads: opts.threads.max(1),
        limit_bps: if throttle.is_unlimited() { None } else { Some(throttle.rate_bps()) },
    });

    // ---- concurrent segment fetch loop -----------------------------------------
    let done_bytes = Arc::new(AtomicU64::new(0));
    let done_count = Arc::new(AtomicU64::new(0));
    // Per-segment state for the UI strip: 0 = pending, 1 = fetching, 2 = done.
    let seg_state = Arc::new(std::sync::Mutex::new(vec![0u8; total_segments]));
    // Pre-scan the parts dir so resumed segments show up as done immediately
    // (and the byte counter starts where the previous run stopped).
    for i in 0..total_segments {
        if let Ok(m) = tokio::fs::metadata(parts_dir.join(seg_file_name(i))).await {
            if m.len() > 0 {
                seg_state.lock().unwrap()[i] = 2;
                done_bytes.fetch_add(m.len(), Ordering::Relaxed);
                done_count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    let seg_list: Vec<(usize, Segment)> = playlist
        .segments
        .iter()
        .enumerate()
        .map(|(i, s)| (i, s.clone()))
        .collect();

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (fail_tx, mut fail_rx) = mpsc::unbounded_channel::<Error>();
    let workers = opts.threads.max(1) as usize;
    // Task-wide diagnostics (segment retries), mirrored to Progress events.
    let stats = Arc::new(TaskStats::default());

    // Static partition + work stealing: worker `w` owns the contiguous
    // slice [w*per, (w+1)*per) so all regions start downloading at once
    // (visibly parallel on the segment strip); a worker that finishes its
    // slice first steals pending segments from anywhere else.
    let per = total_segments.div_ceil(workers);

    let mut handles = Vec::with_capacity(workers);
    for w in 0..workers {
        let client = client.clone();
        let opts = opts.clone();
        let throttle = throttle.clone();
        let cancel = cancel.clone();
        let parts_dir = parts_dir.clone();
        let seg_list = seg_list.clone();
        let aes_key = aes_key.clone();
        let done_bytes = Arc::clone(&done_bytes);
        let done_count = Arc::clone(&done_count);
        let seg_state = Arc::clone(&seg_state);
        let stop = Arc::clone(&stop);
        let fail_tx = fail_tx.clone();
        let stats = Arc::clone(&stats);
        handles.push(tokio::spawn(async move {
            // 1) own region, in order
            let start = (w * per).min(total_segments);
            let end = ((w + 1) * per).min(total_segments);
            for i in start..end {
                if cancel.is_cancelled() || stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if !try_claim(&seg_state, i) {
                    continue; // finished earlier or stolen
                }
                let Some((_, seg)) = seg_list.get(i) else { continue };
                if let Err(e) = fetch_segment(
                    &client, &opts, &throttle, &cancel, &parts_dir, i, seg, &aes_key,
                    &seg_state, &done_bytes, &done_count, &stats,
                )
                .await
                {
                    let _ = fail_tx.send(e);
                    stop.store(true, Ordering::Relaxed);
                    return Ok(());
                }
            }

            // 2) help others: steal the lowest still-pending segment
            loop {
                if cancel.is_cancelled() || stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let stolen = {
                    let st = seg_state.lock().unwrap();
                    st.iter().position(|&s| s == 0)
                };
                let Some(i) = stolen else { return Ok(()) }; // nothing left
                if !try_claim(&seg_state, i) {
                    continue; // lost the race, look again
                }
                let Some((_, seg)) = seg_list.get(i) else { continue };
                if let Err(e) = fetch_segment(
                    &client, &opts, &throttle, &cancel, &parts_dir, i, seg, &aes_key,
                    &seg_state, &done_bytes, &done_count, &stats,
                )
                .await
                {
                    let _ = fail_tx.send(e);
                    stop.store(true, Ordering::Relaxed);
                    return Ok(());
                }
            }
        }));
    }
    drop(fail_tx);

    // Progress ticker while workers run (clone the Arcs for the task).
    let done_bytes_tick = Arc::clone(&done_bytes);
    let seg_state_tick = Arc::clone(&seg_state);
    let stats_tick = Arc::clone(&stats);
    let ev_tx = events.clone();
    let ticker = tokio::spawn(async move {
        let done_bytes = done_bytes_tick;
        let mut interval = tokio::time::interval(PROGRESS_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_bytes = 0u64;
        let mut last_t = Instant::now();
        let mut ema_speed = 0f64;
        loop {
            interval.tick().await;
            let d = done_bytes.load(Ordering::Relaxed);
            let now = Instant::now();
            let dt = now.duration_since(last_t).as_secs_f64().max(1e-9);
            let inst = (d.saturating_sub(last_bytes)) as f64 / dt;
            // Segment completions are bursty (one big jump per finished
            // segment); smooth so the UI never shows a flat zero between
            // two completions.
            ema_speed = if ema_speed <= 0.0 {
                inst
            } else {
                ema_speed * 0.55 + inst * 0.45
            };
            last_bytes = d;
            last_t = now;
            // Per-segment strip state: one "cell" per segment — position ==
            // index, length == 1 — so the UI can render a segment-level bar
            // even though the final byte size is unknown up front.
            let states = seg_state_tick.lock().unwrap().clone();
            let chunks: Vec<ChunkProgress> = states
                .iter()
                .enumerate()
                .map(|(i, &st)| ChunkProgress {
                    index: i as u32,
                    // Segment mode: a two-unit span encodes three states —
                    // 0 = pending, 1 = fetching, 2 = done.
                    start: (i as u64) * 2,
                    end: (i as u64) * 2 + 2,
                    downloaded: u64::from(st.min(2)),
                })
                .collect();
            let fetching = states.iter().filter(|&&s| s == 1).count() as u32;
            let _ = ev_tx.send(EngineEvent::Progress {
                downloaded: d,
                total: UNKNOWN_SIZE,
                speed_bps: ema_speed as u64,
                active_workers: fetching.max(1),
                chunks,
                stats: stats_tick.snapshot(),
            });
        }
    });

    let mut first_err: Option<Error> = None;
    for h in handles {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                first_err.get_or_insert(e);
            }
            Err(join) => {
                first_err.get_or_insert(Error::Other(anyhow::anyhow!("worker panicked: {join}")));
            }
        }
        while let Ok(e) = fail_rx.try_recv() {
            first_err.get_or_insert(e);
        }
    }
    ticker.abort();

    // Terminal: cancelled → keep parts for resume.
    if cancel.is_cancelled() {
        let _ = events.send(EngineEvent::Stopped {
            downloaded: done_bytes.load(Ordering::Relaxed),
            total: done_count.load(Ordering::Relaxed),
        });
        return Ok(Outcome::Stopped {
            output,
            downloaded: done_bytes.load(Ordering::Relaxed),
            total: total_segments as u64,
        });
    }
    if let Some(err) = first_err {
        let _ = events.send(EngineEvent::Failed { error: err.to_string() });
        return Err(err);
    }

    // ---- fMP4 init segment (EXT-X-MAP) -------------------------------------
    // Downloaded after the media segments: same retry/decrypt/skip-if-present
    // policy via `download_segment`, stored under the name `assemble` expects.
    if let Some((_, init_uri)) = playlist.init.clone() {
        let first = playlist.segments.first();
        let init_seg = Segment {
            // IV default: the media sequence of the first segment.
            seq: first.map(|s| s.seq).unwrap_or(0),
            uri: init_uri,
            key: first.map(|s| s.key.clone()).unwrap_or(Encryption::None),
        };
        if let Err(e) =
            download_segment(&client, opts, &throttle, &cancel, &parts_dir, "init.mp4", &init_seg, &aes_key, &stats)
                .await
        {
            if cancel.is_cancelled() {
                // user stop mid-init: same terminal as a stop during segments
                let _ = events.send(EngineEvent::Stopped {
                    downloaded: done_bytes.load(Ordering::Relaxed),
                    total: done_count.load(Ordering::Relaxed),
                });
                return Ok(Outcome::Stopped {
                    output,
                    downloaded: done_bytes.load(Ordering::Relaxed),
                    total: total_segments as u64,
                });
            }
            let _ = events.send(EngineEvent::Failed { error: e.to_string() });
            return Err(e);
        }
    }

    // ---- assemble ----------------------------------------------------------------
    let is_mp4 = output
        .extension()
        .map(|e| e.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false);
    let tmp_ts = parts_dir.join("_combined.ts");
    assemble(&parts_dir, &tmp_ts, playlist.init.as_ref(), total_segments).await?;

    if is_mp4 {
        let remuxed = matches!(remux_mp4(&tmp_ts, &output).await, Ok(true));
        if remuxed {
            let _ = tokio::fs::remove_file(&tmp_ts).await;
            let _ = tokio::fs::remove_dir_all(&parts_dir).await;
        } else {
            // No ffmpeg — or a trimmed/broken build (IDE- and app-bundled
            // ffmpeg binaries are often stripped of decoders, which makes
            // stream copy fail on the AAC track). Keep the joined stream
            // next to the wanted `.mp4` path instead of failing the task.
            let fallback = output.with_extension("ts");
            // drop the empty/partial container the failed remux left behind
            let _ = tokio::fs::remove_file(&output).await;
            let _ = tokio::fs::rename(&tmp_ts, &fallback).await;
            let _ = tokio::fs::remove_dir_all(&parts_dir).await;
            let bytes = tokio::fs::metadata(&fallback).await.map(|m| m.len()).unwrap_or(0);
            let _ = events.send(EngineEvent::Completed {
                output: fallback.display().to_string(),
                bytes,
                elapsed_ms: started.elapsed().as_millis(),
                checksum_ok: true,
            });
            return Ok(Outcome::Completed {
                output: fallback,
                bytes,
                checksum_ok: true,
            });
        }
    } else {
        let _ = tokio::fs::rename(&tmp_ts, &output).await;
        let _ = tokio::fs::remove_dir_all(&parts_dir).await;
    }

    let bytes = tokio::fs::metadata(&output).await.map(|m| m.len()).unwrap_or(0);
    let _ = events.send(EngineEvent::Completed {
        output: output.display().to_string(),
        bytes,
        elapsed_ms: started.elapsed().as_millis(),
        checksum_ok: true,
    });
    Ok(Outcome::Completed {
        output,
        bytes,
        checksum_ok: true,
    })
}

// ---------------------------------------------------------------- helpers --

fn playlist_basename(url: &str) -> String {
    let name = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path()
                .rsplit('/')
                .next()
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "index".into());
    let stem = name.strip_suffix(".m3u8").unwrap_or(&name);
    format!("{stem}.mp4")
}

pub fn parts_dir_for(output: &Path) -> PathBuf {
    let mut os = output.as_os_str().to_os_string();
    os.push(".parts");
    PathBuf::from(os)
}

fn seg_file_name(idx: usize) -> String {
    format!("{idx:06}.ts")
}

pub(crate) fn apply_headers(req: reqwest::RequestBuilder, opts: &DownloadOptions) -> reqwest::RequestBuilder {
    let mut r = req;
    for (k, v) in &opts.headers {
        r = r.header(k.as_str(), v.as_str());
    }
    r
}

async fn fetch_text(client: &reqwest::Client, opts: &DownloadOptions, url: &str) -> Result<String> {
    let resp = apply_headers(client.get(url), opts).send().await?;
    if !resp.status().is_success() {
        // A human-verification wall is a permanent failure, not a retryable
        // one — recognize it before generic status handling.
        if crate::engine::cf_challenge(resp.headers()) {
            return Err(Error::BlockedByChallenge);
        }
        return Err(Error::Other(anyhow::anyhow!(
            "playlist request failed with {}",
            resp.status()
        )));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = resp.text().await?;
    if !text.contains("#EXTM3U") {
        let hint = if content_type.contains("html") || text.contains("<html") {
            "URL is an HTML page, not an m3u8 playlist"
        } else {
            "response is not an m3u8 playlist (missing #EXTM3U)"
        };
        return Err(Error::Other(anyhow::anyhow!("{hint}")));
    }
    Ok(text)
}

async fn fetch_bytes(
    client: &reqwest::Client,
    opts: &DownloadOptions,
    throttle: &Throttle,
    url: &str,
) -> Result<Vec<u8>> {
    let resp = apply_headers(client.get(url), opts).send().await?;
    if !resp.status().is_success() {
        if crate::engine::cf_challenge(resp.headers()) {
            return Err(Error::BlockedByChallenge);
        }
        return Err(Error::Other(anyhow::anyhow!(
            "request for {url} failed with {}",
            resp.status()
        )));
    }
    let bytes = resp.bytes().await?;
    throttle.acquire(bytes.len()).await;
    Ok(bytes.to_vec())
}

/// Claim a pending segment (0 → 1, "fetching"). False when it is already
/// being fetched by another worker or finished.
fn try_claim(state: &std::sync::Mutex<Vec<u8>>, i: usize) -> bool {
    let mut st = state.lock().unwrap();
    if st.get(i) == Some(&0) {
        st[i] = 1;
        true
    } else {
        false
    }
}

/// Download one claimed segment, then mark it done and account its bytes.
#[allow(clippy::too_many_arguments)]
async fn fetch_segment(
    client: &reqwest::Client,
    opts: &DownloadOptions,
    throttle: &Throttle,
    cancel: &CancelToken,
    parts_dir: &Path,
    i: usize,
    seg: &Segment,
    aes_key: &Option<Vec<u8>>,
    seg_state: &std::sync::Mutex<Vec<u8>>,
    done_bytes: &AtomicU64,
    done_count: &AtomicU64,
    stats: &TaskStats,
) -> Result<()> {
    download_segment(
        client,
        opts,
        throttle,
        cancel,
        parts_dir,
        &seg_file_name(i),
        seg,
        aes_key,
        stats,
    )
    .await?;
    if let Some(slot) = seg_state.lock().unwrap().get_mut(i) {
        *slot = 2; // done
    }
    if let Ok(m) = tokio::fs::metadata(parts_dir.join(seg_file_name(i))).await {
        done_bytes.fetch_add(m.len(), Ordering::Relaxed);
        done_count.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_segment(
    client: &reqwest::Client,
    opts: &DownloadOptions,
    throttle: &Throttle,
    cancel: &CancelToken,
    parts_dir: &Path,
    file_name: &str,
    seg: &Segment,
    aes_key: &Option<Vec<u8>>,
    stats: &TaskStats,
) -> Result<()> {
    let path = parts_dir.join(file_name);
    // Resume: existing non-empty part = done.
    if let Ok(meta) = tokio::fs::metadata(&path).await {
        if meta.len() > 0 {
            return Ok(());
        }
    }
    let mut backoff = SEGMENT_RETRY_BACKOFF;
    let mut retries = 0u32;
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let resp = apply_headers(client.get(&seg.uri), opts).send().await;
        match resp {
            Ok(r) if r.status().is_success() => {
                if crate::engine::cf_challenge(r.headers()) {
                    return Err(Error::BlockedByChallenge);
                }
                let mut bytes = r.bytes().await?.to_vec();
                throttle.acquire(bytes.len()).await;
                if let (Encryption::Aes128 { iv, .. }, Some(key)) = (&seg.key, aes_key) {
                    let key: [u8; 16] = key.as_slice().try_into().expect("16-byte key");
                    let iv = iv.unwrap_or_else(|| seq_iv(seg.seq));
                    bytes = decrypt_segment(&bytes, &key, iv);
                }
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&path)
                    .await?;
                f.write_all(&bytes).await?;
                f.sync_all().await?;
                return Ok(());
            }
            Ok(r) if r.status().is_server_error() => {
                retries += 1;
                stats.add_retry();
                log::debug!(
                    "分片 {file_name} 重试 {retries}/{}（服务端 {}）",
                    opts.max_retries,
                    r.status()
                );
                if retries > opts.max_retries {
                    return Err(Error::Other(anyhow::anyhow!(
                        "segment {file_name} failed with {} after {retries} retries",
                        r.status()
                    )));
                }
                cancel.sleep_or_cancelled(backoff).await;
                backoff = (backoff * 2).min(SEGMENT_BACKOFF_MAX);
            }
            Ok(r) => {
                return Err(Error::Other(anyhow::anyhow!(
                    "segment {file_name} returned {}",
                    r.status()
                )));
            }
            Err(e) => {
                retries += 1;
                stats.add_retry();
                log::debug!("分片 {file_name} 重试 {retries}/{}（{e}）", opts.max_retries);
                if retries > opts.max_retries {
                    return Err(e.into());
                }
                cancel.sleep_or_cancelled(backoff).await;
                backoff = (backoff * 2).min(SEGMENT_BACKOFF_MAX);
            }
        }
    }
}

/// Concatenate init + segments (in order) into a single stream.
async fn assemble(
    parts_dir: &Path,
    tmp_ts: &Path,
    init: Option<&(u64, String)>,
    total: usize,
) -> Result<()> {
    let mut out = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp_ts)
        .await?;
    let mut buffer = vec![0u8; 1024 * 512];
    if let Some((_seq, _uri)) = init {
        let init_path = parts_dir.join("init.mp4");
        if init_path.exists() {
            copy_file_into(&mut out, &init_path, &mut buffer).await?;
        }
    }
    for i in 0..total {
        let path = parts_dir.join(seg_file_name(i));
        copy_file_into(&mut out, &path, &mut buffer).await?;
    }
    out.sync_all().await?;
    Ok(())
}

async fn copy_file_into(
    out: &mut tokio::fs::File,
    path: &Path,
    buffer: &mut [u8],
) -> Result<()> {
    let mut src = tokio::fs::File::open(path).await?;
    loop {
        let n = src.read(buffer).await?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n]).await?;
    }
    Ok(())
}

/// Remux with `ffmpeg -c copy` (container change only, no re-encode).
/// Returns `Ok(false)` when ffmpeg is not installed.
async fn remux_mp4(ts: &Path, mp4: &Path) -> Result<bool> {
    let ffmpeg = find_ffmpeg().await;
    let Some(ffmpeg) = ffmpeg else {
        return Ok(false);
    };
    let status = tokio::process::Command::new(ffmpeg)
        .arg("-y")
        .arg("-i")
        .arg(ts)
        .arg("-c")
        .arg("copy")
        .arg("-movflags")
        .arg("+faststart")
        .arg(mp4)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|e| Error::Other(anyhow::anyhow!("ffmpeg spawn failed: {e}")))?;
    if !status.success() {
        return Err(Error::Other(anyhow::anyhow!(
            "ffmpeg remux failed with exit code {}",
            status.code().unwrap_or(-1)
        )));
    }
    Ok(true)
}

async fn find_ffmpeg() -> Option<PathBuf> {
    #[cfg(windows)]
    let candidates: &[&str] = &["ffmpeg.exe", "ffmpeg"];
    #[cfg(not(windows))]
    let candidates: &[&str] = &["ffmpeg"];
    for c in candidates {
        if let Ok(out) = tokio::process::Command::new(if cfg!(windows) {
            "where"
        } else {
            "which"
        })
        .arg(c)
        .output()
        .await
        {
            if out.status.success() {
                let path = String::from_utf8_lossy(&out.stdout);
                if let Some(first) = path.lines().next() {
                    let p = PathBuf::from(first.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEDIA: &str = "#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:4
#EXT-X-MEDIA-SEQUENCE:5
#EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn.example/key.bin\",IV=0x000102030405060708090a0b0c0d0e0f
#EXTINF:4.0,
seg001.ts
#EXTINF:4.0,
seg002.ts
#EXT-X-ENDLIST
";

    #[test]
    fn parse_attrs_quoted() {
        let attrs = parse_attrs("METHOD=AES-128,URI=\"key.bin\",IV=0xABC");
        assert_eq!(attr(&attrs, "METHOD"), Some("AES-128"));
        assert_eq!(attr(&attrs, "URI"), Some("key.bin"));
        assert_eq!(attr(&attrs, "IV"), Some("0xABC"));
    }

    #[test]
    fn parse_media_playlist() {
        let p = parse_media(MEDIA, "https://cdn.example/path/index.m3u8");
        assert!(p.is_vod);
        assert!(!p.has_byterange);
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.segments[0].seq, 5);
        assert_eq!(p.segments[1].seq, 6);
        assert_eq!(
            p.segments[0].uri,
            "https://cdn.example/path/seg001.ts"
        );
        match &p.segments[0].key {
            Encryption::Aes128 { uri, iv } => {
                assert_eq!(uri, "https://cdn.example/key.bin");
                assert_eq!(
                    *iv,
                    parse_iv("0x000102030405060708090a0b0c0d0e0f")
                );
            }
            other => panic!("expected AES-128, got {other:?}"),
        }
    }

    #[test]
    fn parse_master_picks_best_bandwidth() {
        let master = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=400000
240/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=2000000
720/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1000000
480/index.m3u8
";
        let (bw, uri) = parse_master(master, "https://cdn.example/hls/index.m3u8").unwrap();
        assert_eq!(bw, 2_000_000);
        assert_eq!(uri, "https://cdn.example/hls/720/index.m3u8");
    }

    #[test]
    fn iv_from_seq_big_endian() {
        let iv = seq_iv(5);
        assert_eq!(iv[14], 0);
        assert_eq!(iv[15], 5);
    }

    #[test]
    fn aes128_cbc_decrypt_roundtrip() {
        // Known vector: encrypt with the same primitive then decrypt.
        use aes::cipher::{BlockEncryptMut, KeyIvInit};
        type Enc = cbc::Encryptor<aes::Aes128>;
        let key = [7u8; 16];
        let iv = [1u8; 16];
        let plain = b"0123456789abcdef0123456789abcdef".to_vec();
        let mut buf = plain.clone();
        let mut enc = Enc::new_from_slices(&key, &iv).unwrap();
        for chunk in buf.chunks_exact_mut(16) {
            let block = GenericArray::from_mut_slice(chunk);
            enc.encrypt_block_mut(block);
        }
        let dec = decrypt_segment(&buf, &key, iv);
        assert_eq!(dec, plain);
    }
}
