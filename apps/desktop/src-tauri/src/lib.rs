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

struct DesktopState {
    manager: DownloadManager,
    /// A "blitzdl://add?url=…" link that launched the app cold, parked for
    /// the frontend to pick up once its listeners are ready.
    pending_link: std::sync::Mutex<Option<String>>,
}

/// Extract the download URL from `blitzdl://add?url=<encoded>` arguments.
/// Only http(s) targets are accepted; everything else is ignored.
fn parse_deep_link_url(args: impl Iterator<Item = String>) -> Option<String> {
    for arg in args {
        let Ok(u) = url::Url::parse(&arg) else { continue };
        if u.scheme() == "blitzdl"
            && u.host_str().is_some_and(|h| h.eq_ignore_ascii_case("add"))
        {
            for (k, v) in u.query_pairs() {
                if k == "url" {
                    let target = v.into_owned();
                    if target.starts_with("http://") || target.starts_with("https://") {
                        return Some(target);
                    }
                }
            }
        }
    }
    None
}

/// Warm path (app already running): focus the window and push the URL to
/// the frontend, which opens the pre-filled "new task" dialog.
fn emit_deep_link(app: &AppHandle, url: String) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let _ = app.emit("deep-link-add", url);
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

/// Consume a `blitzdl://add?url=…` link that launched the app cold.
#[tauri::command]
fn take_deep_link(state: State<'_, DesktopState>) -> Option<String> {
    state.pending_link.lock().unwrap().take()
}

/// Absolute path of the bundled (unpacked MV3) browser extension on this
/// machine, for the in-app "Load unpacked" install guide. Returned as a
/// plain string with the `\\?\` extended-length prefix stripped (it
/// confuses browsers' file pickers and the registry).
fn extension_dir(app: &AppHandle) -> Option<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(res) = app.path().resource_dir() {
        candidates.push(res.join("extension"));
    }
    // NSIS flattens everything next to the binary; resource_dir can point
    // somewhere unexpected on some installs, so also try the exe dir.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("extension"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            candidates.push(anc.join("apps").join("extension"));
        }
    }
    candidates.into_iter().find_map(|p| {
        if p.join("manifest.json").is_file() {
            let s = p.display().to_string();
            Some(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
        } else {
            None
        }
    })
}

/// Absolute path of the bundled (unpacked MV3) browser extension on this
/// machine, for the in-app "Load unpacked" fallback guide.
#[tauri::command]
fn browser_extension_path(app: AppHandle) -> Option<String> {
    extension_dir(&app)
}

/// Open the browser's extension management page on top of the user's
/// existing session (the "guided install" entry point). Prefers Edge on
/// Windows, falls back to Chrome, then to the OS default handler.
#[tauri::command]
fn open_extensions_page() -> std::result::Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let edge = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ]
        .iter()
        .find(|p| std::path::Path::new(p).is_file());
        if let Some(exe) = edge {
            std::process::Command::new(exe)
                .arg("edge://extensions/")
                .spawn()
                .map_err(|e| format!("无法启动 Edge：{e}"))?;
            return Ok(());
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-a")
            .arg("Google Chrome")
            .arg("chrome://extensions/")
            .spawn()
            .map_err(|e| format!("无法启动 Chrome：{e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        for (cmd, url) in [
            ("microsoft-edge", "edge://extensions/"),
            ("google-chrome", "chrome://extensions/"),
            ("chromium", "chrome://extensions/"),
        ] {
            if std::process::Command::new(cmd).arg(url).spawn().is_ok() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Reveal a folder in the OS file manager.
#[tauri::command]
fn open_in_file_manager(path: String) -> std::result::Result<(), String> {
    #[cfg(target_os = "windows")]
    let prog = "explorer";
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(target_os = "linux")]
    let prog = "xdg-open";
    // Not `status()`: explorer exits with 1 even on success.
    std::process::Command::new(prog)
        .arg(&path)
        .spawn()
        .map_err(|e| format!("无法打开 {}: {e}", path))?;
    Ok(())
}

pub fn run() -> Result<()> {
    let manager = DownloadManager::new();
    let manager_for_events = manager.clone();

    tauri::Builder::default()
        // Must stay the FIRST plugin (single-instance contract). A
        // `blitzdl://` launch while the app is already running lands here.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(url) = parse_deep_link_url(argv.into_iter()) {
                emit_deep_link(app, url);
            } else if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        .manage(DesktopState {
            manager,
            pending_link: std::sync::Mutex::new(None),
        })
        .setup(move |app| {
            // Dev builds can't rely on the installer having registered the
            // protocol; register it for the current user (HKCU). Release
            // builds get it from the NSIS template (deep_link_protocols).
            #[cfg(all(windows, debug_assertions))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let _ = app.deep_link().register_all();
            }

            // Cold start via a `blitzdl://` link: the frontend is not
            // loaded yet, so park the URL for `take_deep_link` instead of
            // emitting into the void.
            if let Some(url) = parse_deep_link_url(std::env::args()) {
                let state = app.state::<DesktopState>();
                *state.pending_link.lock().unwrap() = Some(url);
            }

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
            take_deep_link,
            browser_extension_path,
            open_extensions_page,
            open_in_file_manager,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| blitzdl_core::Error::Other(e.into()))?;
    Ok(())
}
