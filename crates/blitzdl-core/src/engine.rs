//! The download engine.
//!
//! Pipeline for one task:
//! 1. **Probe** — `GET` with `Range: bytes=0-0` to learn total size, whether
//!    the server honours ranges, an `ETag`/`Last-Modified` validator and a
//!    filename hint from `Content-Disposition`.
//! 2. **Plan** — split the file into chunks (never smaller than
//!    `min_chunk_size`), pre-allocate the output file, persist the
//!    `.blitzdl.json` sidecar immediately.
//! 3. **Workers** — one connection per unfinished chunk issuing ranged
//!    `GET`s, each with its own file handle seeking to its own offset, all
//!    sharing one [`Throttle`]. Interrupted chunk bodies are retried with
//!    backoff. `If-Range` makes resumes safe: if the remote file changed,
//!    the worker reports [`Error::ResourceChanged`] and the whole task
//!    restarts from zero (once).
//! 4. **Finalize** — sync, optional checksum verification, sidecar removed.
//!
//! Progress flows out through an unbounded channel as [`EngineEvent`]s;
//! callers cancel via [`CancelToken`]. The sidecar is refreshed every second
//! and on every stop, so an interrupted task can always resume.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE,
    LAST_MODIFIED, RANGE,
};
use reqwest::{Client, Proxy, StatusCode};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::sync::mpsc;

use crate::checksum::ChecksumSpec;
use crate::error::{Error, Result};
use crate::meta::{ChunkState, TaskMeta};
use crate::throttle::Throttle;
use crate::util;

/// Progress sampling period.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(300);
/// Sidecar persistence period.
const META_SAVE_INTERVAL: Duration = Duration::from_secs(1);
/// Retry backoff bounds for transient chunk errors.
const BACKOFF_START: Duration = Duration::from_millis(500);
const BACKOFF_MAX: Duration = Duration::from_secs(8);

// ------------------------------------------- slow-segment rescue policy --
// Spec (2026-12-13, informed by the GPL competitor survey — behavior
// re-implemented from scratch, no code borrowed):

/// Never publish rescue help for a tail smaller than this: below it a new
/// connection costs more than it can amortize.
const RESCUE_MIN_SPAN: u64 = 512 * 1024;
/// Rescue windows per chunk over a task's lifetime (bounded multi-split).
const RESCUE_MAX_PER_CHUNK: u32 = 3;
/// After publishing, the owner waits this long before it may publish
/// again — deliberately ONE TICK longer than `ACCEL_VERIFY_SECS` so the
/// verdict normally lands before the next wave; `try_publish_rescue` also
/// refuses to publish while a window is still under verification, so a
/// delayed tick can never let a second wave precede the verdict.
const RESCUE_REPUBLISH_SECS: u64 = 6;
/// A rescue wave is judged this many seconds after it started.
const ACCEL_VERIFY_SECS: u64 = 5;
/// Speed gain must reach 0.8 × worker gain, else auto-rescue is disabled
/// for the rest of the task (more connections into a saturated pipe only
/// add load).
const ACCEL_GAIN_FACTOR: f64 = 0.8;

/// Sentinel used in progress events when the total size is unknown
/// (server streams without `Content-Length`).
pub const UNKNOWN_SIZE: u64 = u64::MAX;

// ---------------------------------------------------------------- cancel ---

/// Lightweight cooperative cancellation, cheap to clone into every worker.
#[derive(Clone, Debug)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
}

#[derive(Debug)]
struct CancelInner {
    flag: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CancelInner {
                flag: std::sync::atomic::AtomicBool::new(false),
                notify: tokio::sync::Notify::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        self.inner.flag.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.flag.load(Ordering::SeqCst)
    }

    /// Sleep unless cancelled first.
    pub async fn sleep_or_cancelled(&self, duration: Duration) {
        if self.is_cancelled() {
            return;
        }
        let notified = self.inner.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_cancelled() {
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(duration) => {}
            _ = &mut notified => {}
        }
    }
}

// ---------------------------------------------------------------- events ---

/// IP version preference for outgoing connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IpVersion {
    /// Prefer IPv4, fall back to IPv6 (best for networks with broken IPv6
    /// routing — the common cause of "multi-thread downloader crawls").
    #[default]
    V4Preferred,
    /// Prefer IPv6, fall back to IPv4.
    V6Preferred,
    /// Keep the resolver's natural ordering (OS happy-eyeballs).
    Any,
}

impl IpVersion {
    /// Apply the strategy to a `reqwest` builder.
    fn apply(self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        let local: Option<std::net::IpAddr> = match self {
            Self::V4Preferred => Some(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)),
            Self::V6Preferred => Some(std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)),
            Self::Any => None,
        };
        match local {
            Some(ip) => builder.local_address(ip),
            None => builder,
        }
    }
}

/// Per-chunk progress snapshot, streamed with [`EngineEvent::Progress`].
/// Mirrors the BitComet/迅雷 segment view: `start`/`end` map the chunk's
/// slice of the whole file, `downloaded` is how much of it arrived.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ChunkProgress {
    pub index: u32,
    /// Inclusive start offset in the file.
    pub start: u64,
    /// Exclusive end offset in the file.
    pub end: u64,
    pub downloaded: u64,
}

impl ChunkProgress {
    pub fn len(&self) -> u64 {
        self.end - self.start
    }

    /// 0.0..1.0
    pub fn fraction(&self) -> f64 {
        if self.end == self.start {
            1.0
        } else {
            (self.downloaded.min(self.len()) as f64) / (self.len() as f64)
        }
    }
}

/// Task-wide diagnostics surfaced with every [`EngineEvent::Progress`]:
/// how much retry budget the task burned, whether the slow-segment rescue
/// engaged, and whether the gain-verification kill-switch fired. The UI
/// shows these to answer "why is this slow / why did it fail".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineStats {
    /// Transient chunk (or HLS segment) failures that were retried.
    pub retries: u32,
    /// Rescue windows published (slow-chunk re-splits offered to workers).
    pub rescue_published: u32,
    /// Rescue windows a worker claimed and streamed to completion. Zero-byte
    /// failures absorbed by rescue mode do NOT count (the owner covered it).
    pub rescue_hits: u32,
    /// Gain verification failed: auto-rescue disabled for the rest of the
    /// task — extra connections did not pay for themselves.
    pub accel_disabled: bool,
}

/// Shared counters behind [`EngineStats`] — one set per task run. Both the
/// chunked engine and the HLS pipeline count into the same shape so the
/// downstream UI does not care which pipeline produced the events.
#[derive(Debug, Default)]
pub struct TaskStats {
    retries: AtomicU32,
    rescue_published: AtomicU32,
    rescue_hits: AtomicU32,
    accel_disabled: AtomicBool,
}

impl TaskStats {
    pub fn snapshot(&self) -> EngineStats {
        EngineStats {
            retries: self.retries.load(Ordering::Relaxed),
            rescue_published: self.rescue_published.load(Ordering::Relaxed),
            rescue_hits: self.rescue_hits.load(Ordering::Relaxed),
            accel_disabled: self.accel_disabled.load(Ordering::Relaxed),
        }
    }

