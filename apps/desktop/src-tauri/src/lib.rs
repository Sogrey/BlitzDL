//! BlitzDL desktop app (Tauri 2) — thin adapter between the shared
//! [`DownloadManager`] and the webview:
//!
//! - commands: add / pause / resume / remove tasks, global limit, resume
//!   from sidecar metadata, scan a folder for resumables
//! - events: `task-updated` / `task-removed` broadcast to the UI

use std::path::PathBuf;

use blitzdl_core::checksum::ChecksumSpec;
use blitzdl_core::engine::DownloadOptions;
use blitzdl_core::manager::{DownloadManager, ManagerEvent, TaskInfo};
use blitzdl_core::{util, Result};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Clone)]
struct DesktopState {
    manager: DownloadManager,
}

fn parse_headers(raw: &[String]) -> std::result::Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for h in raw {
        let Some((name, value)) = h.split_once(':') else {
            return Err(format!("invalid header `{h}` (expect `Name: value`)"));
        };
        out.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(out)
}

#[tauri::command]
fn list_tasks(state: State<'_, DesktopState>) -> Vec<TaskInfo> {
    state.manager.list_tasks()
}

#[tauri::command]
fn default_download_dir(app: AppHandle) -> String {
    app.path()
        .download_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| ".".into())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddTaskArgs {
    url: String,
    /// Directory to save into.
    output_dir: String,
    /// Optional explicit file name (defaults to URL / Content-Disposition).
    filename: Option<String>,
    threads: Option<u32>,
    /// Human form (`2MB`) or raw bytes-per-second.
    speed_limit: Option<String>,
    /// e.g. `sha256:<hex>`.
    checksum: Option<String>,
    proxy: Option<String>,
    user_agent: Option<String>,
    headers: Option<Vec<String>>,
    /// Allow the managed yt-dlp fallback for video pages (default true).
    allow_ytdlp: Option<bool>,
}

#[tauri::command]
async fn add_task(
    state: State<'_, DesktopState>,
    args: AddTaskArgs,
) -> std::result::Result<u64, String> {
    if args.url.trim().is_empty() {
        return Err("URL 不能为空".into());
    }
    let dir = PathBuf::from(&args.output_dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("无法创建目录 {}: {e}", dir.display()))?;
    let output = match args.filename {
        Some(ref name) if !name.trim().is_empty() => dir.join(name.trim()),
        _ => dir,
    };
    let mut opts =
        DownloadOptions::new(args.url.trim().to_owned(), output).map_err(|e| e.to_string())?;
    if let Some(t) = args.threads {
        opts.threads = t.max(1);
    }
    if let Some(limit_text) = args
        .speed_limit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let bps = match limit_text.parse::<u64>() {
            Ok(bps) => bps,
            Err(_) => util::parse_speed(limit_text)
                .ok_or_else(|| format!("无法解析限速 `{limit_text}`"))?,
        };
        opts.speed_limit_bps = if bps == 0 { None } else { Some(bps) };
    }
    if let Some(spec) = args
        .checksum
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let c = ChecksumSpec::parse(spec)
            .ok_or("校验格式应为 sha256:<hex> 或 md5:<hex>")?;
        opts.checksum = Some(c);
    }
    if let Some(proxy) = args
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        opts.proxy = Some(proxy.to_string());
    }
    if let Some(ua) = args
        .user_agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        opts.user_agent = ua.to_string();
    }
    if let Some(headers) = &args.headers {
        opts.headers = parse_headers(headers)?;
    }
    if let Some(allow) = args.allow_ytdlp {
        opts.allow_ytdlp = allow;
    }
    Ok(state.manager.add_task(opts))
}

#[tauri::command]
fn pause_task(state: State<'_, DesktopState>, id: u64) -> bool {
    state.manager.pause_task(id)
}

// async: the manager spawns its pump/cleanup with `tokio::spawn`, which
// panics (→ fail-fast abort, 0xc0000409) from a non-runtime thread — the
// default for *synchronous* Tauri commands. AppHandle is used instead of a
// State reference because async commands with references must return
// Result (tauri requirement) and hit borrowck issues.
#[tauri::command]
async fn resume_task(app: AppHandle, id: u64) -> std::result::Result<bool, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    Ok(manager.resume_task(id))
}

#[tauri::command]
async fn remove_task(
    app: AppHandle,
    id: u64,
    delete_files: bool,
) -> std::result::Result<bool, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    Ok(manager.remove_task(id, delete_files))
}

#[tauri::command]
fn set_global_limit(state: State<'_, DesktopState>, bytes_per_sec: Option<u64>) {
    state.manager.set_global_speed_limit(bytes_per_sec);
}

#[tauri::command]
fn global_limit(state: State<'_, DesktopState>) -> Option<u64> {
    match state.manager.global_speed_limit() {
        0 => None,
        v => Some(v),
    }
}

#[tauri::command]
async fn resume_from_meta(
    app: AppHandle,
    meta_path: String,
) -> std::result::Result<u64, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    manager.add_task_from_meta(std::path::Path::new(&meta_path))
}

/// A resumable task found on disk.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ResumableEntry {
    meta_path: String,
    url: String,
    filename: String,
    downloaded: u64,
    total: u64,
}

/// List `.blitzdl.json` sidecars in the top level of a directory
/// (the "resume unfinished downloads from last session" entry point).
#[tauri::command]
fn scan_resumables(
    state: State<'_, DesktopState>,
    dir: String,
) -> std::result::Result<Vec<ResumableEntry>, String> {
    let _ = state; // manager is used by resume_from_meta; keep signature stable
    let dir_path = PathBuf::from(&dir);
    let mut out: Vec<ResumableEntry> = Vec::new();
    let entries = std::fs::read_dir(&dir_path)
        .map_err(|e| format!("无法读取目录 {}: {e}", dir_path.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.ends_with(".blitzdl.json"))
            != Some(true)
        {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(meta) = blitzdl_core::meta::TaskMeta::parse_and_validate(&raw) {
                let (downloaded, total, url) =
                    (meta.downloaded_bytes(), meta.total_size, meta.url);
                out.push(ResumableEntry {
                    meta_path: path.display().to_string(),
                    filename: PathBuf::from(&meta.output)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    url,
                    downloaded,
                    total,
                });
            }
        }
    }
    out.sort_by(|a, b| b.total.cmp(&a.total));
    Ok(out)
}

pub fn run() -> Result<()> {
    let manager = DownloadManager::new();
    let manager_for_events = manager.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(DesktopState { manager })
        .setup(move |app| {
            let app = app.handle().clone();
            let mut rx = manager_for_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ManagerEvent::TaskUpdated(info)) => {
                            let _ = app.emit("task-updated", info);
                        }
                        Ok(ManagerEvent::TaskRemoved { id, deleted_files }) => {
                            let _ = app.emit(
                                "task-removed",
                                serde_json::json!({ "id": id, "deletedFiles": deleted_files }),
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_tasks,
            default_download_dir,
            add_task,
            pause_task,
            resume_task,
            remove_task,
            set_global_limit,
            global_limit,
            resume_from_meta,
            scan_resumables,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| blitzdl_core::Error::Other(e.into()))?;
    Ok(())
}
