//! `blitzdl` — CLI front-end for the BlitzDL engine.
//!
//! Drives the shared [`DownloadManager`] so single and batch jobs use the
//! same code path as the desktop app: one indicatif bar per task, `-L`
//! limits the whole run through the shared bucket, Ctrl+C pauses everything
//! with resumable sidecar metadata.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use blitzdl_core::checksum::ChecksumSpec;
use blitzdl_core::engine::{DownloadOptions, UNKNOWN_SIZE};
use blitzdl_core::manager::{DownloadManager, ManagerEvent, TaskInfo, TaskStatus};
use blitzdl_core::util;
use clap::Parser;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};

#[derive(Debug, Parser)]
#[command(
    name = "blitzdl",
    version,
    about = "⚡ BlitzDL — a fast, free multithreaded downloader",
    long_about = "⚡ BlitzDL — a fast, free multithreaded downloader in pure Rust.\n\n\
        Multithreaded chunked HTTP(S) download with resumable progress,\n\
        speed limiting, checksum verification, proxy and batch support."
)]
struct Cli {
    /// URL(s) to download
    #[arg(value_name = "URL")]
    urls: Vec<String>,

    /// Read URLs from a file (one per line, `#` starts a comment)
    #[arg(short, long, value_name = "FILE")]
    batch: Option<PathBuf>,

    /// Output file (single URL) or output directory
    #[arg(short, long, value_name = "PATH")]
    output: Option<PathBuf>,

    /// Concurrent connections
    #[arg(short = 't', long, default_value_t = 8)]
    threads: u32,

    /// Speed limit for the whole run, e.g. `2MB` `512KB` `1.5MiB`
    #[arg(short = 'L', long, value_name = "SPEED")]
    limit: Option<String>,

    /// Verify checksum after download, e.g. `sha256:<hex>` (single task only)
    #[arg(short = 'c', long, value_name = "SPEC")]
    checksum: Option<String>,

    /// Proxy (http:// / https:// / socks5://)
    #[arg(short = 'x', long, value_name = "URL")]
    proxy: Option<String>,

    /// Extra request header `Name: value` (repeatable)
    #[arg(short = 'H', long = "header", value_name = "H")]
    headers: Vec<String>,

    /// Resume task(s) from `<file>.blitzdl.json` metadata (repeatable)
    #[arg(short = 'r', long, value_name = "META")]
    resume: Vec<PathBuf>,

    /// Force a fresh download even when resume data exists
    #[arg(long)]
    no_resume: bool,

    /// Hide progress bars; print only result lines
    #[arg(short, long)]
    quiet: bool,

    /// Request timeout in seconds
    #[arg(long, default_value_t = 60)]
    timeout: u64,

    /// Custom User-Agent
    #[arg(short = 'A', long, value_name = "UA")]
    user_agent: Option<String>,

    /// Prefer IPv6 (default prefers IPv4; many networks have broken IPv6
    /// routes to some CDNs which collapse multithread throughput)
    #[arg(long)]
    ipv6: bool,

    /// Use the OS resolver's natural address ordering (happy-eyeballs)
    #[arg(long)]
    any_ip: bool,

    /// Show the per-segment BitComet/迅雷 style view (segment strip + one
    /// line per thread) in addition to the total progress bar
    #[arg(short = 'S', long)]
    segments: bool,

    /// Skip the managed yt-dlp fallback for video pages (HTML sniffing
    /// still applies; direct links and m3u8 are unaffected)
    #[arg(long)]
    no_ytdlp: bool,

    /// Preserve the server's `Last-Modified` as the local file mtime on success
    #[arg(long)]
    keep_mtime: bool,

    /// Relink ("换源续传"): with --resume META, switch the paused task to a
    /// NEW URL of the same file — same size + Range support required, saved
    /// progress is kept. Detects (never bypasses) `cf-mitigated` walls.
    #[arg(long, value_name = "URL")]
    relink_url: Option<String>,
}

enum Target {
    Url(String),
    Meta(PathBuf),
}

#[tokio::main]
async fn main() {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    let code = match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("blitzdl: {e:#}");
            2
        }
    };
    // Give indicatif a beat to flush its ANSI state before exiting.
    std::process::exit(code as i32);
}

