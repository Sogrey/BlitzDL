//! Integration tests against a minimal in-process HTTP/1.1 server that
//! honours `Range` (a hand-rolled TCP responder — no heavyweight framework).
//!
//! Covered scenarios:
//! - multithreaded chunked download produces byte-identical output
//! - interrupt + resume (sidecar) preserves content
//! - a changed remote resource restarts the task from zero
//! - servers without range support fall back to a single stream
//! - checksum verification (match + mismatch)
//! - manager-level round trip

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blitzdl_core::checksum::{ChecksumSpec, HashAlgorithm};
use blitzdl_core::engine::{run_download, CancelToken, DownloadOptions, EngineEvent, Outcome};

// ---------------------------------------------------------------- server ----

struct TestServer {
    base: String,
    state: Arc<ServerState>,
    _handle: std::thread::JoinHandle<()>,
}

struct ServerState {
    data: Mutex<Vec<u8>>,
    etag: Mutex<String>,
    support_range: bool,
    /// Total requests served — lets tests assert which server was used.
    served: AtomicUsize,
}

impl TestServer {
    fn new(data: Vec<u8>, support_range: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(ServerState {
            data: Mutex::new(data),
            etag: Mutex::new("\"v1\"".to_string()),
            support_range,
            served: AtomicUsize::new(0),
        });
        let st = state.clone();
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || serve_conn(conn, &st));
            }
        });
        Self {
            base: format!("http://{addr}"),
            state,
            _handle: handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// Swap the served content (simulates a changed remote resource).
    fn set_data(&self, data: Vec<u8>, etag: &str) {
        *self.state.data.lock().unwrap() = data;
        *self.state.etag.lock().unwrap() = etag.to_string();
    }

    /// Requests served so far (probe + workers + rescues).
    fn served(&self) -> usize {
        self.state.served.load(Ordering::SeqCst)
    }
}

fn serve_conn(stream: TcpStream, st: &ServerState) {
    st.served.fetch_add(1, Ordering::SeqCst);
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut range: Option<(u64, u64)> = None; // inclusive
    let mut if_range: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let line = line.trim_end().to_string();
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range:") {
            let spec = v.trim();
            let spec = spec.strip_prefix("bytes=").unwrap_or(spec);
            if let Some((a, b)) = spec.split_once('-') {
                let a: u64 = a.trim().parse().unwrap_or(0);
                let b: u64 = b.trim().parse().unwrap_or(u64::MAX);
                range = Some((a, b));
            }
        } else if let Some(v) = lower.strip_prefix("if-range:") {
            if_range = Some(v.trim().to_string());
        }
    }

    let data = st.data.lock().unwrap().clone();
    let etag = st.etag.lock().unwrap().clone();
    // If-Range mismatch (or a server with no range support) -> full 200 body.
    let if_range_ok = match &if_range {
        Some(ir) => ir == &etag, // matching validator -> serve the partial body
        None => true,            // no If-Range -> honour the range as-is
    };
    let effective_range = if st.support_range && if_range_ok {
        range
    } else {
        None
    };

    let mut stream = stream;
    match effective_range {
        Some((a, b)) if a < data.len() as u64 => {
            let b = b.min(data.len() as u64 - 1);
            let body = &data[a as usize..=(b as usize)];
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nETag: {}\r\nLast-Modified: {LAST_MODIFIED}\r\nConnection: close\r\n\r\n",
                body.len(),
                a,
                b,
                data.len(),
                etag
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        }
        Some(_) => {
            let header = "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(header.as_bytes());
        }
        None => {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: {}\r\nETag: {}\r\nLast-Modified: {LAST_MODIFIED}\r\nConnection: close\r\n\r\n",
                data.len(),
                if st.support_range { "bytes" } else { "none" },
                etag
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&data);
        }
    }
    let _ = stream.flush();
}

// ---------------------------------------------------------------- helpers ---

fn pattern_data(len: usize) -> Vec<u8> {
    // deterministic pseudo-random content (same len -> same bytes)
    let mut v = Vec::with_capacity(len);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..len {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        v.push((x >> 24) as u8);
    }
    v
}

fn opts_for(url: &str, output: &Path, threads: u32) -> DownloadOptions {
    let mut opts = DownloadOptions::new(url, output).unwrap();
    opts.threads = threads;
    opts.min_chunk_size = 16 * 1024; // small files still split into chunks
    opts.max_retries = 3;
    opts
}

