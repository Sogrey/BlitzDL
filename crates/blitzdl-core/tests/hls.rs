//! HLS integration tests against a minimal in-process routing HTTP server
//! (hand-rolled TCP responder — no heavyweight framework).
//!
//! Covered scenarios:
//! - plain VOD media playlist → segments joined into one `.ts`
//! - AES-128 playlist with default (media-sequence) IV → decrypted join
//! - master playlist → highest-bandwidth variant is chosen
//! - live playlist (no `#EXT-X-ENDLIST`) is rejected
//! - resume: pre-existing non-empty parts are skipped, not re-downloaded
//! - fMP4: `#EXT-X-MAP` init segment is prepended to the output

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aes::cipher::{generic_array::GenericArray, BlockEncryptMut, KeyIvInit};
use blitzdl_core::engine::{CancelToken, DownloadOptions, EngineEvent, Outcome};
use blitzdl_core::hls::{parts_dir_for, run_hls_download};

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

// ---------------------------------------------------------------- server ----

struct HlsServer {
    base: String,
    hits: Arc<Mutex<HashMap<String, usize>>>,
    _handle: std::thread::JoinHandle<()>,
}

impl HlsServer {
    /// Each route is `(path, body)`; all paths must start with `/`.
    fn new(routes: Vec<(String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(Mutex::new(routes.into_iter().collect()));
        let hits = Arc::new(Mutex::new(HashMap::new()));
        let (r, h) = (Arc::clone(&routes), Arc::clone(&hits));
        let handle = std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (r, h) = (Arc::clone(&r), Arc::clone(&h));
                std::thread::spawn(move || serve(conn, &r, &h));
            }
        });
        Self {
            base: format!("http://{addr}"),
            hits,
            _handle: handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// How many times `path` was requested.
    fn hits_of(&self, path: &str) -> usize {
        *self.hits.lock().unwrap().get(path).unwrap_or(&0)
    }
}

fn serve(stream: TcpStream, routes: &Mutex<HashMap<String, Vec<u8>>>, hits: &Mutex<HashMap<String, usize>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // drain headers
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.trim_end().is_empty() {
            break;
        }
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    *hits.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
    let body = routes.lock().unwrap().get(&path).cloned();
    let mut stream = stream;
    match body {
        Some(b) => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                b.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&b);
        }
        None => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
    let _ = stream.flush();
}

// ---------------------------------------------------------------- helpers ---

fn pattern_data(len: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(len);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..len {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        v.push((x >> 24) as u8);
    }
    v
}

/// The default HLS AES-128 IV: media sequence number, big-endian, 16 bytes.
fn seq_iv(seq: u64) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[8..].copy_from_slice(&seq.to_be_bytes());
    iv
}

/// Whole-block AES-128-CBC encrypt (mirror of the engine's decrypt_segment:
/// payloads are 16-byte multiples, no padding).
fn cbc_encrypt(data: &[u8], key: &[u8; 16], iv: [u8; 16]) -> Vec<u8> {
    let mut buf = data.to_vec();
    assert_eq!(buf.len() % 16, 0, "test payload must be 16-byte aligned");
    let mut enc = Aes128CbcEnc::new_from_slices(key, &iv).unwrap();
    for chunk in buf.chunks_exact_mut(16) {
        let block = GenericArray::from_mut_slice(chunk);
        enc.encrypt_block_mut(block);
    }
    buf
}

fn media_playlist(seg_uris: &[String], extra_headers: &[&str], vod: bool) -> String {
    let mut pl = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n");
    for h in extra_headers {
        pl.push_str(h);
        pl.push('\n');
    }
    for u in seg_uris {
        pl.push_str("#EXTINF:4.0,\n");
        pl.push_str(u);
        pl.push('\n');
    }
    if vod {
        pl.push_str("#EXT-X-ENDLIST\n");
    }
    pl
}

fn opts_for(url: &str, output: &std::path::Path) -> DownloadOptions {
    let mut opts = DownloadOptions::new(url, output).unwrap();
    opts.threads = 4;
    opts.max_retries = 2;
    opts
}

fn quiet_events() -> tokio::sync::mpsc::UnboundedSender<EngineEvent> {
    tokio::sync::mpsc::unbounded_channel().0
}