    /// Count one transient failure that is about to be retried. Used by
    /// pipelines outside this module (HLS segments).
    pub fn add_retry(&self) {
        self.retries.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// Probing the server.
    Resolving,
    /// Server answered; task snapshot (`total` is the planned/known size).
    Resolved {
        filename: String,
        output: String,
        total: u64,
        supports_range: bool,
        resumed: bool,
        threads: u32,
        limit_bps: Option<u64>,
    },
    /// Periodic progress sample (~300ms). `total` is [`UNKNOWN_SIZE`] when
    /// the length is streamed. `chunks` carries the per-segment view.
    Progress {
        downloaded: u64,
        total: u64,
        speed_bps: u64,
        active_workers: u32,
        chunks: Vec<ChunkProgress>,
        /// Task diagnostics (retry budget, rescue activity, accel verdict).
        stats: EngineStats,
    },
    /// Post-download checksum verification started.
    Verifying { algorithm: &'static str },
    /// Task fully succeeded.
    Completed {
        output: String,
        bytes: u64,
        elapsed_ms: u128,
        checksum_ok: bool,
    },
    /// Task stopped by caller (pause / cancel); sidecar kept for resume.
    Stopped { downloaded: u64, total: u64 },
    /// Task failed; sidecar kept when partial progress exists.
    Failed { error: String },
}

/// Convenience wrapper: send an event ignoring a closed channel.
macro_rules! ev_send {
    ($events:expr, $event:expr) => {{
        let _ = $events.send($event);
    }};
}

// -------------------------------------------------------------- options ----

#[derive(Clone, Debug)]
pub struct DownloadOptions {
    /// URL to download. Relink (“换源续传”) may replace it on a paused/failed
    /// task — the sidecar's URL is rewritten on the next save.
    pub url: String,
    /// Output path. If `output_is_dir`, the resolved filename is appended.
    pub output: PathBuf,
    pub output_is_dir: bool,
    /// Concurrent connections per task. Clamped by `min_chunk_size`.
    pub threads: u32,
    /// Minimum bytes per chunk. Default 1 MiB.
    pub min_chunk_size: u64,
    /// Per-task speed limit in bytes/s (ignored when `shared_throttle` set).
    pub speed_limit_bps: Option<u64>,
    /// A bucket shared across tasks (batch / global limit in the GUI).
    pub shared_throttle: Option<Throttle>,
    /// Extra request headers (e.g. `Authorization: Bearer ...`).
    pub headers: Vec<(String, String)>,
    pub user_agent: String,
    /// `http://`, `https://` or `socks5://` proxy URL.
    pub proxy: Option<String>,
    /// IP strategy for dialing. Many home/office networks have broken IPv6
    /// routes to some CDNs (e.g. gvt1): the AAAA record resolves, TCP
    /// connects, but throughput collapses to KB/s. Default prefers IPv4.
    pub ip_version: IpVersion,
    pub checksum: Option<ChecksumSpec>,
    /// Try to resume from the `.blitzdl.json` sidecar when present.
    pub try_resume: bool,
    /// Max retries per chunk on transient failures.
    pub max_retries: u32,
    pub connect_timeout: Duration,
    /// Total-time budget per request (generous: body streaming may take long).
    pub request_timeout: Duration,
    /// Allow the managed yt-dlp fallback when a URL turns out to be a video
    /// page with no media link in its markup (auto-downloads the binary).
    pub allow_ytdlp: bool,
    /// Relink only: adopt saved progress even when the sidecar's validator
    /// (ETag/Last-Modified) differs from the new URL's probe. Must ONLY be
    /// set on an explicit user-confirmed URL switch to a mirror of the same
    /// file — a normal resume keeps strict validator equality.
    pub allow_validator_change: bool,
    /// `Some(true/false)` — explicit per-task choice (UI checkbox / CLI
    /// flag). `None` — follow the caller's global default; the engine treats
    /// `None` as `false`.
    pub preserve_mtime: Option<bool>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            url: String::new(),
            output: PathBuf::new(),
            output_is_dir: false,
            threads: 8,
            min_chunk_size: 1024 * 1024,
            speed_limit_bps: None,
            shared_throttle: None,
            headers: Vec::new(),
            user_agent: format!("blitzdl/{}", env!("CARGO_PKG_VERSION")),
            proxy: None,
            ip_version: IpVersion::V4Preferred,
            checksum: None,
            try_resume: true,
            max_retries: 10,
            connect_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(60),
            allow_ytdlp: true,
            allow_validator_change: false,
            preserve_mtime: None,
        }
    }
}

impl DownloadOptions {
    pub fn new(url: impl Into<String>, output: impl Into<PathBuf>) -> Result<Self> {
        let mut opts = Self::default();
        opts.url = url.into();
        let out = output.into();
        // Directory semantics: an existing directory, or a not-yet-existing
        // path without a file extension gets created and treated as one.
        let looks_like_dir = out.is_dir() || (!out.exists() && out.extension().is_none());
        if looks_like_dir && !out.is_dir() {
            std::fs::create_dir_all(&out)?;
        }
        opts.output_is_dir = looks_like_dir;
        opts.output = out;
        if opts.url.is_empty() {
            return Err(Error::InvalidUrl("empty URL".into()));
        }
        reqwest::Url::parse(&opts.url).map_err(|_| Error::InvalidUrl(opts.url.clone()))?;
        Ok(opts)
    }
}

// --------------------------------------------------------------- outcome ---

#[derive(Debug, Clone)]
pub enum Outcome {
    Completed {
        output: PathBuf,
        bytes: u64,
        checksum_ok: bool,
    },
    /// Paused/cancelled by the caller; sidecar kept, resume possible.
    Stopped {
        output: PathBuf,
        downloaded: u64,
        total: u64,
    },
}

// ---------------------------------------------------------------- probe ----

#[derive(Debug, Clone)]
struct Probe {
    total: Option<u64>,
    supports_range: bool,
    validator: Option<String>,
    filename: Option<String>,
    /// Raw `Last-Modified` header (IMF-fixdate), used to restore the file's
    /// server-side mtime when the task opts in (`preserve_mtime`).
    last_modified: Option<String>,
}

fn strong_validator(headers: &HeaderMap) -> Option<String> {
    // If-Range accepts a strong ETag or the Last-Modified date.
    if let Some(etag) = headers.get(ETAG) {
        let s = etag.to_str().ok()?.trim();
        if !s.is_empty() && !s.starts_with("W/") {
            return Some(s.to_string());
        }
    }
    headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_total_from_content_range(value: &str) -> Option<u64> {
    // "bytes 0-0/12345678" — the total may also be "*"
    let after_slash = value.rsplit('/').next()?.trim();
    if after_slash == "*" {
        None
    } else {
        after_slash.parse().ok()
    }
}

pub(crate) fn build_client(opts: &DownloadOptions) -> Result<Client> {
    // Connection pool sizing is THE critical knob for a multithreaded
    // downloader: reqwest/hyper's default allows only 2 idle connections
    // per host, and - worse - concurrent requests beyond that serialize.
    // With 16 chunk workers on one host this would funnel down to ~2
    // live connections; on high-RTT throttled links (gvt1 etc.) that
    // means a few KB/s per stream instead of a full stream each.
    let conns = opts.threads.clamp(1, 256) as usize;
    let mut builder = Client::builder()
        .user_agent(&opts.user_agent)
        .connect_timeout(opts.connect_timeout)
        .read_timeout(opts.request_timeout)
        // Force HTTP/1.1: with HTTP/2 every ranged request multiplexes onto
        // ONE TCP connection, so N "threads" share one congestion window —
        // on throttled/lossy links (gvt1 etc.) this collapses throughput.
        // HTTP/1.1 gives each chunk worker its own connection and window.
        .http1_only()
        .pool_max_idle_per_host(conns)
        .pool_idle_timeout(std::time::Duration::from_secs(90));
    builder = opts.ip_version.apply(builder);
    if let Some(proxy) = &opts.proxy {
        let proxy = Proxy::all(proxy).map_err(|_| Error::BadProxy(proxy.clone()))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder.build()?)
}

fn apply_headers(
    mut req: reqwest::RequestBuilder,
    opts: &DownloadOptions,
) -> Result<reqwest::RequestBuilder> {
    for (k, v) in &opts.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    Ok(req)
}

/// True when the response carries `cf-mitigated: challenge` — a
/// human-verification wall (Cloudflare or similar). BlitzDL detects but
/// never bypasses it (same compliance line as web_fetch): the request is a
/// permanent failure and must not burn the retry budget.
pub(crate) fn cf_challenge(headers: &HeaderMap) -> bool {
    headers
        .get("cf-mitigated")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().eq_ignore_ascii_case("challenge"))
        .unwrap_or(false)
}

async fn probe_target(client: &Client, opts: &DownloadOptions) -> Result<Probe> {
    let req = apply_headers(
        client
            .get(&opts.url)
            .header(RANGE, "bytes=0-0")
            // Never negotiate compression on the probe: a compressed 200
            // body would make Content-Length unusable for sizing.
            .header(reqwest::header::ACCEPT_ENCODING, "identity"),
        opts,
    )?;
    let resp = req.send().await?;
    let status = resp.status();
    let h = resp.headers().clone();
    // A human-verification wall must be recognized regardless of the status
    // code — CDNs answer it with 403 (and sometimes 200 interstitials).
    if cf_challenge(&h) {
        return Err(Error::BlockedByChallenge);
    }

    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        // Some servers reject a 0-byte probe; retry as a plain GET.
        return probe_plain(client, opts).await;
    }
    if !status.is_success() {
        return Err(resp.error_for_status().unwrap_err().into());
    }

    drop(resp);
    let probe = classify_headers(&h, status == StatusCode::PARTIAL_CONTENT);
    Ok(probe)
}