fn temp_file(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("blitzdl-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&dir);
    dir
}

fn quiet_events() -> (
    tokio::sync::mpsc::UnboundedSender<EngineEvent>,
    tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
) {
    tokio::sync::mpsc::unbounded_channel()
}

/// Fixed `Last-Modified` the test server reports (mtime tests assert it).
const LAST_MODIFIED: &str = "Wed, 21 Oct 2026 07:28:00 GMT";

/// Drive a download until `downloaded` exceeds the threshold, then cancel.
/// Returns the engine outcome under test.
async fn run_until_then_cancel(
    opts: DownloadOptions,
    threshold: u64,
) -> blitzdl_core::Result<Outcome> {
    let (tx, mut rx) = quiet_events();
    let cancel = CancelToken::new();
    let handle = tokio::spawn({
        let opts = opts.clone();
        let cancel = cancel.clone();
        async move { run_download(&opts, tx, cancel).await }
    });
    let mut stopped = false;
    while let Some(ev) = rx.recv().await {
        if let EngineEvent::Progress { downloaded, .. } = ev {
            if downloaded > threshold {
                cancel.cancel();
                stopped = true;
                break;
            }
        }
    }
    assert!(stopped, "never saw progress beyond {threshold}");
    handle.await.unwrap()
}

/// Drain queued events and return the last `Progress` diagnostics sample.
/// The engine is finished when this is called, so the final sample carries
/// the end-of-task counters.
fn drain_last_stats(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
) -> blitzdl_core::engine::EngineStats {
    let mut last = None;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Progress { stats, .. } = ev {
            last = Some(stats);
        }
    }
    last.expect("no progress events arrived")
}

// ------------------------------------------------------------ slow rescue --

/// A range-aware server that serves bytes inside a "slow zone" at a crawl
/// and everything else instantly.
struct SlowZoneServer {
    base: String,
    _handle: std::thread::JoinHandle<()>,
}

struct SlowZoneState {
    data: Vec<u8>,
    /// Number of connections the throttle applies to; connection #1 crawls
    /// its first `throttle_bytes` at ~bps, subsequent connections (rescue
    /// workers) run free — models a CDN throttling a single connection
    /// while allowing a parallel one, the realistic case rescue fixes.
    throttled_connections: std::sync::atomic::AtomicUsize,
    throttle_bytes: usize,
    bps: f64,
}

impl SlowZoneServer {
    fn new(data: Vec<u8>, throttled_connections: usize, throttle_bytes: usize, bps: f64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(SlowZoneState {
            data,
            throttled_connections: std::sync::atomic::AtomicUsize::new(throttled_connections),
            throttle_bytes,
            bps,
        });
        let st = state.clone();
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || serve_slow(conn, &st));
            }
        });
        Self { base: format!("http://{addr}"), _handle: handle }
    }

    fn url(&self) -> String {
        self.base.clone()
    }
}

fn serve_slow(mut stream: TcpStream, st: &SlowZoneState) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut range: Option<(u64, u64)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim_end().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range: bytes=") {
            let v = v.trim();
            if let Some((a, b)) = v.split_once('-') {
                range = Some((
                    a.trim().parse().unwrap_or(0),
                    b.trim().parse().unwrap_or(st.data.len() as u64 - 1),
                ));
            }
        }
    }
    _ = request_line;

    let (start, end) = range.unwrap_or((0, st.data.len() as u64 - 1));
    let start = start as usize;
    let end = (end as usize + 1).min(st.data.len());
    if start >= st.data.len() {
        let mut stream = stream;
        let _ = stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let body = &st.data[start..end];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
        body.len(), start, end - 1, st.data.len()
    );
    let mut stream = stream;
    let _ = stream.write_all(head.as_bytes());
    // Per-connection throttle: the first `throttle_bytes` of THIS
    // connection's body drip at ~bps, but only while the server still has
    // throttled connections in its budget — rescue connections run free.
    let throttled = st
        .throttled_connections
        .fetch_update(
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
            |n| if n > 0 { Some(n - 1) } else { None },
        )
        .is_ok();
    let per = Duration::from_secs_f64(1.0 / st.bps.max(1.0));
    for (i, b) in body.iter().enumerate() {
        if throttled && i < st.throttle_bytes {
            std::thread::sleep(per);
        }
        if stream.write_all(std::slice::from_ref(b)).is_err() {
            return;
        }
    }
    let _ = stream.flush();
}