fn temp_output(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("blitzdl-hls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&dir);
    // stale parts from an earlier run would fake "resume" state
    let _ = std::fs::remove_dir_all(parts_dir_for(&dir));
    dir
}

// ----------------------------------------------------------------- tests ----

/// Plain unencrypted VOD playlist: output is the exact segment concatenation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain_vod_playlist_joins_segments() {
    let segs: Vec<Vec<u8>> = (0..5).map(|i| pattern_data(16 * (i + 3))).collect();
    let expected: Vec<u8> = segs.iter().flatten().cloned().collect();

    let mut routes = Vec::new();
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            routes.push((format!("/plain/seg{i}.ts"), s.clone()));
            format!("seg{i}.ts")
        })
        .collect();
    routes.push((
        "/plain/index.m3u8".into(),
        media_playlist(&seg_uris, &[], true).into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("plain.ts");
    let opts = opts_for(&server.url("/plain/index.m3u8"), &out);
    let outcome = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    // parts dir cleaned up on success
    assert!(!parts_dir_for(&out).exists());
    assert_eq!(server.hits_of("/plain/index.m3u8"), 1);
}

/// AES-128 playlist without an explicit IV: each segment uses the default
/// media-sequence IV and must come out decrypted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aes128_default_seq_iv_decrypts_segments() {
    let key: [u8; 16] = pattern_data(16).try_into().unwrap();
    let segs: Vec<Vec<u8>> = (0..4).map(|i| pattern_data(16 * (i + 4))).collect();
    let expected: Vec<u8> = segs.iter().flatten().cloned().collect();

    let mut routes = vec![("/aes/enc.key".to_string(), key.to_vec())];
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            // seq == index here (no EXT-X-MEDIA-SEQUENCE)
            let cipher = cbc_encrypt(s, &key, seq_iv(i as u64));
            routes.push((format!("/aes/seg{i}.ts"), cipher));
            format!("seg{i}.ts")
        })
        .collect();
    routes.push((
        "/aes/index.m3u8".into(),
        media_playlist(
            &seg_uris,
            &["#EXT-X-KEY:METHOD=AES-128,URI=\"enc.key\""],
            true,
        )
        .into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("aes.ts");
    let opts = opts_for(&server.url("/aes/index.m3u8"), &out);
    let outcome = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), expected, "AES decryption wrong");
}

/// Master playlist with two variants: the higher-bandwidth one wins.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn master_playlist_picks_highest_bandwidth() {
    let low_body = pattern_data(2048);
    let high_body = pattern_data(2048 * 3);

    let master = format!(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000,RESOLUTION=640x360\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\nhigh/index.m3u8\n"
    );
    let routes = vec![
        ("/master.m3u8".to_string(), master.into_bytes()),
        (
            "/low/index.m3u8".to_string(),
            media_playlist(&["low.ts".into()], &[], true).into_bytes(),
        ),
        ("/low/low.ts".to_string(), low_body),
        (
            "/high/index.m3u8".to_string(),
            media_playlist(&["high.ts".into()], &[], true).into_bytes(),
        ),
        ("/high/high.ts".to_string(), high_body.clone()),
    ];
    let server = HlsServer::new(routes);

    let out = temp_output("master.ts");
    let opts = opts_for(&server.url("/master.m3u8"), &out);
    let outcome = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), high_body);
    assert_eq!(server.hits_of("/low/index.m3u8"), 0, "low variant must not be fetched");
    assert_eq!(server.hits_of("/high/index.m3u8"), 1);
}

/// A live playlist (no `#EXT-X-ENDLIST`) must be refused outright.
#[tokio::test]
async fn live_playlist_is_rejected() {
    let routes = vec![(
        "/live/index.m3u8".to_string(),
        media_playlist(&["seg0.ts".into()], &[], false).into_bytes(),
    )];
    let server = HlsServer::new(routes);

    let out = temp_output("live.ts");
    let opts = opts_for(&server.url("/live/index.m3u8"), &out);
    let err = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .err()
        .expect("live playlist must fail");
    assert!(
        err.to_string().to_ascii_lowercase().contains("live"),
        "unexpected error: {err}"
    );
    assert!(!out.exists());
}