/// Plain `GET` probe (no Range header): used when a server chokes on
/// `bytes=0-0` or when re-classifying is needed.
async fn probe_plain(client: &Client, opts: &DownloadOptions) -> Result<Probe> {
    let req = apply_headers(client.get(&opts.url), opts)?;
    let resp = req.send().await?;
    let status = resp.status();
    let h = resp.headers().clone();
    if cf_challenge(&h) {
        return Err(Error::BlockedByChallenge);
    }
    if !status.is_success() {
        return Err(resp.error_for_status().unwrap_err().into());
    }
    drop(resp);
    Ok(classify_headers(&h, false))
}

fn classify_headers(h: &HeaderMap, saw_206: bool) -> Probe {
    let filename = h
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(util::filename_from_content_disposition);
    let validator = strong_validator(h);

    let total = if saw_206 {
        h.get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_total_from_content_range)
    } else {
        None
    }
    .or_else(|| {
        h.get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
    });

    let supports_range = saw_206;
    let last_modified = h
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Probe {
        total,
        supports_range,
        validator,
        filename,
        last_modified,
    }
}

/// Public probe result: everything a caller needs to pre-check a URL before
/// switching a paused task onto it (relink 换源续传).
#[derive(Debug, Clone)]
pub struct UrlProbe {
    /// Reported total size (`None` when the server streams without length).
    pub total: Option<u64>,
    /// Whether the server honours `Range` requests (resumable).
    pub supports_range: bool,
    /// Strong validator (ETag / Last-Modified) for `If-Range` on the new URL.
    pub validator: Option<String>,
}

/// Probe a URL without starting a download: `Range: bytes=0-0` first with a
/// plain-GET fallback, same header classification (and `cf-mitigated`
/// detection) as the engine's own probe.
pub async fn probe_url(opts: &DownloadOptions) -> Result<UrlProbe> {
    let mut o = opts.clone();
    o.threads = 1; // one-shot probe: keep the connection pool tiny
    let client = build_client(&o)?;
    let probe = probe_target(&client, &o).await?;
    Ok(UrlProbe {
        total: probe.total,
        supports_range: probe.supports_range,
        validator: probe.validator,
    })
}

// -------------------------------------------------------------- shared ctx --

struct SharedCtx {
    chunks: Mutex<Vec<ChunkState>>,
    downloaded: AtomicU64,
    active_workers: AtomicU32,
    /// Slow-segment rescue windows: (chunk_idx, from_offset). A worker that
    /// finishes its own chunk claims one and downloads the remainder of
    /// that chunk in parallel with (not instead of) the slow owner.
    rescue: Mutex<Vec<RescueWindow>>,
    /// Rescue windows published per chunk so far (bounded multi-split).
    rescue_budget: Mutex<Vec<u32>>,
    /// Rescue workers currently running; capped by `rescue_cap` so the
    /// worst case stays at ~2× the task's connection budget.
    rescue_active: AtomicU32,
    /// Gain-verification state (see `rescue_gain_ok`).
    accel: Mutex<AccelState>,
    /// Upper bound for concurrently running rescue workers.
    rescue_cap: u32,
    /// Set when an owner worker hits a hard (non-cancel) failure: idle
    /// workers waiting for rescue windows must exit promptly, otherwise the
    /// failed chunk never completes and the task can never join its handles.
    hard_failure: AtomicBool,
    /// Output file name for logging (never the URL — it may carry tokens).
    filename: String,
    /// Task-wide diagnostics counters, mirrored to `Progress` events.
    stats: TaskStats,
}

/// One rescue window: work on chunk `idx` from byte `from` (relative to the
/// chunk start), shared cursor with the slow owner — whoever is ahead wins.
#[derive(Debug, Clone, Copy)]
struct RescueWindow {
    idx: usize,
    from: u64,
}

/// Kill-switch bookkeeping for the rescue gain verification. The publishing
/// worker only knows the worker count; the ticker (which owns the speed
/// EMA) converts `pending_arm` into a full baseline on its next tick.
#[derive(Default)]
struct AccelState {
    /// A wave already failed verification: publish no further windows.
    disabled: bool,
    /// Worker count at the moment the first window of a wave published.
    pending_arm: Option<u32>,
    /// Baseline of the wave currently under verification.
    armed: Option<AccelBaseline>,
}

struct AccelBaseline {
    workers: u32,
    bytes: u64,
    bps: f64,
    at: Instant,
}

impl SharedCtx {
    fn update_chunk(&self, idx: usize, downloaded: u64) {
        let mut chunks = self.chunks.lock().unwrap();
        if let Some(c) = chunks.get_mut(idx) {
            if c.downloaded < downloaded {
                c.downloaded = downloaded;
            }
        }
    }

    /// Pop the next rescue window. Windows on already-completed chunks are
    /// discarded. The returned `from` is deliberately NOT validated against
    /// the live cursor: the owner keeps advancing, so a published window is
    /// always slightly behind by claim time — the claimer re-bases it
    /// instead of throwing useful work away.
    fn take_rescue(&self) -> Option<RescueWindow> {
        let chunks = self.chunks.lock().unwrap();
        let mut rescue = self.rescue.lock().unwrap();
        while let Some(w) = rescue.first().copied() {
            rescue.remove(0);
            let done = match chunks.get(w.idx) {
                Some(c) => c.downloaded >= c.len(),
                None => true,
            };
            if !done {
                return Some(w);
            }
        }
        None
    }

    fn snapshot(&self) -> Vec<ChunkState> {
        self.chunks.lock().unwrap().clone()
    }

    /// True while some chunk still has bytes to fetch.
    fn has_unfinished(&self) -> bool {
        self.chunks.lock().unwrap().iter().any(|c| c.downloaded < c.len())
    }

    fn accel_disabled(&self) -> bool {
        self.accel.lock().unwrap().disabled
    }

    /// Publish one rescue window for chunk `idx` if every gate allows it:
    /// the gain-verification kill-switch, the per-chunk budget, and the
    /// span floor. `from` should be the shared cursor so the window is not
    /// born stale. Arms gain verification for the wave on first publish.
    fn try_publish_rescue(&self, idx: usize, from: u64, span: u64) -> Option<u32> {
        {
            let mut accel = self.accel.lock().unwrap();
            if accel.disabled {
                return None;
            }
            // One wave at a time: the verdict on the window under
            // verification must land before another may publish. The verdict
            // rides the 300 ms ticker and `MissedTickBehavior::Delay`, so a
            // stalled tick can push it past the 6 s republish cooldown; the
            // cooldown alone (0.9 s margin) does not stop a second useless
            // wave from slipping in on a loaded runner.
            if accel.pending_arm.is_some() || accel.armed.is_some() {
                return None;
            }
            accel.pending_arm = Some(self.active_workers.load(Ordering::SeqCst));
        }
        let mut budget = self.rescue_budget.lock().unwrap();
        if !budget.get(idx).is_some_and(|&n| n < RESCUE_MAX_PER_CHUNK) {
            return None;
        }
        budget[idx] += 1;
        self.stats.rescue_published.fetch_add(1, Ordering::Relaxed);
        let wave = budget[idx];
        drop(budget);
        self.rescue.lock().unwrap().push(RescueWindow { idx, from });
        log::info!(
            "慢段救援：{} 分片 #{idx} 第 {wave} 次切分（自 {from}，剩 {span} B）",
            self.filename
        );
        Some(wave)
    }
}

/// Gain-verification verdict: should auto-rescue stay enabled after a wave
/// was measured `ACCEL_VERIFY_SECS` in? Returns false only when the extra
/// connections clearly failed to pay for themselves.
fn rescue_gain_ok(baseline_bps: f64, wave_bps: f64, baseline_workers: u32, wave_workers: u32) -> bool {
    // No new connections to judge, or no prior movement to compare with.
    if baseline_workers == 0 || wave_workers <= baseline_workers || baseline_bps <= 0.0 {
        return true;
    }
    let worker_gain = (wave_workers - baseline_workers) as f64 / baseline_workers as f64;
    let speed_gain = (wave_bps - baseline_bps) / baseline_bps;
    speed_gain >= ACCEL_GAIN_FACTOR * worker_gain
}