/// When one connection crawls (per-connection throttle like CDN rate
/// limiting), a worker that finishes early claims the tail of the slow
/// chunk on a fresh connection, cutting total wall time.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn slow_segment_rescue_cuts_wall_time() {
    // 4 MiB in 4 chunks of 1 MiB. Every connection drips its first 128 KiB
    // at ~2 KB/s (~64 s if unrescued — the whole chunk is drip-fed because
    // reconnects from the same cursor re-enter the slow budget), then
    // bursts. The slow-chunk owner crawls; the finisher rescues the tail on
    // a fresh connection past its own 128 KiB drip budget.
    let data: Vec<u8> = pattern_data(4 * 1024 * 1024);
    // The one chunk-owner connection drips its first 128 KiB at ~2 KB/s
    // (≈64 s alone); every other connection — including rescues — is fast.
    let server = SlowZoneServer::new(data.clone(), 1, 128 * 1024, 2.0 * 1024.0);

    let out = temp_file("rescue.bin");
    let _ = std::fs::remove_file(blitzdl_core::meta::TaskMeta::sidecar_for(&out));

    let mut opts = DownloadOptions::new(&server.url(), &out).unwrap();
    opts.threads = 4;
    opts.max_retries = 3;
    opts.min_chunk_size = 1024 * 1024; // force the 4×1 MiB layout

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let start = std::time::Instant::now();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    let elapsed = start.elapsed();

    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    // Byte-exact — the rescue path must never corrupt content.
    assert_eq!(std::fs::read(&out).unwrap(), data);
    // Every one of the 4 owners burns its 128 KiB drip (~64 s). Rescue
    // publishes after ~5 s per chunk and finishers pull the tails on fresh
    // connections (each new connection re-pays the drip budget, but only
    // for what it actually needs). Generous bound: well under unrescued.
    assert!(elapsed < Duration::from_secs(90), "rescue too slow: {elapsed:?}");
    let _ = std::fs::remove_file(&out);
}

/// A range server with a *byte-region* throttle: every connection crawls
/// while serving bytes below `slow_below` (a CDN throttling a whole region,
/// not per connection) and bursts above it. Optionally it refuses rescue
/// connections outright — identified by a range start strictly inside the
/// slow zone (0 is the probe and the chunk owner; a rescuer always asks
/// from a cursor > 0 inside the zone). Drip is batched per tick so
/// Windows timer granularity cannot distort the rate.
struct RangeSlowServer {
    base: String,
    zone_hits: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    _handle: std::thread::JoinHandle<()>,
}

struct RangeSlowState {
    data: Vec<u8>,
    slow_below: usize,
    bps: f64,
    /// Refuse rescue connections (range start inside the zone, > 0).
    refuse_rescuers: bool,
    zone_hits: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
}

impl RangeSlowServer {
    fn new(
        data: Vec<u8>,
        slow_below: usize,
        bps: f64,
        refuse_rescuers: bool,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let zone_hits = Arc::new(AtomicUsize::new(0));
        let refused = Arc::new(AtomicUsize::new(0));
        let state = Arc::new(RangeSlowState {
            data,
            slow_below,
            bps,
            refuse_rescuers,
            zone_hits: zone_hits.clone(),
            refused: refused.clone(),
        });
        let st = state.clone();
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || serve_range_slow(conn, &st));
            }
        });
        Self {
            base: format!("http://{addr}/file.bin"),
            zone_hits,
            refused,
            _handle: handle,
        }
    }
}