/// Resume: pre-existing non-empty part files are skipped (no re-download),
/// missing ones are fetched, output still ends up byte-perfect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_skips_existing_parts() {
    let segs: Vec<Vec<u8>> = (0..6).map(|i| pattern_data(16 * (i + 2))).collect();
    let expected: Vec<u8> = segs.iter().flatten().cloned().collect();

    let mut routes = Vec::new();
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            routes.push((format!("/resume/seg{i}.ts"), s.clone()));
            format!("seg{i}.ts")
        })
        .collect();
    routes.push((
        "/resume/index.m3u8".into(),
        media_playlist(&seg_uris, &[], true).into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("resume.ts");
    // Simulate an interrupted run: segments 0 and 3 already on disk.
    let parts = parts_dir_for(&out);
    std::fs::create_dir_all(&parts).unwrap();
    std::fs::write(parts.join("000000.ts"), &segs[0]).unwrap();
    std::fs::write(parts.join("000003.ts"), &segs[3]).unwrap();

    let opts = opts_for(&server.url("/resume/index.m3u8"), &out);
    let outcome = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert_eq!(server.hits_of("/resume/seg0.ts"), 0, "existing part re-downloaded");
    assert_eq!(server.hits_of("/resume/seg3.ts"), 0, "existing part re-downloaded");
    for i in [1, 2, 4, 5] {
        assert_eq!(server.hits_of(&format!("/resume/seg{i}.ts")), 1);
    }
    assert!(!parts_dir_for(&out).exists());
}

/// fMP4: the `#EXT-X-MAP` init segment is prepended before all segments.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fmp4_init_segment_is_prepended() {
    let init = pattern_data(1024);
    let segs: Vec<Vec<u8>> = (0..3).map(|i| pattern_data(16 * (i + 5))).collect();
    let mut expected = init.clone();
    expected.extend(segs.iter().flatten());

    let mut routes = vec![("/fmp4/init.mp4".to_string(), init)];
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            routes.push((format!("/fmp4/seg{i}.m4s"), s.clone()));
            format!("seg{i}.m4s")
        })
        .collect();
    routes.push((
        "/fmp4/index.m3u8".into(),
        media_playlist(&seg_uris, &["#EXT-X-MAP:URI=\"init.mp4\""], true).into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("fmp4.ts");
    let opts = opts_for(&server.url("/fmp4/index.m3u8"), &out);
    let outcome = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert_eq!(server.hits_of("/fmp4/init.mp4"), 1);
}

/// Progress events must carry per-segment chunks (one unit per segment)
/// so the UI can render a segment-level strip while the byte total is
/// unknown up front.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn progress_reports_per_segment_chunks() {
    let segs: Vec<Vec<u8>> = (0..4).map(|i| pattern_data(1024 * 1024 + i * 1024)).collect();
    let expected: Vec<u8> = segs.iter().flatten().cloned().collect();

    let mut routes = Vec::new();
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            routes.push((format!("/progress/seg{i}.ts"), s.clone()));
            format!("seg{i}.ts")
        })
        .collect();
    routes.push((
        "/progress/index.m3u8".into(),
        media_playlist(&seg_uris, &[], true).into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("progress.ts");
    let mut opts = opts_for(&server.url("/progress/index.m3u8"), &out);
    // Pace it so the task lives for a few progress ticks.
    opts.speed_limit_bps = Some(1024 * 1024);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = run_hls_download(&opts, tx, CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");

    let mut saw_progress = false;
    let mut saw_speed = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Progress {
            total,
            speed_bps,
            chunks,
            ..
        } = ev
        {
            assert_eq!(
                total,
                blitzdl_core::engine::UNKNOWN_SIZE,
                "HLS byte total is unknown up front"
            );
            assert_eq!(chunks.len(), 4, "one chunk per segment");
            for c in &chunks {
                assert_eq!(c.end - c.start, 2, "segment mode: two-unit span");
                assert!(c.downloaded <= 2, "0=pending, 1=fetching, 2=done");
            }
            if speed_bps > 0 {
                saw_speed = true;
            }
            saw_progress = true;
        }
    }
    assert!(saw_progress, "no Progress event observed");
    assert!(saw_speed, "HLS progress never reported a non-zero speed");
    assert_eq!(std::fs::read(&out).unwrap(), expected);
}

/// Static partition: with 2 workers and 4 segments the regions are [0,2)
/// and [2,4), so both regions start fetching at once — progress must show
/// two segments marked 1 (fetching) from *different* regions.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workers_partition_regions_and_report_fetching() {
    let segs: Vec<Vec<u8>> = (0..4).map(|_| pattern_data(512 * 1024)).collect();
    let mut routes = Vec::new();
    let seg_uris: Vec<String> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            routes.push((format!("/part/seg{i}.ts"), s.clone()));
            format!("seg{i}.ts")
        })
        .collect();
    routes.push((
        "/part/index.m3u8".into(),
        media_playlist(&seg_uris, &[], true).into_bytes(),
    ));
    let server = HlsServer::new(routes);

    let out = temp_output("part.ts");
    let mut opts = opts_for(&server.url("/part/index.m3u8"), &out);
    opts.threads = 2;
    // Pace it so both in-flight segments stay visible across ticks.
    opts.speed_limit_bps = Some(512 * 1024);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = run_hls_download(&opts, tx, CancelToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Completed { .. }), "{outcome:?}");

    let mut cross_region = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::Progress { chunks, .. } = ev {
            let live: Vec<u32> = chunks
                .iter()
                .filter(|c| c.downloaded == 1)
                .map(|c| c.index)
                .collect();
            if let (Some(min), Some(max)) = (live.iter().min(), live.iter().max()) {
                if live.len() >= 2 && max - min >= 2 {
                    cross_region = true;
                }
            }
        }
    }
    assert!(
        cross_region,
        "expected segments from different worker regions fetched concurrently"
    );
    assert_eq!(std::fs::read(&out).unwrap(), segs.concat());
}

/// A 4xx on a segment fails the task (no infinite retry loop).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_segment_fails_task() {
    let routes = vec![(
        "/broken/index.m3u8".to_string(),
        media_playlist(&["seg0.ts".into(), "missing.ts".into()], &[], true).into_bytes(),
    )];
    let server = HlsServer::new(routes);

    let out = temp_output("broken.ts");
    let opts = opts_for(&server.url("/broken/index.m3u8"), &out);
    let err = run_hls_download(&opts, quiet_events(), CancelToken::new())
        .await
        .err()
        .expect("missing segment must fail the task");
    assert!(
        err.to_string().contains("404"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output must be produced on failure");
    // parts dir survives for a later resume
    assert!(parts_dir_for(&out).exists());
}
