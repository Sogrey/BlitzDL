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
                let id = manager.add_task_from_meta(meta).map_err(|e| {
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
                opts.checksum = checksum.clone();
                opts.request_timeout = std::time::Duration::from_secs(cli.timeout.max(5));
                if let Some(ua) = &cli.user_agent {
                    opts.user_agent = ua.clone();
                }
                ids.push(manager.add_task(opts));
            }
        }
    }
    let _ = single;

    // ---- bars --------------------------------------------------------------------
    let multi = if cli.quiet { None } else { Some(MultiProgress::new()) };
    let mut bars: HashMap<u64, ProgressBar> = HashMap::new();
    if let Some(mp) = &multi {
        for &id in &ids {
            let Some(info) = manager.task_info(id) else { continue };
            let bar = mp.add(ProgressBar::new_spinner());
            bar.set_style(active_style(info.total));
            bar.set_message(format!("{}", info.filename));
            bars.insert(id, bar);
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
            Ok(ManagerEvent::TaskUpdated(info)) => update_bar(&bars, &info, &manager),
            Ok(ManagerEvent::TaskRemoved { id, .. }) => {
                if let Some(bar) = bars.remove(&id) {
                    bar.finish_and_clear();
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
            if info.total != 0 && info.total != UNKNOWN_SIZE {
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
            bar.set_message(format!("{} [校验 {}]", info.filename, info.checksum_algo.unwrap_or("")));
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