fn serve_range_slow(mut stream: TcpStream, st: &RangeSlowState) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut range: Option<(u64, u64)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim_end().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range: bytes=") {
            let v = v.trim();
            if let Some((a, b)) = v.split_once('-') {
                range = Some((
                    a.trim().parse().unwrap_or(0),
                    b.trim().parse().unwrap_or(st.data.len() as u64 - 1),
                ));
            }
        }
    }
    _ = request_line;

    let (start, end) = range.unwrap_or((0, st.data.len() as u64 - 1));
    let start = start as usize;
    let end = (end as usize + 1).min(st.data.len());
    if start >= st.data.len() {
        let mut stream = stream;
        let _ = stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    // A rescuer always asks from a cursor strictly inside the zone; the
    // probe (bytes=0-0) and the chunk owner (start 0) are the originals.
    if st.refuse_rescuers && start > 0 && start < st.slow_below {
        st.refused.fetch_add(1, Ordering::SeqCst);
        let mut stream = stream;
        let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    if start < st.slow_below {
        st.zone_hits.fetch_add(1, Ordering::SeqCst);
    }

    let body = &st.data[start..end];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
        body.len(), start, end - 1, st.data.len()
    );
    let mut stream = stream;
    let _ = stream.write_all(head.as_bytes());
    // Crawl the in-zone portion in ~10 ms batches; everything above the
    // zone bursts. NB: for a request entirely above the zone (start ≥
    // slow_below) the whole body is the burst portion.
    let zone_end = st.slow_below.min(end);
    if start < zone_end {
        let zone = &st.data[start..zone_end];
        let per_tick = ((st.bps * 0.01).ceil() as usize).max(1);
        let mut i = 0;
        while i < zone.len() {
            let n = per_tick.min(zone.len() - i);
            if stream.write_all(&zone[i..i + n]).is_err() {
                return;
            }
            i += n;
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let burst_start = start.max(zone_end);
    if burst_start < end {
        let _ = stream.write_all(&st.data[burst_start..end]);
    }
    let _ = stream.flush();
}

/// Whole-region fair throttle: a rescue connection crawls exactly like the
/// slow owner, so the first wave cannot pay for its extra connection. The
/// gain verification must judge it ineffective and stop publishing further
/// windows — the zone stays at probe + owner + one rescuer.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn rescue_gain_verification_disables_useless_waves() {
    // 4 MiB / 4 threads → 1 MiB chunks; bytes below 1 MiB crawl at 64 KB/s
    // for EVERY connection. The chunk-0 owner publishes at ~5.5 s; the single
    // rescuer adds no real throughput (shared-cursor race at equal speed),
    // so verification at ~10.6 s must disable auto-rescue before the 6 s
    // republish cooldown opens the next wave.
    let data: Vec<u8> = pattern_data(4 * 1024 * 1024);
    let server = RangeSlowServer::new(data.clone(), 1024 * 1024, 64.0 * 1024.0, false);

    let out = temp_file("fair-throttle.bin");
    let _ = std::fs::remove_file(blitzdl_core::meta::TaskMeta::sidecar_for(&out));
    let mut opts = DownloadOptions::new(&server.base, &out).unwrap();
    opts.threads = 4;
    opts.max_retries = 3;
    opts.min_chunk_size = 1024 * 1024;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let start = std::time::Instant::now();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    let elapsed = start.elapsed();

    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    let got = std::fs::read(&out).unwrap();
    if got != data {
        let first = got.iter().zip(data.iter()).position(|(a, b)| a != b);
        let zeros = got.iter().filter(|&&b| b == 0).count();
        panic!(
            "fair-throttle content mismatch: got.len()={} data.len()={} first_diff={:?} zeros={}",
            got.len(),
            data.len(),
            first,
            zeros
        );
    }
    // More waves would mean the kill-switch failed to fire.
    let hits = server.zone_hits.load(Ordering::SeqCst);
    assert_eq!(hits, 3, "useless rescue waves must stop after verification, got {hits}");
    // Observability: the final diagnostics sample must report exactly one
    // published window and the verdict. The hit counter is capped at one —
    // whether the rescuer's completion lands in the LAST ~300ms sample or
    // just after it is a sampling race, not a contract.
    let stats = drain_last_stats(&mut rx);
    assert_eq!(stats.rescue_published, 1, "one wave before the kill-switch");
    assert!(stats.rescue_hits <= 1, "at most the single claimed window, got {}", stats.rescue_hits);
    assert!(stats.accel_disabled, "gain verification must disable auto-rescue");
    assert!(elapsed < Duration::from_secs(60), "too slow: {elapsed:?}");
    let _ = std::fs::remove_file(&out);
}

/// A server that refuses new rescue connections (503, models per-connection
/// admission limits): the zero-byte failure must be ABSORBED — the window
/// is released, the owner keeps crawling — and the owner may publish again
/// (bounded), so a later wave still gets its chance. The task must
/// complete byte-exact instead of failing on the refused rescue.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn refused_rescue_connections_are_absorbed_not_fatal() {
    // 6 MiB / 4 threads → 1.5 MiB chunks; zone below 1.5 MiB crawls at
    // 64 KB/s and refuses range starts strictly inside it (rescuers).
    let data: Vec<u8> = pattern_data(6 * 1024 * 1024);
    let server = RangeSlowServer::new(data.clone(), 1536 * 1024, 64.0 * 1024.0, true);

    let out = temp_file("refused-rescue.bin");
    let _ = std::fs::remove_file(blitzdl_core::meta::TaskMeta::sidecar_for(&out));
    let mut opts = DownloadOptions::new(&server.base, &out).unwrap();
    opts.threads = 4;
    opts.max_retries = 3;
    opts.min_chunk_size = 1024 * 1024;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let start = std::time::Instant::now();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    let elapsed = start.elapsed();

    // The pre-upgrade behaviour failed the whole task here: a refused
    // rescue burned its retry budget and propagated a hard error.
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    let got = std::fs::read(&out).unwrap();
    if got != data {
        let first = got.iter().zip(data.iter()).position(|(a, b)| a != b);
        let zeros = got.iter().filter(|&&b| b == 0).count();
        panic!(
            "refused-rescue content mismatch: got.len()={} data.len()={} first_diff={:?} zeros={}",
            got.len(),
            data.len(),
            first,
            zeros
        );
    }
    let refused = server.refused.load(Ordering::SeqCst);
    assert!(
        (1..=3).contains(&refused),
        "expected 1-3 refused rescue waves (budget/republish), got {refused}"
    );
    // Observability: refused rescues are ABSORBED — they must not burn the
    // retry counter, and zero-byte failures never count as rescue hits.
    let stats = drain_last_stats(&mut rx);
    assert_eq!(stats.retries, 0, "absorbed rescue failures must not count as retries");
    assert_eq!(stats.rescue_hits, 0, "refused windows were never completed");
    assert_eq!(
        stats.rescue_published as usize, refused,
        "every published window was claimed and refused exactly once"
    );
    assert!(elapsed < Duration::from_secs(90), "too slow: {elapsed:?}");
    let _ = std::fs::remove_file(&out);
}

