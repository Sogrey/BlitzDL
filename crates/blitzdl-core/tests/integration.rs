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
}

impl TestServer {
    fn new(data: Vec<u8>, support_range: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(ServerState {
            data: Mutex::new(data),
            etag: Mutex::new("\"v1\"".to_string()),
            support_range,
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
}

fn serve_conn(stream: TcpStream, st: &ServerState) {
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
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nETag: {}\r\nConnection: close\r\n\r\n",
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
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: {}\r\nETag: {}\r\nConnection: close\r\n\r\n",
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

// ----------------------------------------------------------------- tests ----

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