struct ActiveGuard(Arc<SharedCtx>);
impl ActiveGuard {
    /// Count this streaming connection. Every `run_one_chunk_from` — owner
    /// OR rescue — must hold one guard, so `active_workers` means "live
    /// connections transferring bytes", the number the gain verification
    /// compares waves against.
    fn new(ctx: Arc<SharedCtx>) -> Self {
        ctx.active_workers.fetch_add(1, Ordering::SeqCst);
        Self(ctx)
    }
}
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active_workers.fetch_sub(1, Ordering::SeqCst);
    }
}

// ------------------------------------------------------------- main entry ---

/// Unified task entry: routes HLS playlists to the HLS pipeline, everything
/// else to the chunked file engine. URLs that look like web pages (video
/// sites, embed pages) are resolved first — HTML sniffing, then the managed
/// yt-dlp fallback when `opts.allow_ytdlp`.
pub async fn run_task(
    opts: &DownloadOptions,
    events: mpsc::UnboundedSender<EngineEvent>,
    cancel: CancelToken,
) -> Result<Outcome> {
    if crate::hls::is_hls_url(&opts.url) {
        return crate::hls::run_hls_download(opts, events, cancel).await;
    }
    // Anything with a normal file extension goes straight to the file
    // engine — no probe wasted on obvious downloads.
    if !url_needs_resolving(&opts.url) {
        return run_download(opts, events, cancel).await;
    }
    let media = crate::sniff::resolve_media(opts, opts.allow_ytdlp).await?;
    let mut resolved = opts.clone();
    resolved.url = media.url;
    if media.is_hls {
        crate::hls::run_hls_download(&resolved, events, cancel).await
    } else {
        run_download(&resolved, events, cancel).await
    }
}

/// True when the URL may be a web page rather than a direct file:
/// page-ish extensions (.html/.php/…) or **no** extension at all — many
/// video sites and CDN links hide real names behind query strings, and
/// `resolve_media` distinguishes them via the Content-Type probe.
fn url_needs_resolving(url: &str) -> bool {
    // Judge by the URL PATH only — a bare `https://site.com` must not
    // mistake the TLD dot for a file extension.
    let path = match reqwest::Url::parse(url) {
        Ok(u) => u.path().to_string(),
        Err(_) => url
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_string(),
    };
    let Some(dot) = path.rfind('.') else {
        return true; // no extension: page or CDN link
    };
    if path[dot + 1..].len() > 8
        || !path[dot + 1..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric())
    {
        return true; // not a plain extension → treat as unknown
    }
    let ext = path[dot + 1..].to_ascii_lowercase();
    matches!(ext.as_str(), "html" | "htm" | "php" | "asp" | "aspx" | "jsp")
}

/// Run a full download task to completion / stop / failure.
///
/// Never writes to stdout — everything is reported via `events`.
pub async fn run_download(
    opts: &DownloadOptions,
    events: mpsc::UnboundedSender<EngineEvent>,
    cancel: CancelToken,
) -> Result<Outcome> {
    ev_send!(events, EngineEvent::Resolving);
    let started = Instant::now();
    let client = build_client(opts)?;
    let mut probe = probe_target(&client, opts).await?;

    // Resolve the output file path.
    let url_name = reqwest::Url::parse(&opts.url)
        .ok()
        .and_then(|u| util::filename_from_url(&u));
    let filename_hint = probe.filename.clone().or(url_name);
    let output = if opts.output_is_dir {
        util::resolve_output(
            &opts.output,
            filename_hint.as_deref().or(Some("download.bin")),
            true,
        )
    } else {
        opts.output.clone()
    };
    let filename = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download.bin".into());

    // Throttle resolution: shared bucket wins over per-task limit.
    let throttle = match &opts.shared_throttle {
        Some(t) => t.clone(),
        None => match opts.speed_limit_bps {
            Some(bps) if bps > 0 => Throttle::with_rate(bps),
            _ => Throttle::unlimited(),
        },
    };
    let limit_bps = if throttle.is_unlimited() {
        None
    } else {
        Some(throttle.rate_bps())
    };

    // ---- Case A: unknown length → streamed single connection, no chunks ----
    if probe.total.is_none() {
        ev_send!(
            events,
            EngineEvent::Resolved {
                filename: filename.clone(),
                output: output.display().to_string(),
                total: UNKNOWN_SIZE,
                supports_range: false,
                resumed: false,
                threads: 1,
                limit_bps,
            }
        );
        let stream_stats = TaskStats::default();
        match stream_without_length(&client, opts, &output, &throttle, &cancel, &events, &stream_stats)
            .await
        {
            Ok(bytes) => {
                let checksum_ok = finalize_and_complete(
                    opts,
                    &events,
                    &output,
                    bytes,
                    started,
                    false,
                    probe.last_modified.as_deref(),
                )
                .await?;
                return Ok(Outcome::Completed {
                    output,
                    bytes,
                    checksum_ok,
                });
            }
            Err(Error::Cancelled) => {
                let downloaded = file_size(&output).await.unwrap_or(0);
                ev_send!(
                    events,
                    EngineEvent::Stopped {
                        downloaded,
                        total: downloaded, // unknown; report what exists
                    }
                );
                return Ok(Outcome::Stopped {
                    output,
                    downloaded,
                    total: downloaded,
                });
            }
            Err(e) => {
                ev_send!(events, EngineEvent::Failed { error: e.to_string() });
                return Err(e);
            }
        }
    }

    // ---- Case B: zero-byte remote resource -------------------------------
    if probe.total == Some(0) {
        tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&output)
            .await?
            .sync_all()
            .await?;
        TaskMeta::remove_for(&output);
        ev_send!(
            events,
            EngineEvent::Resolved {
                filename,
                output: output.display().to_string(),
                total: 0,
                supports_range: probe.supports_range,
                resumed: false,
                threads: 0,
                limit_bps,
            }
        );
        let checksum_ok = finalize_and_complete(
            opts,
            &events,
            &output,
            0,
            started,
            true,
            probe.last_modified.as_deref(),
        )
        .await?;
        return Ok(Outcome::Completed {
            output,
            bytes: 0,
            checksum_ok,
        });
    }

    // ---- Case C: chunked (ranged or single) download ----------------------
    // Candidate resume meta (used only on the first loop iteration).
    let mut resume_meta: Option<TaskMeta> = if opts.try_resume {
        let path = TaskMeta::sidecar_for(&output);
        if path.exists() {
            let raw = tokio::fs::read_to_string(&path).await.unwrap_or_default();
            TaskMeta::parse_and_validate(&raw).ok()
        } else {
            None
        }
    } else {
        None
    };

    let mut restarted_once = false;
    loop {
        // (Re-)fetch the size: a restart re-probes because the remote
        // resource may have changed size.
        let Some(total) = probe.total else {
            let err = Error::Other(anyhow::anyhow!(
                "resource changed to a stream without length after restart"
            ));
            ev_send!(events, EngineEvent::Failed { error: err.to_string() });
            return Err(err);
        };

        // Adopt saved progress only when it matches the current resource:
        // same total, same validator, both sides support ranges, no holes.
        // A relink (“换源续传”) deliberately switches URLs to a mirror of the
        // same file: with `allow_validator_change` the validator equality is
        // waived (size/range/file checks still apply), and the very next
        // sidecar save records the new URL + validator.
        let mut chunks: Option<Vec<ChunkState>> = None;
        if let Some(m) = resume_meta.take() {
            if m.total_size == total
                && (m.validator == probe.validator || opts.allow_validator_change)
                && m.supports_range
                && probe.supports_range
                && !m.stream_without_length
                && !m.chunks.is_empty()
                && m.chunks.iter().all(|c| c.downloaded <= c.len())
                && file_size(&output).await == Some(total)
            {
                chunks = Some(m.chunks);
            }
        }

        let resumed = chunks.is_some();
        if !resumed {
            // Fresh plan (and pre-allocated file).
            let planned = if probe.supports_range {
                TaskMeta::plan_chunks(total, opts.threads, opts.min_chunk_size)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let fresh = if planned.is_empty() {
                vec![ChunkState {
                    start: 0,
                    end: total,
                    downloaded: 0,
                }]
            } else {
                planned
            };
            let f = tokio::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&output)
                .await?;
            f.set_len(total).await?;
            f.sync_all().await?;
            chunks = Some(fresh);
        }
        let chunks = chunks.expect("chunks must be planned by now");

        ev_send!(
            events,
            EngineEvent::Resolved {
                filename: filename.clone(),
                output: output.display().to_string(),
                total,
                supports_range: probe.supports_range,
                resumed,
                threads: chunks.len().max(1) as u32,
                limit_bps,
            }
        );

        // Persist the sidecar immediately so an early crash stays resumable.
        let proto = build_meta(opts, &output, total, probe.supports_range, probe.validator.as_deref(), &chunks);
        let _ = proto.save_for(&output);

        let ctx = Arc::new(SharedCtx {
            chunks: Mutex::new(chunks.clone()),
            downloaded: AtomicU64::new(chunks.iter().map(|c| c.downloaded).sum()),
            active_workers: AtomicU32::new(0),
            rescue: Mutex::new(Vec::new()),
            rescue_budget: Mutex::new(vec![0; chunks.len()]),
            rescue_active: AtomicU32::new(0),
            accel: Mutex::new(AccelState::default()),
            rescue_cap: chunks.len().max(1) as u32,
            hard_failure: AtomicBool::new(false),
            filename: output
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            stats: TaskStats::default(),
        });

        let ticker = spawn_ticker(
            Arc::clone(&ctx),
            events.clone(),
            total,
            proto,
            output.clone(),
        );

        let mut handles = Vec::new();
        let slow_rescue_enabled = opts.threads >= 2 && probe.supports_range;
        for (idx, chunk) in chunks.iter().enumerate() {
            if chunk.is_done() {
                continue;
            }
            // No manual count here: the worker's ActiveGuard counts it from
            // its first streaming request until it goes idle claiming windows.
            handles.push(tokio::spawn(run_chunk_worker(
                idx,
                client.clone(),
                opts.clone(),
                output.clone(),
                throttle.clone(),
                cancel.clone(),
                Arc::clone(&ctx),
                probe.validator.clone(),
                slow_rescue_enabled,
            )));
        }

        let mut resource_changed = false;
        let mut first_err: Option<Error> = None;
        for h in handles {
            match h.await {
                Ok(Ok(())) => {}
                Ok(Err(Error::ResourceChanged)) => resource_changed = true,
                Ok(Err(Error::Cancelled)) => {}
                Ok(Err(e)) => {
                    first_err.get_or_insert(e);
                }
                Err(join) => {
                    first_err.get_or_insert(Error::Other(anyhow::anyhow!(
                        "worker panicked: {join}"
                    )));
                }
            }
        }
        ticker.abort();

        let final_chunks = ctx.snapshot();
        let downloaded = final_chunks.iter().map(|c| c.downloaded).sum();

        // Terminal: cancelled → keep progress, report stop.
        if cancel.is_cancelled() {
            let meta = build_meta(
                opts, &output, total, probe.supports_range, probe.validator.as_deref(),
                &final_chunks,
            );
            let _ = meta.save_for(&output);
            ev_send!(events, EngineEvent::Stopped { downloaded, total });
            return Ok(Outcome::Stopped {
                output,
                downloaded,
                total,
            });
        }

        // Remote resource changed under a resume: restart from zero, once,
        // with a fresh probe (size may have changed too).
        if resource_changed && !restarted_once {
            restarted_once = true;
            TaskMeta::remove_for(&output);
            probe = probe_target(&client, opts).await?;
            continue;
        }

        // Terminal: worker failure → keep sidecar when partial progress.
        if let Some(err) = first_err {
            if downloaded > 0 {
                let meta = build_meta(
                    opts, &output, total, probe.supports_range, probe.validator.as_deref(),
                    &final_chunks,
                );
                let _ = meta.save_for(&output);
            }
            ev_send!(events, EngineEvent::Failed { error: err.to_string() });
            return Err(err);
        }

        let all_done =
            !final_chunks.is_empty() && final_chunks.iter().all(ChunkState::is_done);
        if !all_done {
            let meta = build_meta(
                opts, &output, total, probe.supports_range, probe.validator.as_deref(),
                &final_chunks,
            );
            let _ = meta.save_for(&output);
            let err = Error::Other(anyhow::anyhow!(
                "transfer ended early: {downloaded}/{total} bytes received"
            ));
            ev_send!(events, EngineEvent::Failed { error: err.to_string() });
            return Err(err);
        }

        let checksum_ok = finalize_and_complete(
            opts,
            &events,
            &output,
            total,
            started,
            true,
            probe.last_modified.as_deref(),
        )
        .await?;
        return Ok(Outcome::Completed {
            output,
            bytes: total,
            checksum_ok,
        });
    }
}