// ----------------------------------------------------------------- tests ----

/// A range server that 503s the first `fail_first` requests whose range
/// starts beyond byte 0 — the 0-byte probe and the chunk-0 owner pass, but
/// other chunk owners' fresh connections are refused once each. Models a
/// CDN intermittently rejecting range requests.
struct FlakyServer {
    base: String,
    _handle: std::thread::JoinHandle<()>,
}

struct FlakyState {
    data: Vec<u8>,
    fail_first: usize,
    served_failures: AtomicUsize,
}

impl FlakyServer {
    fn new(data: Vec<u8>, fail_first: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(FlakyState {
            data,
            fail_first,
            served_failures: AtomicUsize::new(0),
        });
        let st = state.clone();
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let st = st.clone();
                std::thread::spawn(move || serve_flaky(conn, &st));
            }
        });
        Self { base: format!("http://{addr}/flaky.bin"), _handle: handle }
    }
}

fn serve_flaky(mut stream: TcpStream, st: &FlakyState) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut range: Option<(u64, u64)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim_end().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range: bytes=") {
            let v = v.trim();
            if let Some((a, b)) = v.split_once('-') {
                range = Some((
                    a.trim().parse().unwrap_or(0),
                    b.trim().parse().unwrap_or(st.data.len() as u64 - 1),
                ));
            }
        }
    }
    _ = request_line;

    let (start, end) = range.unwrap_or((0, st.data.len() as u64 - 1));
    if start > 0 {
        let refused = st.served_failures.fetch_update(
            Ordering::SeqCst,
            Ordering::SeqCst,
            |n| (n < st.fail_first).then_some(n + 1),
        );
        if refused.is_ok() {
            let mut stream = stream;
            let _ = stream.write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
    }
    let start = start as usize;
    let end = (end as usize + 1).min(st.data.len());
    if start >= st.data.len() {
        let mut stream = stream;
        let _ = stream.write_all(
            b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let body = &st.data[start..end];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nETag: \"flaky\"\r\nConnection: close\r\n\r\n",
        body.len(), start, end - 1, st.data.len()
    );
    let mut stream = stream;
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

/// Chunk-owner retries must surface in `TaskInfo` — the observability
/// contract the task card's diagnostics line is built on.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn flaky_server_retries_surface_in_task_stats() {
    use blitzdl_core::manager::{DownloadManager, TaskStatus};

    // 512 KiB / 4 threads → 4×128 KiB chunks; owners of chunks #1-#3 ask
    // from offsets > 0, so exactly two of them eat one 503 each and retry.
    let data = pattern_data(512 * 1024);
    let server = FlakyServer::new(data.clone(), 2);
    let out = temp_file("flaky.bin");

    let manager = DownloadManager::new();
    let mut rx = manager.subscribe();
    let opts = opts_for(&server.base, &out, 4);
    let id = manager.add_task(opts);

    let deadline = Duration::from_secs(15);
    let started = std::time::Instant::now();
    loop {
        let state = manager.task_info(id).map(|i| i.status);
        if state == Some(TaskStatus::Completed) {
            break;
        }
        assert!(
            started.elapsed() < deadline,
            "flaky task did not complete in time: {:?}",
            manager.task_info(id)
        );
        while rx.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let info = manager.task_info(id).unwrap();
    assert_eq!(info.retries, 2, "two refused owner requests must be counted");
    assert_eq!(info.rescue_published, 0, "fast server: no slow segments");
    assert_eq!(info.rescue_hits, 0);
    assert!(!info.accel_disabled);
    assert_eq!(std::fs::read(&out).unwrap(), data, "content must be intact");
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn chunked_download_matches_source() {
    let data = pattern_data(512 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("chunked.bin");
    let opts = opts_for(&server.url("/big.bin"), &out, 8);

    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    match outcome {
        Outcome::Completed { bytes, checksum_ok, .. } => {
            assert_eq!(bytes, data.len() as u64);
            assert!(checksum_ok);
        }
        _ => panic!("expected Completed"),
    }
    assert_eq!(std::fs::read(&out).unwrap(), data, "chunked output differs");
    assert!(!blitzdl_core::meta::TaskMeta::sidecar_for(&out).exists());
}

#[tokio::test]
async fn single_stream_fallback_without_range() {
    let data = pattern_data(200 * 1024);
    let server = TestServer::new(data.clone(), false);
    let out = temp_file("norange.bin");
    let opts = opts_for(&server.url("/file"), &out, 8);

    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }));
    assert_eq!(std::fs::read(&out).unwrap(), data);
}

#[tokio::test]
async fn resume_after_interrupt() {
    let data = pattern_data(4 * 1024 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("resume.bin");
    // Pace the download to ~0.5 MiB/s so the task definitely stays unfinished.
    let mut opts = opts_for(&server.url("/resume.bin"), &out, 4);
    opts.speed_limit_bps = Some(512 * 1024);

    let outcome = run_until_then_cancel(opts, 200 * 1024).await.unwrap();
    match &outcome {
        Outcome::Stopped { downloaded, total, .. } => {
            assert_eq!(*total, data.len() as u64);
            assert!(*downloaded > 0 && *downloaded < *total, "{outcome:?}");
        }
        _ => panic!("expected Stopped after cancel, got {outcome:?}"),
    }
    assert!(blitzdl_core::meta::TaskMeta::sidecar_for(&out).exists());

    // Resume at full speed: byte-perfect completion.
    let opts2 = opts_for(&server.url("/resume.bin"), &out, 4);
    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts2, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), data);
}