async fn run(cli: Cli) -> Result<u8> {
    let task_count = cli.urls.len() + cli.resume.len() + usize::from(cli.batch.is_some());
    if cli.checksum.is_some() && task_count > 1 {
        bail!("--checksum only makes sense for a single task");
    }
    if cli.relink_url.is_some() {
        if cli.resume.len() != 1 || !cli.urls.is_empty() {
            bail!("--relink-url requires exactly one --resume META and no positional URL");
        }
    }
    let checksum = match &cli.checksum {
        Some(spec) => Some(
            ChecksumSpec::parse(spec)
                .with_context(|| format!("invalid --checksum `{spec}`"))?,
        ),
        None => None,
    };
    let headers = parse_headers(&cli.headers)?;
    let limit = match &cli.limit {
        Some(text) => Some(
            util::parse_speed(text).with_context(|| format!("invalid --limit `{text}`"))?,
        ),
        None => None,
    };

    // ---- target list ---------------------------------------------------------
    let mut targets: Vec<Target> = Vec::new();
    for url in &cli.urls {
        targets.push(Target::Url(url.clone()));
    }
    if let Some(batch) = &cli.batch {
        let text = std::fs::read_to_string(batch)
            .with_context(|| format!("cannot read {}", batch.display()))?;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let url = line.split_whitespace().next().unwrap_or("");
            if !url.contains("://") {
                bail!("invalid batch line (no URL): {line}");
            }
            targets.push(Target::Url(url.to_string()));
        }
    }
    for meta in &cli.resume {
        targets.push(Target::Meta(normalize_meta_path(meta)));
    }
    if targets.is_empty() {
        bail!("no URL given (positional, --batch or --resume)");
    }

    // ---- manager ---------------------------------------------------------------
    let manager = DownloadManager::new();
    if let Some(bps) = limit {
        manager.set_global_speed_limit(Some(bps));
    }

    // ---- enqueue ---------------------------------------------------------------
    let single = targets.len() == 1;
    let mut ids = Vec::with_capacity(targets.len());
    for target in &targets {
        match target {
            Target::Meta(meta) => {
                let relink = cli.relink_url.clone();
                let keep_mtime = cli.keep_mtime;
                let id = manager
                    .add_task_from_meta_with(meta, |o| {
                        if let Some(new) = &relink {
                            o.url = new.clone();
                            o.allow_validator_change = true;
                        }
                        if keep_mtime {
                            o.preserve_mtime = Some(true);
                        }
                    })
                    .map_err(|e| {
                        anyhow::anyhow!("cannot resume from {}: {e}", meta.display())
                    })?;
                ids.push(id);
            }
            Target::Url(url) => {
                let out = match &cli.output {
                    Some(path) => {
                        // Batch downloads require a directory target.
                        if !single {
                            let is_dir =
                                path.is_dir() || (!path.exists() && path.extension().is_none());
                            if !is_dir {
                                bail!("batch download needs --output to be a directory");
                            }
                        }
                        path.clone()
                    }
                    None => PathBuf::from("."),
                };
                let mut opts = DownloadOptions::new(url.clone(), out)?;
                opts.threads = cli.threads.max(1);
                opts.proxy = cli.proxy.clone();
                opts.headers = headers.clone();
                opts.try_resume = !cli.no_resume;
                opts.allow_ytdlp = !cli.no_ytdlp;
                opts.checksum = checksum.clone();
                opts.request_timeout = std::time::Duration::from_secs(cli.timeout.max(5));
                if cli.keep_mtime {
                    opts.preserve_mtime = Some(true);
                }
                if let Some(ua) = &cli.user_agent {
                    opts.user_agent = ua.clone();
                }
                if cli.ipv6 {
                    opts.ip_version = blitzdl_core::engine::IpVersion::V6Preferred;
                } else if cli.any_ip {
                    opts.ip_version = blitzdl_core::engine::IpVersion::Any;
                }
                ids.push(manager.add_task(opts));
            }
        }
    }
    let _ = single;

    // ---- bars --------------------------------------------------------------------
    let multi = if cli.quiet {
        None
    } else {
        Some(MultiProgress::new())
    };
    let show_segments = cli.segments && multi.is_some();
    // Segment view needs a terminal that can redraw multiple lines; fall
    // back to plain bars when stdout is not a TTY (e.g. piped / CI logs).
    let show_segments = if show_segments { is_stdout_tty() } else { false };
    let mut bars: HashMap<u64, ProgressBar> = HashMap::new();
    // Per-task extra lines for the segment view: total + one per chunk.
    let mut seg_bars: HashMap<u64, SegView> = HashMap::new();
    if let Some(mp) = &multi {
        for &id in &ids {
            let Some(info) = manager.task_info(id) else { continue };
            let bar = mp.add(ProgressBar::new_spinner());
            bar.set_style(active_style(info.total));
            bar.set_message(format!("{}", info.filename));
            if show_segments {
                bar.set_draw_target(indicatif::ProgressDrawTarget::hidden());
                let total_line = mp.add(ProgressBar::new_spinner());
                let n_chunks = info.chunks.len().max(info.threads as usize).max(1);
                let lines: Vec<ProgressBar> = (0..n_chunks)
                    .map(|_| {
                        let p = mp.add(ProgressBar::new_spinner());
                        p.set_style(
                            ProgressStyle::with_template("{msg}")
                                .unwrap_or_else(|_| ProgressStyle::default_spinner()),
                        );
                        p
                    })
                    .collect();
                seg_bars.insert(
                    id,
                    SegView {
                        total: total_line,
                        strip: bar,
                        lines,
                    },
                );
            } else {
                bars.insert(id, bar);
            }
        }
    }

    // ---- event pump -----------------------------------------------------------------
    let mut rx = manager.subscribe();
    let mut ctrl_c = std::pin::pin!(tokio::signal::ctrl_c());
    let mut ctrl_count = 0usize;

    loop {
        if manager.active_count() == 0 {
            break;
        }
        let ev = tokio::select! {
            ev = rx.recv() => Some(ev),
            _ = &mut ctrl_c => {
                ctrl_count += 1;
                ctrl_c.set(tokio::signal::ctrl_c());
                if ctrl_count == 1 {
                    // First Ctrl+C: pause everything; progress is resumable.
                    let infos = manager.list_tasks();
                    for info in infos.iter().filter(|i| !i.status.is_terminal()) {
                        manager.pause_task(info.id);
                    }
                    eprintln!(
                        "\n已请求暂停全部任务。进度已保存，可用 `blitzdl -r <文件>.blitzdl.json` 恢复。再次 Ctrl+C 强制退出。"
                    );
                    None
                } else {
                    if let Some(mp) = &multi { mp.clear().ok(); }
                    std::process::exit(130);
                }
            }
        };
        let Some(ev) = ev else { continue };
        match ev {
            Ok(ManagerEvent::TaskUpdated(info)) => {
                if show_segments && seg_bars.contains_key(&info.id) {
                    update_seg_view(&seg_bars, &info);
                } else {
                    update_bar(&bars, &info, &manager);
                }
            }
            Ok(ManagerEvent::TaskRemoved { id, .. }) => {
                if let Some(bar) = bars.remove(&id) {
                    bar.finish_and_clear();
                }
                if let Some(seg) = seg_bars.remove(&id) {
                    seg.finish_and_clear();
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
    if let Some(mp) = &multi {
        mp.clear().ok();
    }

    // ---- summary ----------------------------------------------------------------------
    let infos = manager.list_tasks();
    let mut failures = 0u8;
    for info in &infos {
        match info.status {
            TaskStatus::Completed => {
                println!(
                    "✓ {} ({} → {})",
                    info.filename,
                    util::fmt_bytes(info.downloaded),
                    info.output
                );
            }
            TaskStatus::Paused => {
                let meta = format!("{}.blitzdl.json", info.output);
                println!(
                    "⏸ {} — 已暂停于 {}/{}；恢复: blitzdl -r \"{}\"",
                    info.filename,
                    util::fmt_bytes(info.downloaded),
                    util::fmt_bytes(info.total),
                    meta
                );
            }
            TaskStatus::Failed => {
                failures += 1;
                println!(
                    "✗ {} — {}",
                    info.filename,
                    info.error.as_deref().unwrap_or("unknown error")
                );
            }
            other => {
                println!("? {} — 状态 {other:?}", info.filename);
            }
        }
    }
    Ok(if failures > 0 { 1 } else { 0 })
}

// ---------------------------------------------------------------- helpers --

/// True when stdout is an interactive terminal (redraw-friendly).
fn is_stdout_tty() -> bool {
    #[cfg(windows)]
    {
        // Console API without extra deps: GetConsoleMode on the handle.
        const STD_OUTPUT_HANDLE: u32 = 4294967291; // (DWORD)-11
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(nStdHandle: u32) -> *mut core::ffi::c_void;
            fn GetConsoleMode(hConsoleHandle: *mut core::ffi::c_void, lpMode: *mut u32) -> i32;
        }
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h.is_null() {
                return false;
            }
            let mut mode: u32 = 0;
            GetConsoleMode(h, &mut mode) != 0
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal()
    }
}

/// Segment view: total line + segment strip + one line per thread.
struct SegView {
    /// Aggregate: `filename 45.2%  25.36 MB/56.11 MB  3.21 MB/s ETA 00:12`
    total: ProgressBar,
    /// The BitComet/迅雷-style segment strip.
    strip: ProgressBar,
    /// Per-thread detail rows.
    lines: Vec<ProgressBar>,
}

impl SegView {
    fn finish_and_clear(self) {
        self.total.finish_and_clear();
        self.strip.finish_and_clear();
        for l in self.lines {
            l.finish_and_clear();
        }
    }
}

/// Render one `█`-style segment strip. In segment mode (`seg_mode`) chunks
/// aggregate into cells with three states: finished / fetching / pending.
fn render_strip(
    chunks: &[blitzdl_core::manager::ChunkProgress],
    total: u64,
    cells: usize,
    seg_mode: bool,
) -> String {
    if seg_mode {
        let n = chunks.len();
        if n == 0 {
            return "·".repeat(cells);
        }
        let mut covered = vec![0usize; cells];
        let mut finished = vec![0usize; cells];
        let mut live = vec![0usize; cells];
        for c in chunks {
            let s = ((c.index as usize) * cells / n).min(cells - 1);
            let e = (((c.index as usize) + 1) * cells / n).min(cells).max(s + 1);
            for i in s..e {
                covered[i] += 1;
                if c.downloaded >= 2 {
                    finished[i] += 1;
                } else if c.downloaded == 1 {
                    live[i] += 1;
                }
            }
        }
        let mut buf = String::with_capacity(cells);
        for i in 0..cells {
            buf.push(if covered[i] > 0 && finished[i] == covered[i] {
                '█'
            } else if live[i] > 0 {
                '▒'
            } else {
                '·'
            });
        }
        return buf;
    }
    let total = if total == 0 { chunks.len() as u64 } else { total };
    if total == 0 || chunks.is_empty() {
        return "·".repeat(cells);
    }
    let mut buf: Vec<char> = vec!['·'; cells];
    for c in chunks {
        let chunk_len = c.end.saturating_sub(c.start);
        let frac_done = c.downloaded.min(chunk_len) as f64 / total as f64;
        let frac_range = chunk_len as f64 / total as f64;
        let start = ((c.start as f64 / total as f64) * cells as f64).floor() as usize;
        let end = ((start as f64 + frac_range * cells as f64).ceil() as usize).min(cells);
        let done_end = ((start as f64 + frac_done * cells as f64).ceil() as usize).min(cells);
        for i in start..end {
            buf[i] = if i < done_end { '█' } else { '░' };
        }
    }
    buf.into_iter().collect()
}

/// Segments done / total (segment mode: 2 = finished, 1 = fetching).
fn seg_done_count(chunks: &[blitzdl_core::manager::ChunkProgress]) -> usize {
    chunks.iter().filter(|c| c.downloaded >= 2).count()
}

fn update_seg_view(views: &HashMap<u64, SegView>, info: &TaskInfo) {
    let Some(v) = views.get(&info.id) else {
        return;
    };
    match info.status {
        TaskStatus::Queued | TaskStatus::Resolving => {
            v.total.set_message(format!("{} [解析中…]", info.filename));
        }
        TaskStatus::Downloading | TaskStatus::Verifying => {
            let unknown = info.total == 0 || info.total == UNKNOWN_SIZE;
            // HLS/segment tasks keep the segment view even after completion.
            let seg_mode = info.segment_mode && !info.chunks.is_empty();
            let seg_done = seg_done_count(&info.chunks);
            let seg_total = info.chunks.len();
            let pct = if seg_mode {
                (seg_done as f64 / seg_total.max(1) as f64) * 100.0
            } else if unknown {
                0.0f64
            } else {
                (info.downloaded as f64 / info.total as f64) * 100.0
            };
            let eta = if unknown || info.speed_bps == 0 {
                "--:--".to_string()
            } else {
                let secs = (info.total - info.downloaded) / info.speed_bps;
                format!("{:02}:{:02}", secs / 60, secs % 60)
            };
            let status_label = if info.status == TaskStatus::Verifying {
                format!("校验({})", info.checksum_algo.as_deref().unwrap_or(""))
            } else {
                "下载中".to_string()
            };
            let amount = if seg_mode {
                format!("分片 {}/{}", seg_done, seg_total)
            } else if unknown {
                format!("{} / ?", util::fmt_bytes(info.downloaded))
            } else {
                format!("{} / {}", util::fmt_bytes(info.downloaded), util::fmt_bytes(info.total))
            };
            v.total.set_message(format!(
                "{} {}  {}  {}/s  ETA {}  [{}] {}线程",
                info.filename,
                format_args!("{:5.1}%", pct),
                amount,
                util::fmt_bytes(info.speed_bps),
                eta,
                status_label,
                info.threads,
            ));
            v.strip.set_message(format!(
                "  {}  {}",
                render_strip(&info.chunks, info.total, 40, seg_mode),
                if seg_mode { "分片视图" } else { "分段视图" },
            ));
            // Fetching segments are marked 1 by the engine (2 = done).
            let fetching: std::collections::HashSet<usize> = if seg_mode {
                info.chunks
                    .iter()
                    .filter(|c| c.downloaded == 1)
                    .map(|c| c.index as usize)
                    .collect()
            } else {
                std::collections::HashSet::new()
            };
            for (i, line) in v.lines.iter().enumerate() {
                // Segment mode: each row tracks the i-th *pending* segment, so
                // finished ones scroll out instead of freezing the view.
                let chunk = if seg_mode {
                    info.chunks.iter().filter(|c| c.downloaded < 2).nth(i)
                } else {
                    info.chunks.get(i)
                };
                let Some(c) = chunk else {
                    let label = if seg_mode {
                        format!("分片{:>2}", i + 1)
                    } else {
                        format!("线程{:>2}", i + 1)
                    };
                    line.set_message(format!("  {} {}", label, if seg_mode { "—  全部完成" } else { "—" }));
                    continue;
                };
                let chunk_len = c.end.saturating_sub(c.start);
                if seg_mode {
                    let state = if fetching.contains(&(c.index as usize)) {
                        "下载中"
                    } else {
                        "等待"
                    };
                    line.set_message(format!("  分片{:>2}  {}  {}", c.index + 1, state, util::fmt_bytes(info.downloaded)));
                    continue;
                }
                let state = if c.downloaded >= chunk_len {
                    "已完成"
                } else if info.status == TaskStatus::Downloading {
                    "接收数据"
                } else {
                    "等待"
                };
                line.set_message(format!(
                    "  线程{:>2} {:>10} / {:<10} {}",
                    i + 1,
                    util::fmt_bytes(c.downloaded),
                    util::fmt_bytes(chunk_len),
                    state,
                ));
            }
        }
        TaskStatus::Completed => {
            v.total.finish_with_message(format!(
                "✓ {} ({})",
                info.filename,
                util::fmt_bytes(info.downloaded)
            ));
            v.strip.finish_and_clear();
            for l in &v.lines {
                l.finish_and_clear();
            }
        }
        TaskStatus::Paused => {
            v.total.finish_with_message(format!("⏸ {} — 已暂停", info.filename));
            v.strip.finish_and_clear();
            for l in &v.lines {
                l.finish_and_clear();
            }
        }
        TaskStatus::Failed => {
            v.total.finish_with_message(format!(
                "✗ {} — {}",
                info.filename,
                info.error.as_deref().unwrap_or("unknown")
            ));
            v.strip.finish_and_clear();
            for l in &v.lines {
                l.finish_and_clear();
            }
        }
    }
}

fn parse_headers(raw: &[String]) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for h in raw {
        let Some((name, value)) = h.split_once(':') else {
            bail!("invalid header `{h}` (expect `Name: value`)");
        };
        out.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(out)
}

/// Accept both `file.zip` and `file.zip.blitzdl.json` for `--resume`.
fn normalize_meta_path(path: &Path) -> PathBuf {
    if path
        .extension()
        .map(|e| e == "json")
        .unwrap_or(false)
        && path.file_name().map(|n| n.to_string_lossy().ends_with(".blitzdl.json"))
            == Some(true)
    {
        path.to_path_buf()
    } else {
        let mut os = path.as_os_str().to_os_string();
        os.push(".blitzdl.json");
        PathBuf::from(os)
    }
}

fn active_style(total: u64) -> ProgressStyle {
    if total != 0 && total != UNKNOWN_SIZE {
        ProgressStyle::with_template(
            "{spinner:.yellow} {wide_msg} {bar:26.yellow/black} {bytes}/{total_bytes} {bytes_per_sec} ETA {eta}",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("##>-")
    } else {
        ProgressStyle::with_template("{spinner:.yellow} {wide_msg} → {bytes} {bytes_per_sec}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner())
    }
}

/// Segment-mode bar: position = finished segments, length = segment count.
fn seg_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.yellow} {wide_msg} {bar:26.yellow/black} {pos}/{len} {bytes_per_sec}")
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("##>-")
}

fn update_bar(bars: &HashMap<u64, ProgressBar>, info: &TaskInfo, manager: &DownloadManager) {
    let Some(bar) = bars.get(&info.id) else {
        return;
    };
    match info.status {
        TaskStatus::Queued | TaskStatus::Resolving => {
            bar.set_style(active_style(0));
            bar.set_message(format!("{} [{}]", info.filename, "解析中"));
        }
        TaskStatus::Downloading => {
            let unknown = info.total == 0 || info.total == UNKNOWN_SIZE;
            if info.segment_mode && !info.chunks.is_empty() {
                // HLS segment mode: the bar tracks finished segments.
                let seg_done = seg_done_count(&info.chunks);
                let seg_total = info.chunks.len();
                bar.set_style(seg_style());
                bar.set_length(seg_total as u64);
                bar.set_position(seg_done as u64);
                bar.set_message(format!(
                    "{} [分片 {}/{} · {}线程]",
                    info.filename, seg_done, seg_total, info.threads
                ));
            } else if !unknown {
                bar.set_style(active_style(info.total));
                bar.set_length(info.total);
                bar.set_position(info.downloaded);
                bar.set_message(format!(
                    "{} [{}线程]",
                    info.filename, info.threads
                ));
            } else {
                bar.set_style(active_style(0));
                bar.set_position(info.downloaded);
                bar.set_message(format!(
                    "{} [{}线程, 大小未知]",
                    info.filename, info.threads
                ));
            }
        }
        TaskStatus::Verifying => {
            bar.set_style(active_style(0));
            bar.set_message(format!("{} [校验 {}]", info.filename, info.checksum_algo.as_deref().unwrap_or("")));
        }
        TaskStatus::Completed => {
            bar.set_style(active_style(0));
            bar.finish_with_message(format!(
                "✓ {} ({})",
                info.filename,
                util::fmt_bytes(info.downloaded)
            ));
        }
        TaskStatus::Paused => {
            bar.set_style(active_style(0));
            bar.finish_with_message(format!("⏸ {} — 已暂停", info.filename));
        }
        TaskStatus::Failed => {
            bar.set_style(active_style(0));
            bar.finish_with_message(format!(
                "✗ {} — {}",
                info.filename,
                info.error.as_deref().unwrap_or("unknown")
            ));
        }
    }
    let _ = manager; // kept for future group-level status line
}