// -------------------------------------------------------------- helpers ----

async fn file_size(path: &Path) -> Option<u64> {
    tokio::fs::metadata(path).await.ok().map(|m| m.len())
}

#[allow(clippy::too_many_arguments)]
fn build_meta(
    opts: &DownloadOptions,
    output: &Path,
    total: u64,
    supports_range: bool,
    validator: Option<&str>,
    chunks: &[ChunkState],
) -> TaskMeta {
    TaskMeta {
        version: crate::meta::META_VERSION,
        url: opts.url.clone(),
        output: output.display().to_string(),
        total_size: total,
        supports_range,
        stream_without_length: false,
        validator: validator.map(str::to_owned),
        chunks: chunks.to_vec(),
        updated_at: unix_now(),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// True for Windows lock errors an antivirus scanner causes while it
/// inspects a file that was just written: ERROR_SHARING_VIOLATION (32)
/// and ERROR_ACCESS_DENIED (5).
fn is_transient_lock(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32) | Some(5))
}

/// Sync the output, run the optional checksum verification, remove the
/// sidecar and emit `Completed`.
async fn finalize_and_complete(
    opts: &DownloadOptions,
    events: &mpsc::UnboundedSender<EngineEvent>,
    output: &Path,
    bytes: u64,
    started: Instant,
    remove_sidecar: bool,
    last_modified: Option<&str>,
) -> Result<bool> {
    // Windows: antivirus real-time protection briefly holds the freshly
    // written file (os error 32 / 5). Retry for a few seconds instead of
    // failing an otherwise complete download.
    let mut attempt = 0u32;
    loop {
        let res = async {
            let f = tokio::fs::OpenOptions::new().write(true).open(output).await?;
            f.sync_all().await
        }
        .await;
        match res {
            Ok(()) => break,
            Err(e) if is_transient_lock(&e) && attempt < 24 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }

    let mut checksum_ok = true;
    if let Some(spec) = &opts.checksum {
        ev_send!(
            events,
            EngineEvent::Verifying {
                algorithm: spec.algorithm_name(),
            }
        );
        let path = output.to_path_buf();
        let expected = spec.expected.clone();
        let spec = spec.clone();
        let verdict = tokio::task::spawn_blocking(move || spec.verify_file(&path))
            .await
            .map_err(|e| Error::Other(anyhow::anyhow!("verify task panicked: {e}")))??;
        match verdict {
            Ok(()) => checksum_ok = true,
            Err(actual) => {
                let err = Error::ChecksumMismatch {
                    expected,
                    actual,
                };
                ev_send!(events, EngineEvent::Failed { error: err.to_string() });
                return Err(err);
            }
        }
    }

    if remove_sidecar {
        TaskMeta::remove_for(output);
    }
    apply_server_mtime(opts, output, last_modified);
    ev_send!(
        events,
        EngineEvent::Completed {
            output: output.display().to_string(),
            bytes,
            elapsed_ms: started.elapsed().as_millis(),
            checksum_ok,
        }
    );
    Ok(checksum_ok)
}

/// Restore the output's mtime from the server's `Last-Modified` when the
/// task opted in. Best-effort: an unparseable date or a failed write only
/// logs at debug level and never fails the completed download.
fn apply_server_mtime(opts: &DownloadOptions, output: &Path, last_modified: Option<&str>) {
    if !opts.preserve_mtime.unwrap_or(false) {
        return;
    }
    let Some(raw) = last_modified else {
        return;
    };
    let parsed = httpdate::parse_http_date(raw);
    if parsed.is_err() {
        log::debug!("{}：Last-Modified 无法解析，保留本地修改时间（{raw}）", output.display());
        return;
    }
    let result = std::fs::OpenOptions::new()
        .write(true)
        .open(output)
        .and_then(|f| f.set_modified(parsed.unwrap()));
    if let Err(e) = result {
        log::debug!("{}：设置修改时间失败：{e}", output.display());
    }
}

fn spawn_ticker(
    ctx: Arc<SharedCtx>,
    events: mpsc::UnboundedSender<EngineEvent>,
    total: u64,
    mut meta: TaskMeta,
    output: PathBuf,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(PROGRESS_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Sum of per-chunk shared cursors — NOT the raw write counter: a
        // rescue worker and the slow owner may write overlapping bytes, and
        // counting both would inflate progress (and the gain-verification
        // baseline) by the duplicated work.
        let mut last_bytes = ctx.snapshot().iter().map(|c| c.downloaded).sum::<u64>();
        let mut last_t = Instant::now();
        let mut speed_ema: f64 = 0.0;
        let mut last_save = Instant::now() - META_SAVE_INTERVAL; // save soon
        loop {
            interval.tick().await;
            let chunks_state = ctx.snapshot();
            let downloaded = chunks_state.iter().map(|c| c.downloaded).sum::<u64>();
            let now = Instant::now();
        let speed = ((downloaded.saturating_sub(last_bytes)) as f64
            / now.duration_since(last_t).as_secs_f64().max(1e-9)) as u64;
        last_bytes = downloaded;
        last_t = now;

        // EMA of tick speed — the pre-wave baseline for gain verification.
        speed_ema = if speed_ema <= 0.0 {
            speed as f64
        } else {
            speed_ema * 0.6 + speed as f64 * 0.4
        };

        // Rescue gain verification (spec 2026-12-13): ACCEL_VERIFY_SECS after
        // a wave started, its speed gain must reach 0.8 × its worker gain,
        // otherwise auto-rescue is disabled for the rest of the task — more
        // connections into a saturated pipe only add load.
        {
            let mut accel = ctx.accel.lock().unwrap();
            if !accel.disabled {
                // Measure an armed wave whose verification window elapsed.
                // Copy the baseline out first so the borrow ends before any
                // mutation below.
                let measured: Option<(u32, f64, u32, f64)> = match &accel.armed {
                    Some(base)
                        if now.duration_since(base.at).as_secs_f64()
                            >= ACCEL_VERIFY_SECS as f64 =>
                    {
                        let workers_now = ctx.active_workers.load(Ordering::Relaxed);
                        let elapsed = now.duration_since(base.at).as_secs_f64().max(1e-6);
                        let wave_bps = downloaded.saturating_sub(base.bytes) as f64 / elapsed;
                        Some((base.workers, base.bps, workers_now, wave_bps))
                    }
                    _ => None,
                };
                if let Some((base_workers, base_bps, workers_now, wave_bps)) = measured {
                    if !rescue_gain_ok(base_bps, wave_bps, base_workers, workers_now) {
                        accel.disabled = true;
                        ctx.stats.accel_disabled.store(true, Ordering::Relaxed);
                        log::info!(
                            "慢段救援：{} 加速收益不足（连接 {:+.0}%，速度 {:+.0}%），本任务停发新救援窗口",
                            ctx.filename,
                            (workers_now as f64 - base_workers as f64) / base_workers as f64
                                * 100.0,
                            (wave_bps - base_bps) / base_bps * 100.0
                        );
                    }
                    accel.armed = None; // re-arm when the next wave publishes
                } else if accel.armed.is_none() {
                    if let Some(workers) = accel.pending_arm.take() {
                        accel.armed = Some(AccelBaseline {
                            workers,
                            bytes: downloaded,
                            bps: speed_ema,
                            at: now,
                        });
                    }
                }
            }
        }

        let chunks: Vec<ChunkProgress> = chunks_state
                .iter()
                .enumerate()
                .map(|(i, c)| ChunkProgress {
                    index: i as u32,
                    start: c.start,
                    end: c.end,
                    downloaded: c.downloaded,
                })
                .collect();
            ev_send!(
                events,
                EngineEvent::Progress {
                    downloaded,
                    total,
                    speed_bps: speed,
                    active_workers: ctx.active_workers.load(Ordering::Relaxed),
                    chunks,
                    stats: ctx.stats.snapshot(),
                }
            );
            if now.duration_since(last_save) >= META_SAVE_INTERVAL {
                last_save = now;
                meta.chunks = chunks_state;
                meta.updated_at = unix_now();
                let _ = meta.save_for(&output);
            }
        }
    })
}