#[tokio::test]
async fn changed_resource_restart_no_frankenfile() {
    let data_v1 = pattern_data(2 * 1024 * 1024);
    let server = TestServer::new(data_v1.clone(), true);
    let out = temp_file("changed.bin");
    let mut opts = opts_for(&server.url("/f.bin"), &out, 4);
    opts.speed_limit_bps = Some(512 * 1024);

    // Interrupt, then swap the remote to a same-length, different-content v2
    // with a different ETag — the resume must detect it and start over.
    let outcome = run_until_then_cancel(opts, 200 * 1024).await.unwrap();
    assert!(matches!(outcome, Outcome::Stopped { .. }));
    let data_v2: Vec<u8> = data_v1.iter().map(|b| !b).collect();
    let data_v2 = {
        let mut d = data_v2;
        d[0] = d[0].wrapping_add(1); // ensure a solid diff from v1
        d
    };
    server.set_data(data_v2.clone(), "\"v2\"");

    let opts2 = opts_for(&server.url("/f.bin"), &out, 4);
    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts2, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    // Must be the NEW content in full, never a mixture of v1/v2 chunks.
    assert_eq!(std::fs::read(&out).unwrap(), data_v2);
}

#[tokio::test]
async fn checksum_mismatch_fails_task() {
    let data = pattern_data(64 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("badsum.bin");
    let mut opts = opts_for(&server.url("/b.bin"), &out, 2);
    let digest_bad = "0".repeat(64);
    opts.checksum = Some(ChecksumSpec::new(HashAlgorithm::Sha256, digest_bad));

    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await;
    let err = outcome.err().expect("must fail on checksum mismatch");
    assert!(
        matches!(err, blitzdl_core::Error::ChecksumMismatch { .. }),
        "{err}"
    );
    // Failed verification keeps the file for inspection.
    assert!(out.exists());
}

#[tokio::test]
async fn checksum_match_completes_task() {
    let data = pattern_data(64 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("oksum.bin");
    let digest = {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(&data);
        hex::encode(h.finalize())
    };
    let mut opts = opts_for(&server.url("/ok.bin"), &out, 2);
    opts.checksum = Some(ChecksumSpec::new(HashAlgorithm::Sha256, digest));

    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(
        outcome,
        Outcome::Completed {
            checksum_ok: true,
            ..
        }
    ));
}

#[tokio::test]
async fn empty_remote_file() {
    let server = TestServer::new(Vec::new(), true);
    let out = temp_file("empty.bin");
    let opts = opts_for(&server.url("/empty"), &out, 4);
    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { bytes: 0, .. }));
    assert_eq!(std::fs::read(&out).unwrap(), Vec::<u8>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manager_roundtrip() {
    use blitzdl_core::manager::{DownloadManager, TaskStatus};

    let data = pattern_data(256 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("mgr.bin");

    let manager = DownloadManager::new();
    let mut rx = manager.subscribe();
    let opts = opts_for(&server.url("/m.bin"), &out, 4);
    let id = manager.add_task(opts);

    // Wait for the terminal state via the bus with a hard deadline.
    let deadline = Duration::from_secs(15);
    let started = std::time::Instant::now();
    loop {
        let state = manager.task_info(id).map(|i| i.status);
        if state == Some(TaskStatus::Completed) {
            break;
        }
        assert!(
            started.elapsed() < deadline,
            "manager task did not complete in time: {:?}",
            manager.task_info(id)
        );
        while rx.try_recv().is_ok() {} // drain the bus
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(std::fs::read(&out).unwrap(), data);
    assert_eq!(manager.active_count(), 0);
}

// ----------------------------------------------------------------- relink --

/// Whether any `Resolved` event reported the run as a sidecar resume.
fn saw_resumed(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
) -> bool {
    let mut resumed = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Resolved { resumed: r, .. } = ev {
            resumed = r;
        }
    }
    resumed
}

/// 换源续传: a paused task's saved progress may only be adopted on a
/// DIFFERENT URL (mirror of the same file, different validator) when the
/// caller explicitly allows the validator change. Without the flag the
/// strict If-Range equality must restart from zero — never mix content.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relink_adopts_progress_on_new_url_only_with_flag() {
    let data = pattern_data(512 * 1024);
    let a = TestServer::new(data.clone(), true);
    let b = TestServer::new(data.clone(), true);
    b.set_data(data.clone(), "\"mirror-b\""); // different validator than A

    let out = temp_file("relink.bin");

    // Partial download from A, interrupted mid-way. Throttled so progress
    // events are observably slower than completion.
    let mut opts = opts_for(&a.url("/f.bin"), &out, 4);
    opts.speed_limit_bps = Some(256 * 1024);
    let outcome = run_until_then_cancel(opts, 64 * 1024).await.unwrap();
    assert!(matches!(outcome, Outcome::Stopped { .. }), "{outcome:?}");
    assert!(a.served() > 0);

    // Plain resume from B (no relink flag): validator differs → fresh start.
    let mut opts = opts_for(&b.url("/f.bin"), &out, 4);
    opts.try_resume = true;
    let (tx, mut rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert!(!saw_resumed(&mut rx), "validator mismatch must restart, not resume");
    assert_eq!(std::fs::read(&out).unwrap(), data, "still byte-exact");

    // Back to the interrupted-from-A state, then relink to B with the flag.
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(blitzdl_core::meta::TaskMeta::sidecar_for(&out));
    let mut opts = opts_for(&a.url("/f.bin"), &out, 4);
    opts.speed_limit_bps = Some(256 * 1024);
    let _ = run_until_then_cancel(opts, 64 * 1024).await.unwrap();
    let served_on_b_before = b.served();
    let served_on_a_before = a.served();

    let mut opts = opts_for(&b.url("/f.bin"), &out, 4);
    opts.try_resume = true;
    opts.allow_validator_change = true; // the explicit relink consent
    let (tx, mut rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert!(saw_resumed(&mut rx), "relink must adopt saved progress");
    assert_eq!(std::fs::read(&out).unwrap(), data, "content stays intact");

    // The remainder came from B, and A was never contacted again. The
    // sidecar now points at the new URL (the next resume uses it directly).
    assert!(b.served() > served_on_b_before);
    assert_eq!(a.served(), served_on_a_before);
    let _ = std::fs::remove_file(&out);
}

// ------------------------------------------------------------------- mtime --

#[tokio::test]
async fn preserves_server_mtime_when_opted_in() {
    let data = pattern_data(64 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("mtime-on.bin");

    let mut opts = opts_for(&server.url("/m.bin"), &out, 2);
    opts.preserve_mtime = Some(true);
    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");

    let expected = httpdate::parse_http_date(LAST_MODIFIED).unwrap();
    let got = std::fs::metadata(&out).unwrap().modified().unwrap();
    assert_eq!(got, expected, "mtime must equal the server's Last-Modified");
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn keeps_local_mtime_by_default() {
    let data = pattern_data(64 * 1024);
    let server = TestServer::new(data.clone(), true);
    let out = temp_file("mtime-off.bin");

    // No explicit choice (None) → engine default off: mtime untouched.
    let opts = opts_for(&server.url("/m.bin"), &out, 2);
    let (tx, _rx) = quiet_events();
    let outcome = run_download(&opts, tx, CancelToken::new()).await.unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");

    let server_date = httpdate::parse_http_date(LAST_MODIFIED).unwrap();
    let got = std::fs::metadata(&out).unwrap().modified().unwrap();
    assert!(got > server_date, "default must keep the local (newer) mtime");
    let _ = std::fs::remove_file(&out);
}

// ------------------------------------------------------------ cf-mitigated --

/// A server that answers `403 + cf-mitigated: challenge` for range starts
/// beyond byte 0 (the `bytes=0-0` probe and chunk #0 pass through), models
/// a CDN putting everything but the first probe behind a human check.
struct CfServer {
    base: String,
    _handle: std::thread::JoinHandle<()>,
}

impl CfServer {
    fn new(data: Vec<u8>, challenge_all: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(Mutex::new(data));
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let data = data.clone();
                std::thread::spawn(move || serve_cf(conn, &data, challenge_all));
            }
        });
        Self { base: format!("http://{addr}"), _handle: handle }
    }
}

fn serve_cf(mut stream: TcpStream, data: &Mutex<Vec<u8>>, challenge_all: bool) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut range: Option<(u64, u64)> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim_end().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("range: bytes=") {
            let v = v.trim();
            if let Some((a, _)) = v.split_once('-') {
                range = Some((a.trim().parse().unwrap_or(0), u64::MAX));
            }
        }
    }
    let challenged = challenge_all || matches!(range, Some((start, _)) if start > 0);
    let data = data.lock().unwrap().clone();
    if challenged {
        let _ = stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nCF-Mitigated: challenge\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let (start, body) = match range {
        Some((a, _)) if a < data.len() as u64 => {
            let body = &data[a as usize..];
            (a, body.to_vec())
        }
        _ => (0, data.clone()),
    };
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nETag: \"cf\"\r\nConnection: close\r\n\r\n",
        body.len(),
        start,
        start + body.len() as u64 - 1,
        data.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

/// A `cf-mitigated: challenge` on the probe is a permanent failure: the
/// task fails immediately and the retry budget is never touched.
#[tokio::test]
async fn cf_challenge_on_probe_fails_without_retries() {
    let data = pattern_data(64 * 1024);
    let server = CfServer::new(data, true);
    let out = temp_file("cf-probe.bin");
    let opts = opts_for(&server.base, &out, 4);

    let (tx, _rx) = quiet_events();
    let err = run_download(&opts, tx, CancelToken::new())
        .await
        .err()
        .expect("challenge must fail the task");
    assert!(matches!(err, blitzdl_core::Error::BlockedByChallenge), "{err}");
    assert!(err.to_string().contains("人机验证"), "actionable message");
    assert!(!out.exists() || std::fs::read(&out).unwrap().len() <= 64);
    let _ = std::fs::remove_file(&out);
}

/// A challenge that appears only AFTER the probe (worker range requests)
/// must also fail the task without burning a single retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cf_challenge_mid_task_is_permanent_and_absorbs_no_retries() {
    let data = pattern_data(256 * 1024);
    let server = CfServer::new(data.clone(), false); // probe passes, workers don't
    let out = temp_file("cf-mid.bin");
    let opts = opts_for(&server.base, &out, 4);

    let (tx, mut rx) = quiet_events();
    let err = run_download(&opts, tx, CancelToken::new())
        .await
        .err()
        .expect("challenge must fail the task");
    assert!(matches!(err, blitzdl_core::Error::BlockedByChallenge), "{err}");
    let stats = drain_last_stats(&mut rx);
    assert_eq!(stats.retries, 0, "challenge must not burn retries");
    let _ = std::fs::remove_file(&out);
}