/// Stream a server response of unknown length straight to disk. Retries
/// restart the stream from zero (no ranges available). No sidecar is written
/// for such tasks — resume is impossible without ranges.
async fn stream_without_length(
    client: &Client,
    opts: &DownloadOptions,
    output: &Path,
    throttle: &Throttle,
    cancel: &CancelToken,
    events: &mpsc::UnboundedSender<EngineEvent>,
    stats: &TaskStats,
) -> Result<u64> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(output)
        .await?;
    let mut downloaded: u64;
    let mut retries = 0u32;
    let mut backoff = BACKOFF_START;

    'attempt: loop {
        let req = apply_headers(client.get(&opts.url), opts)?;
        let resp = req.send().await?;
        let status = resp.status();
        if cf_challenge(resp.headers()) {
            return Err(Error::BlockedByChallenge);
        }
        if status.is_server_error() {
            retries += 1;
            stats.retries.fetch_add(1, Ordering::Relaxed);
            log::debug!(
                "{}：连接重试 {retries}/{}（服务端 {status}）",
                opts.output.display(),
                opts.max_retries
            );
            if retries > opts.max_retries {
                return Err(Error::Other(anyhow::anyhow!(
                    "server returned {status} repeatedly"
                )));
            }
            cancel.sleep_or_cancelled(backoff).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
            continue 'attempt;
        }
        if !status.is_success() {
            return Err(resp.error_for_status().unwrap_err().into());
        }

        file.set_len(0).await?; // retries start over
        downloaded = 0;
        let mut stream = resp.bytes_stream();
        let mut last_emit = Instant::now();
        let mut last_bytes = 0u64;
        let mut last_t = Instant::now();

        loop {
            let item = tokio::select! {
                next = stream.next() => next,
            };
            match item {
                None => break,
                Some(Err(e)) => {
                    retries += 1;
                    stats.retries.fetch_add(1, Ordering::Relaxed);
                    log::debug!(
                        "{}：连接重试 {retries}/{}（{e}）",
                        opts.output.display(),
                        opts.max_retries
                    );
                    if retries > opts.max_retries {
                        return Err(e.into());
                    }
                    cancel.sleep_or_cancelled(backoff).await;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    continue 'attempt;
                }
                Some(Ok(buf)) => {
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    throttle.acquire(buf.len()).await;
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    file.write_all(&buf).await?;
                    downloaded += buf.len() as u64;
                    if last_emit.elapsed() >= PROGRESS_INTERVAL {
                        let now = Instant::now();
                        let speed = ((downloaded.saturating_sub(last_bytes)) as f64
                            / now.duration_since(last_t).as_secs_f64().max(1e-9))
                            as u64;
                        last_bytes = downloaded;
                        last_t = now;
                        last_emit = now;
                        ev_send!(
                            events,
                            EngineEvent::Progress {
                                downloaded,
                                total: UNKNOWN_SIZE,
                                speed_bps: speed,
                                active_workers: 1,
                                // Single stream, no segment view.
                                chunks: Vec::new(),
                                stats: stats.snapshot(),
                            }
                        );
                    }
                }
            }
        }
        // Stream ended normally.
        file.sync_all().await?;
        return Ok(downloaded);
    }
}

// ------------------------------------------------------------- worker ------

/// A worker that finishes its own chunk claims pending rescue windows:
/// the tail of a slow chunk, downloaded in parallel with its owner. A
/// rescue connection that fails does NOT fail the task — the slow owner
/// still covers the same span (shared-cursor semantics), so the window is
/// simply released and the worker moves on. Owners stay authoritative:
/// only an owner failure fails the task.
async fn run_chunk_worker(
    idx: usize,
    client: Client,
    opts: DownloadOptions,
    output: PathBuf,
    throttle: Throttle,
    cancel: CancelToken,
    ctx: Arc<SharedCtx>,
    validator: Option<String>,
    slow_rescue: bool,
) -> Result<()> {
    loop {
        let r =
            run_one_chunk(idx, &client, &opts, &output, &throttle, &cancel, &ctx, &validator, slow_rescue).await;
        if let Err(e) = &r {
            if !matches!(e, Error::Cancelled | Error::ResourceChanged) {
                ctx.hard_failure.store(true, Ordering::SeqCst);
            }
        }
        r?;
        if !slow_rescue {
            return Ok(());
        }
        // Global cap: rescue workers never exceed the task's connection
        // budget, so worst-case connections stay at ~2× threads.
        if ctx.rescue_active.load(Ordering::SeqCst) >= ctx.rescue_cap {
            return Ok(());
        }
        // Slow owners publish windows seconds AFTER the fast chunks
        // finished, so a free worker must WAIT for a window instead of
        // exiting — otherwise late windows are never claimed. Light
        // polling while any chunk is unfinished; task completion and the
        // gain-verification kill-switch both release the idlers.
        let w = loop {
            if let Some(w) = ctx.take_rescue() {
                break w;
            }
            if ctx.hard_failure.load(Ordering::SeqCst) {
                // Another owner failed hard: this task is over, no point
                // waiting for windows that will never be published.
                return Ok(());
            }
            if !ctx.has_unfinished() {
                return Ok(());
            }
            if ctx.accel_disabled() && ctx.rescue.lock().unwrap().is_empty() {
                return Ok(());
            }
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        // Re-base the window on the live shared cursor: the slow owner kept
        // advancing while the window sat in the queue, so the published
        // `from` is stale — start where the bytes actually are.
        let from = {
            let chunks = ctx.chunks.lock().unwrap();
            chunks
                .get(w.idx)
                .map(|c| w.from.max(c.downloaded))
                .unwrap_or(w.from)
        };
        ctx.rescue_active.fetch_add(1, Ordering::SeqCst);
        let r = run_one_chunk_from(
            w.idx, from, &client, &opts, &output, &throttle, &cancel, &ctx, &validator,
            false, // rescue workers never publish further windows
            true,  // rescue mode: zero-byte failures are absorbed quietly
        )
        .await;
        ctx.rescue_active.fetch_sub(1, Ordering::SeqCst);
        match r {
            // `true` = the rescue connection streamed real bytes to the
            // chunk end — that is exactly one "hit". Absorbed zero-byte
            // failures return `false` and do not count.
            Ok(true) => {
                ctx.stats.rescue_hits.fetch_add(1, Ordering::Relaxed);
                continue; // maybe claim another
            }
            Ok(false) => continue,
            Err(Error::Cancelled) | Err(Error::ResourceChanged) => {
                return r.map(|_| ())
            }
            Err(e) => {
                // Absorb: the owner keeps downloading the same span; a
                // rescue connection being refused/limited by the server
                // must not fail (or even slow) the whole task.
                log::warn!(
                    "慢段救援：{} 分片 #{} 救援连接失败（{e}），交还原连接继续",
                    ctx.filename,
                    w.idx
                );
                continue;
            }
        }
    }
}

/// Download chunk `idx` from its saved cursor. Returns false when the chunk
/// was already complete on entry (no work done).
async fn run_one_chunk(
    idx: usize,
    client: &Client,
    opts: &DownloadOptions,
    output: &Path,
    throttle: &Throttle,
    cancel: &CancelToken,
    ctx: &Arc<SharedCtx>,
    validator: &Option<String>,
    slow_rescue: bool,
) -> Result<bool> {
    let downloaded = { ctx.chunks.lock().unwrap()[idx].downloaded };
    run_one_chunk_from(idx, downloaded, client, opts, output, throttle, cancel, ctx, validator, slow_rescue, false).await
}

/// Download part of chunk `idx` starting at byte `from` (relative to the
/// chunk start), until the chunk end or the shared cursor overtakes us.
/// The shared cursor lives in `ctx.chunks[idx].downloaded` (max-semantics):
/// a rescue worker and the slow owner advance it independently; whichever
/// pulls ahead writes real bytes, the laggard's writes land on identical
/// content behind the cursor and are simply redundant — not harmful.
///
/// `publish` marks the initial owner (it may publish rescue windows);
/// `rescue_mode` marks a rescue connection: a failure before any byte of
/// this window arrived is absorbed quietly (the owner still covers the
/// span) instead of burning retries or failing the task.
async fn run_one_chunk_from(
    idx: usize,
    from: u64,
    client: &Client,
    opts: &DownloadOptions,
    output: &Path,
    throttle: &Throttle,
    cancel: &CancelToken,
    ctx: &Arc<SharedCtx>,
    validator: &Option<String>,
    publish: bool,
    rescue_mode: bool,
) -> Result<bool> {
    let _guard = ActiveGuard::new(Arc::clone(ctx));
    let chunk = { ctx.chunks.lock().unwrap()[idx].clone() };
    let chunk_len = chunk.len();
    let mut downloaded = from.min(chunk_len);
    let entry_pos = downloaded;
    if downloaded >= chunk_len {
        return Ok(false);
    }

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(output)
        .await?;
    let mut retries = 0u32;
    let mut backoff = BACKOFF_START;

    // Slow-segment detection: a time-windowed EMA of this chunk's speed,
    // compared against a conservative absolute baseline. Per-buffer
    // rates are spike-prone (TCP coalescing delivers several server ticks
    // in one read, and one spike used to reset the slow detector), so
    // samples aggregate over a window first. Only the *owner* publishes
    // rescue windows; it may publish repeatedly (bounded by
    // RESCUE_MAX_PER_CHUNK / RESCUE_MIN_SPAN) as long as the tail keeps
    // crawling — a rescue is not a one-shot.
    const RESCUE_MIN_SPEED: f64 = 256.0 * 1024.0; // bps floor
    const RESCUE_SECONDS: u64 = 5;
    const SAMPLE_WINDOW: Duration = Duration::from_millis(500);
    let mut ema_bps: f64 = 0.0;
    let mut slow_since: Option<Instant> = None;
    let mut published_at: Option<Instant> = None;
    let mut sample_bytes: u64 = 0;
    let mut window_start = Instant::now();

    while downloaded < chunk_len {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let cursor = chunk.start + downloaded;
        let range_hdr = format!("bytes={}-{}", cursor, chunk.end - 1);

        let mut req = apply_headers(client.get(&opts.url).header(RANGE, &range_hdr), opts)?;
        if cursor > 0 {
            if let Some(v) = validator {
                req = req.header(IF_RANGE, v);
            }
        }

        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(e) => {
                // Rescue mode, zero bytes: the server refuses this fresh
                // connection — release the window, the owner keeps going.
                if rescue_mode && downloaded == entry_pos {
                    return Ok(false);
                }
                retries += 1;
                ctx.stats.retries.fetch_add(1, Ordering::Relaxed);
                log::debug!(
                    "{}：分片 #{idx} 重试 {retries}/{}（{e}）",
                    ctx.filename,
                    opts.max_retries
                );
                if retries > opts.max_retries {
                    return Err(e.into());
                }
                cancel.sleep_or_cancelled(backoff).await;
                backoff = (backoff * 2).min(BACKOFF_MAX);
                continue;
            }
        };

        let status = resp.status();
        // Human-verification wall: permanent failure, the retry budget stays
        // untouched (see `Error::BlockedByChallenge`). Applies to owner and
        // rescue connections alike — if the CDN challenges everything, the
        // task cannot proceed.
        if cf_challenge(resp.headers()) {
            return Err(Error::BlockedByChallenge);
        }
        match status {
            StatusCode::PARTIAL_CONTENT => {
                // Body starts at `cursor`. Fall through to streaming.
            }
            StatusCode::OK => {
                // Server ignored the range. The body starts at file offset 0,
                // which is only correct when we are already at offset 0.
                if cursor > 0 {
                    return Err(Error::ResourceChanged);
                }
            }
            StatusCode::RANGE_NOT_SATISFIABLE => {
                return Err(Error::Other(anyhow::anyhow!(
                    "server rejected range `{range_hdr}` with 416"
                )));
            }
            s if s.is_server_error() => {
                if rescue_mode && downloaded == entry_pos {
                    return Ok(false);
                }
                retries += 1;
                ctx.stats.retries.fetch_add(1, Ordering::Relaxed);
                log::debug!(
                    "{}：分片 #{idx} 重试 {retries}/{}（服务端 {s}）",
                    ctx.filename,
                    opts.max_retries
                );
                if retries > opts.max_retries {
                    return Err(resp.error_for_status().unwrap_err().into());
                }
                cancel.sleep_or_cancelled(backoff).await;
                backoff = (backoff * 2).min(BACKOFF_MAX);
                continue;
            }
            s => {
                if rescue_mode && downloaded == entry_pos {
                    return Ok(false);
                }
                return Err(Error::Other(anyhow::anyhow!(
                    "unexpected status {s} for range request"
                )));
            }
        }

        // Stream this chunk segment.
        file.seek(SeekFrom::Start(cursor)).await?;
        let mut stream = resp.bytes_stream();
        loop {
            match stream.next().await {
                None => break,
                Some(Err(e)) => {
                    if rescue_mode && downloaded == entry_pos {
                        return Ok(false);
                    }
                    retries += 1;
                    ctx.stats.retries.fetch_add(1, Ordering::Relaxed);
                    log::debug!(
                        "{}：分片 #{idx} 重试 {retries}/{}（{e}）",
                        ctx.filename,
                        opts.max_retries
                    );
                    if retries > opts.max_retries {
                        return Err(e.into());
                    }
                    cancel.sleep_or_cancelled(backoff).await;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    break; // reconnect from `cursor`
                }
                Some(Ok(buf)) => {
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let mut buf = buf;
                    let remaining = chunk_len - downloaded;
                    if buf.len() as u64 > remaining {
                        buf.truncate(remaining as usize);
                    }
                    if buf.is_empty() {
                        break;
                    }
                    throttle.acquire(buf.len()).await;
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    file.write_all(&buf).await?;
                    downloaded += buf.len() as u64;
                    ctx.update_chunk(idx, downloaded);
                    ctx.downloaded.fetch_add(buf.len() as u64, Ordering::Relaxed);

                    // Slow-owner detection & rescue publication. The
                    // owner may publish repeatedly (bounded by budget and
                    // the span floor) while its tail keeps crawling.
                    let republish_ok = published_at
                        .map(|t| Instant::now().duration_since(t).as_secs() >= RESCUE_REPUBLISH_SECS)
                        .unwrap_or(true);
                    if publish && republish_ok && chunk_len - downloaded > RESCUE_MIN_SPAN {
                        let now = Instant::now();
                        sample_bytes += buf.len() as u64;
                        if now.duration_since(window_start) >= SAMPLE_WINDOW {
                            let dt = now.duration_since(window_start).as_secs_f64().max(1e-3);
                            let inst = sample_bytes as f64 / dt;
                            sample_bytes = 0;
                            window_start = now;
                            ema_bps = if ema_bps <= 0.0 { inst } else { ema_bps * 0.8 + inst * 0.2 };
                            if ema_bps < RESCUE_MIN_SPEED {
                                slow_since.get_or_insert(now);
                            } else {
                                slow_since = None;
                            }
                        }
                        if slow_since.is_some_and(|t| now.duration_since(t).as_secs() >= RESCUE_SECONDS) {
                            slow_since = None; // re-arm for a possible re-publish
                            // Publish from the SHARED cursor (max), not the
                            // owner's local one — another rescuer may be
                            // ahead and a stale window would be discarded.
                            let shared = { ctx.chunks.lock().unwrap()[idx].downloaded };
                            let span = chunk_len.saturating_sub(shared);
                            if ctx.try_publish_rescue(idx, shared, span).is_some() {
                                published_at = Some(now);
                            }
                        }
                    }
                }
            }
        }

        if downloaded < chunk_len {
            if rescue_mode && downloaded == entry_pos {
                return Ok(false);
            }
            // Body ended early (truncated server response) — retry.
            retries += 1;
            ctx.stats.retries.fetch_add(1, Ordering::Relaxed);
            log::debug!(
                "{}：分片 #{idx} 重试 {retries}/{}（响应截断于 {downloaded}/{chunk_len}）",
                ctx.filename,
                opts.max_retries
            );
            if retries > opts.max_retries {
                return Err(Error::Other(anyhow::anyhow!(
                    "chunk {idx} ended early at {downloaded}/{chunk_len} bytes"
                )));
            }
            cancel.sleep_or_cancelled(backoff).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn parse_content_range() {
        assert_eq!(
            parse_total_from_content_range("bytes 0-0/123456"),
            Some(123456)
        );
        assert_eq!(parse_total_from_content_range("bytes 0-0/*"), None);
        assert_eq!(parse_total_from_content_range("garbage"), None);
    }

    #[test]
    fn strong_validator_prefers_strong_etag() {
        let mut h = HeaderMap::new();
        h.insert(ETAG, HeaderValue::from_static("W/\"weak\""));
        h.insert(LAST_MODIFIED, HeaderValue::from_static("Wed, 21 Oct 2026 07:28:00 GMT"));
        assert_eq!(
            strong_validator(&h).as_deref(),
            Some("Wed, 21 Oct 2026 07:28:00 GMT")
        );
        h.insert(ETAG, HeaderValue::from_static("\"strong\""));
        assert_eq!(strong_validator(&h).as_deref(), Some("\"strong\""));
    }

    #[test]
    fn cancel_token_basic() {
        let t = CancelToken::new();
        assert!(!t.is_cancelled());
        t.cancel();
        assert!(t.is_cancelled());
    }

    /// Gain-verification math (spec 2026-12-13): a rescue wave must convert
    /// its extra connections into ≥ 0.8× proportional speed, else the
    /// auto-rescue kill-switch fires.
    #[test]
    fn rescue_gain_verdict_math() {
        // +100% workers paid off with +90% speed → keep.
        assert!(rescue_gain_ok(100.0, 190.0, 2, 4));
        // +100% workers but only +50% speed → disable.
        assert!(!rescue_gain_ok(100.0, 150.0, 2, 4));
        // Boundary: exactly 0.8 × worker gain stays enabled.
        assert!(rescue_gain_ok(100.0, 180.0, 2, 4));
        // Smaller proportional worker gain needs proportionally less speed.
        assert!(rescue_gain_ok(100.0, 145.0, 4, 5)); // +25% workers → ≥ +20% speed
        assert!(!rescue_gain_ok(100.0, 115.0, 4, 5));
        // No new connections to judge → keep.
        assert!(rescue_gain_ok(100.0, 90.0, 4, 4));
        assert!(rescue_gain_ok(100.0, 90.0, 4, 3));
        // Zero baseline (nothing moved before) → cannot judge → keep.
        assert!(rescue_gain_ok(0.0, 50.0, 1, 2));
        // Speed DROPPED despite more workers → disable.
        assert!(!rescue_gain_ok(100.0, 100.0, 2, 6));
    }

    /// One wave at a time: while a window is awaiting its verdict no second
    /// window may publish (a delayed 300 ms tick must never let a useless
    /// wave slip past the 6 s cooldown). Pins the per-chunk budget and the
    /// kill switch too — the three gates are what the integration rescue
    /// tests rely on.
    #[test]
    fn rescue_publish_gate_budget_and_kill_switch() {
        let ctx = SharedCtx {
            chunks: Mutex::new(vec![ChunkState {
                start: 0,
                end: 1024 * 1024,
                downloaded: 0,
            }]),
            downloaded: AtomicU64::new(0),
            active_workers: AtomicU32::new(1),
            rescue: Mutex::new(Vec::new()),
            rescue_budget: Mutex::new(vec![0]),
            rescue_active: AtomicU32::new(0),
            accel: Mutex::new(AccelState::default()),
            rescue_cap: 4,
            hard_failure: AtomicBool::new(false),
            filename: "gate.bin".into(),
            stats: TaskStats::default(),
        };
        let span = 1024 * 1024;

        // First window publishes and arms the verification.
        assert_eq!(ctx.try_publish_rescue(0, 0, span), Some(1));
        // Pending arm → publish refused outright.
        assert!(ctx.try_publish_rescue(0, 0, span).is_none());
        // Armed baseline (ticker ran) → still refused until the verdict.
        {
            let mut accel = ctx.accel.lock().unwrap();
            accel.pending_arm = None;
            accel.armed = Some(AccelBaseline {
                workers: 1,
                bytes: 0,
                bps: 1024.0,
                at: Instant::now(),
            });
        }
        assert!(ctx.try_publish_rescue(0, 0, span).is_none());

        // Verdict: the wave paid off, verification cleared → next one allowed.
        ctx.accel.lock().unwrap().armed = None;
        assert_eq!(ctx.try_publish_rescue(0, 0, span), Some(2));
        {
            let mut accel = ctx.accel.lock().unwrap();
            accel.pending_arm = None;
            accel.armed = None;
        }
        assert_eq!(ctx.try_publish_rescue(0, 0, span), Some(3));

        // Per-chunk budget (3) blocks a fourth window even when idle.
        {
            let mut accel = ctx.accel.lock().unwrap();
            accel.pending_arm = None;
            accel.armed = None;
        }
        assert!(ctx.try_publish_rescue(0, 0, span).is_none());
        assert_eq!(ctx.stats.snapshot().rescue_published, 3);

        // Kill switch wins over everything.
        ctx.accel.lock().unwrap().disabled = true;
        assert!(ctx.try_publish_rescue(0, 0, span).is_none());
    }
}
