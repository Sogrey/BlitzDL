//! BlitzDL desktop app (Tauri 2) — thin adapter between the shared
//! [`DownloadManager`] and the webview:
//!
//! - commands: add / pause / resume / remove tasks, global limit, resume
//!   from sidecar metadata, scan a folder for resumables
//! - events: `task-updated` / `task-removed` broadcast to the UI

use std::path::PathBuf;
use std::sync::Arc;

use blitzdl_core::checksum::ChecksumSpec;
use blitzdl_core::engine::DownloadOptions;
use blitzdl_core::manager::{DownloadManager, ManagerEvent, TaskInfo, TaskStatus};
use blitzdl_core::{util, Result};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_log::{Target, TargetKind};

mod dailylog;
mod handoff;
mod store;
use store::TaskStore;

struct DesktopState {
    manager: DownloadManager,
    /// A "blitzdl://add?url=…" link that launched the app cold, parked for
    /// the frontend to pick up once its listeners are ready.
    pending_link: std::sync::Mutex<Option<String>>,
}

/// Log URLs with the query string stripped: target links often carry
/// signed tokens (`X-Amz-Signature`, `auth`…, presigned CDN URLs) that must
/// not land in a persistent log file.
fn redact_url(raw: &str) -> String {
    let cleaned = raw.replace('\n', "").replace('\r', "");
    match cleaned.split_once('?') {
        Some((base, _)) if base.contains("/") => format!("{base}?…"),
        _ => cleaned,
    }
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
    /// Per-task "preserve server mtime" choice: `None` follows the global
    /// default, `Some(bool)` overrides it.
    preserve_mtime: Option<bool>,
}

#[tauri::command]
async fn add_task(
    state: State<'_, DesktopState>,
    store: State<'_, Arc<TaskStore>>,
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
    opts.preserve_mtime = args.preserve_mtime;
    // Persist the resumable options before handing them to the manager, so a
    // restart can rebuild the task with the same headers/proxy/checksum.
    let opts_for_store = opts.clone();
    let id = state.manager.add_task(opts);
    log::info!(
        "新建任务 #{id}：{} → {}（{} 线程）",
        redact_url(&args.url.trim()),
        state
            .manager
            .task_info(id)
            .map(|i| i.filename.clone())
            .unwrap_or_default(),
        args.threads.unwrap_or_default()
    );
    if let Some(info) = state.manager.task_info(id) {
        store.upsert(info, Some(&opts_for_store));
    }
    Ok(id)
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

// ---- global defaults (settings.json) --------------------------------------

/// Global defaults persisted next to tasks.json. Deliberately tiny and
/// self-contained: a missing/corrupt file just means "factory defaults".
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AppSettings {
    /// Default for the per-task "preserve server mtime" option; an explicit
    /// per-task choice always wins.
    default_preserve_mtime: bool,
}

fn settings_path(app: &AppHandle) -> std::result::Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("cannot resolve app data dir: {e}"))?;
    Ok(dir.join("settings.json"))
}

fn read_settings(app: &AppHandle) -> AppSettings {
    let Ok(path) = settings_path(app) else {
        return AppSettings::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn write_settings(app: &AppHandle, settings: &AppSettings) -> std::result::Result<(), String> {
    let path = settings_path(app)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

#[tauri::command]
fn default_preserve_mtime(app: AppHandle, state: State<'_, DesktopState>) -> bool {
    // The manager holds the live value (the settings file may not exist yet).
    let _ = app;
    state.manager.default_preserve_mtime()
}

#[tauri::command]
fn set_default_preserve_mtime(app: AppHandle, state: State<'_, DesktopState>, on: bool) -> std::result::Result<(), String> {
    state.manager.set_default_preserve_mtime(on);
    write_settings(
        &app,
        &AppSettings {
            default_preserve_mtime: on,
        },
    )
}

#[tauri::command]
async fn resume_from_meta(
    app: AppHandle,
    store: State<'_, Arc<TaskStore>>,
    meta_path: String,
) -> std::result::Result<u64, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    let id = manager.add_task_from_meta(std::path::Path::new(&meta_path))?;
    if let Some(info) = manager.task_info(id) {
        let opts = manager.task_opts(id);
        store.upsert(info, opts.as_ref());
    }
    Ok(id)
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

/// Fixed extension ID, locked by the manifest "key" field (hash of the
/// CRX public key). Rotated in 0.3.2 after the 0.3.1 signing key leaked
/// into a remote commit — the old ID is dead and must not be reused.
const EXTENSION_ID: &str = "dpmihmfoalenmdodnpkapinocedodcpl";
/// Public GUpdate manifest for the force-install policy. Edge/Chrome block
/// file:// and loopback (127.0.0.1) update URLs. Chrome accepts self-hosted
/// https sources; Edge on machines NOT joined to an AD domain additionally
/// restricts force-installs to Edge Add-ons store items only — there the
/// guided install (developer mode) is the supported path.
///
/// Points straight at raw.githubusercontent.com. It used to be wrapped in the
/// ghfast.top mirror, but that domain went NXDOMAIN on 2026-12-17 and took
/// every dependent URL with it — a browser that cannot fetch this file
/// silently never installs the extension, so a dead third party is worse than
/// a slow origin. Same rule as the updater manifest: no mirror by default.
const CHROME_EXT_UPDATE_URL: &str =
    "https://raw.githubusercontent.com/Sogrey/BlitzDL/gh-pages/extension/update.xml";

/// Browser policy registry roots (HKLM) for extension force-install.
/// Edge entry is only written on AD-domain machines (store-only rule).
#[cfg(windows)]
fn force_policy_roots() -> Vec<(&'static str, &'static str, Option<&'static str>)> {
    // (display name, list root, update URL for our entry; None = skip)
    let domain_joined = is_ad_domain_joined();
    let chrome_root = "SOFTWARE\\Policies\\Google\\Chrome\\ExtensionInstallForcelist";
    let mut roots = vec![
        ("Edge", "SOFTWARE\\Policies\\Microsoft\\Edge\\ExtensionInstallForcelist", None),
        ("Chrome", chrome_root, Some(CHROME_EXT_UPDATE_URL)),
    ];
    if domain_joined {
        // On domain machines Edge can also force-install from our source.
        // NOTE: currently store-only on non-domain; keep None until the
        // extension is published to Edge Add-ons.
        roots[0].2 = Some(CHROME_EXT_UPDATE_URL);
    }
    roots
}

/// Best-effort AD domain membership check (NetGetJoinInformation).
#[cfg(windows)]
fn is_ad_domain_joined() -> bool {
    #[repr(C)]
    struct JoinInfo {
        level: i32,
        name: *mut u16,
    }
    #[link(name = "netapi32")]
    unsafe extern "system" {
        fn NetGetJoinInformation(server: *const u16, ctx: *mut *mut JoinInfo, out_level: *mut i32) -> u32;
        fn NetApiBufferFree(buf: *mut core::ffi::c_void) -> u32;
    }
    unsafe {
        let mut info: *mut JoinInfo = std::ptr::null_mut();
        let mut level: i32 = 0;
        let rc = NetGetJoinInformation(std::ptr::null(), &mut info, &mut level);
        if rc != 0 {
            return false;
        }
        // JoinType 3 = NetSetupDomainName (1=workstation standalone, 2=workgroup)
        let joined = !info.is_null() && (*info).level == 3;
        if !info.is_null() {
            NetApiBufferFree(info.cast());
        }
        joined
    }
}

/// Elevated helper body: write (install=true) or delete (false) the
/// force-install policy entries. Runs in the runas child process.
/// List-policies: value names MUST be numbers ("1","2",…), so find a free
/// slot (or reuse the one already holding our entry) — never clobber
/// another product's entry.
#[cfg(windows)]
fn force_ext_policy_apply(install: bool) -> std::result::Result<Vec<String>, String> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_SET_VALUE};
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut applied = Vec::new();
    for (name, root, update_url) in force_policy_roots() {
        let Some(url) = update_url else { continue };
        let entry = format!("{};{}", EXTENSION_ID, url);
        let key = match hklm.open_subkey_with_flags(root, KEY_SET_VALUE) {
            Ok(k) => k,
            Err(_) => hklm.create_subkey(root).map_err(|e| format!("创建策略键失败（{name}）：{e}"))?.0,
        };
        if install {
            // Find our previous slot or the first free numeric name.
            let mut slot: Option<String> = None;
            for i in 1..=50 {
                let vname = i.to_string();
                match key.get_value::<String, _>(&vname) {
                    Ok(existing) if existing == entry => { slot = Some(vname); break; }
                    Ok(_) => continue,
                    Err(_) => { if slot.is_none() { slot = Some(vname) } continue; }
                }
            }
            let slot = slot.ok_or("策略列表已满（1-50 被占用）")?;
            key.set_value(&slot, &entry)
                .map_err(|e| format!("写入策略失败（{name}）：{e}"))?;
            applied.push(name.to_string());
        } else {
            // Delete any numeric slot holding our entry.
            for i in 1..=50 {
                let vname = i.to_string();
                if let Ok(v) = key.get_value::<String, _>(&vname) {
                    if v.split(';').next() == Some(EXTENSION_ID) {
                        let _ = key.delete_value(&vname);
                    }
                }
            }
            applied.push(name.to_string());
        }
    }
    if install && applied.is_empty() {
        return Err("当前环境无可用的强制安装目标（Edge 非域仅限商店；未检测到 Chrome 策略路径可写？）".into());
    }
    Ok(applied)
}

/// Elevated-child entry point. Called from run() when the process was
/// relaunched via ShellExecute "runas" with --install-force-ext /
/// --remove-force-ext. Returns Some(exit_code) when handled.
#[cfg(windows)]
fn run_force_ext_helper(args: Vec<String>) -> Option<i32> {
    let install = args.iter().any(|a| a == "--install-force-ext");
    let remove = args.iter().any(|a| a == "--remove-force-ext");
    if !install && !remove {
        return None;
    }
    match force_ext_policy_apply(install) {
        Ok(_) => Some(0),
        Err(e) => {
            eprintln!("[blitzdl] force-ext helper: {e}");
            Some(1)
        }
    }
}

/// Relaunch the current exe elevated (UAC prompt once) with the given
/// extra arguments, using ShellExecuteW with the "runas" verb.
#[cfg(windows)]
fn relaunch_elevated(extra_args: &[String]) -> std::result::Result<(), String> {
    fn wide(s: &str) -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            verb: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("无法定位程序：{e}"))?
        .display()
        .to_string();
    let params = extra_args
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ");
    unsafe {
        let res = ShellExecuteW(
            0,
            wide("runas").as_ptr(),
            wide(&exe).as_ptr(),
            wide(&params).as_ptr(),
            std::ptr::null(),
            0,
        );
        if res <= 32 {
            return Err("未获得管理员权限（UAC 被取消或拒绝）".into());
        }
    }
    Ok(())
}

/// Admin one-click: force-install the extension via HKLM browser policy.
/// One UAC prompt; Chrome force-installs from the public update source.
/// Edge on non-domain machines is store-only (OFFICIAL restriction) —
/// there the result tells the user to use the guided install instead.
#[cfg(windows)]
#[tauri::command]
fn install_browser_extension_admin() -> std::result::Result<Vec<String>, String> {
    relaunch_elevated(&["--install-force-ext".to_string()])?;

    // The elevated child writes asynchronously; poll the policy keys to
    // confirm (typically < 2s once UAC is accepted).
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let mut done = Vec::new();
        for (name, root, url) in force_policy_roots() {
            if url.is_none() { continue; }
            let mut found = false;
            if let Ok(k) = hklm.open_subkey(root) {
                for i in 1..=50 {
                    let vname = i.to_string();
                    if let Ok(v) = k.get_value::<String, _>(&vname) {
                        if v.split(';').next() == Some(EXTENSION_ID) {
                            found = true;
                            break;
                        }
                    }
                }
            }
            if found {
                done.push(name.to_string());
            }
        }
        if !done.is_empty() {
            return Ok(done);
        }
    }
    Err("策略写入未确认（可能 UAC 被取消）；请重试或改用引导式安装".into())
}

/// Remove the force-install policy (also elevated).
#[cfg(windows)]
#[tauri::command]
fn remove_browser_extension_admin() -> std::result::Result<(), String> {
    relaunch_elevated(&["--remove-force-ext".to_string()])?;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    Ok(())
}

/// Open the project's release page in the default browser. This is the manual
/// escape hatch when the in-app updater cannot reach any download URL: the
/// user still gets the installer with one click instead of a dead-end error.
#[tauri::command]
fn open_releases_page() -> std::result::Result<(), String> {
    const URL: &str = "https://github.com/Sogrey/BlitzDL/releases/latest";
    #[cfg(target_os = "windows")]
    {
        // rundll32 keeps this windowless (`start` would flash a console).
        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(URL)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(URL)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(URL)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }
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

/// Open the app's log directory in the OS file manager (creates it if
/// empty — e.g. the very first run before anything was logged).
#[tauri::command]
fn open_logs_dir(app: AppHandle) -> std::result::Result<(), String> {
    let dir = app.path().app_log_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建日志目录 {}: {e}", dir.display()))?;
    #[cfg(target_os = "windows")]
    let prog = "explorer";
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(target_os = "linux")]
    let prog = "xdg-open";
    std::process::Command::new(prog)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("无法打开 {}: {e}", dir.display()))?;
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

/// Open a downloaded file with the OS default application ("打开").
#[tauri::command]
fn open_file(path: String) -> std::result::Result<(), String> {
    if !std::path::Path::new(&path).is_file() {
        return Err(format!("文件不存在或已被移动：{path}"));
    }
    #[cfg(target_os = "windows")]
    let prog = "explorer"; // `explorer <file>` delegates to the default handler
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(target_os = "linux")]
    let prog = "xdg-open";
    // Not `status()`: explorer exits with 1 even on success.
    std::process::Command::new(prog)
        .arg(&path)
        .spawn()
        .map_err(|e| format!("无法打开 {path}：{e}"))?;
    Ok(())
}

/// Reveal a file in the OS file manager with the file selected
/// ("打开所在文件夹"). `open_in_file_manager` opens a directory; this one
/// points the manager at a file inside it.
#[tauri::command]
fn show_in_folder(path: String) -> std::result::Result<(), String> {
    if !std::path::Path::new(&path).is_file() {
        return Err(format!("文件不存在或已被移动：{path}"));
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{path}"));
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        // `open -R` reveals in Finder with the file selected.
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(&path);
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        // No /select equivalent: open the containing directory.
        let dir = std::path::Path::new(&path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| path.clone());
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&dir);
        c
    };
    cmd.spawn().map_err(|e| format!("无法定位 {path}：{e}"))?;
    Ok(())
}

/// Restart a completed task from zero ("重新下载"): fresh download with the
/// original options, no sidecar resume. Lets a user whose file was deleted
/// externally re-fetch it without removing the task first.
#[tauri::command]
async fn redownload_task(app: AppHandle, id: u64) -> std::result::Result<bool, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    Ok(manager.redownload_task(id))
}

// ---- 换源续传（relink） -----------------------------------------------------

/// Pre-check result for switching a paused/failed task to a new URL. `ok`
/// mirrors the manager's acceptance rules so the dialog can show exactly
/// what would happen before the user commits.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RelinkCheck {
    ok: bool,
    reason: Option<String>,
    /// New source's reported size (when the server reports one).
    total: Option<u64>,
    supports_range: bool,
}

fn build_relink_opts(manager: &DownloadManager, id: u64, new_url: &str) -> std::result::Result<DownloadOptions, String> {
    let info = manager
        .task_info(id)
        .ok_or_else(|| "任务不存在".to_string())?;
    let mut opts = manager.task_opts(id).ok_or_else(|| "任务参数缺失".to_string())?;
    if info.total == 0 || info.total == blitzdl_core::engine::UNKNOWN_SIZE {
        return Err("原任务大小未知，无法比对，拒绝换源".into());
    }
    opts.url = new_url.to_string();
    Ok(opts)
}

#[tauri::command]
async fn probe_relink(
    app: AppHandle,
    id: u64,
    new_url: String,
) -> std::result::Result<RelinkCheck, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    let Some(info) = manager.task_info(id) else {
        return Err("任务不存在".into());
    };
    let opts = build_relink_opts(&manager, id, &new_url)?;
    let probe = blitzdl_core::engine::probe_url(&opts)
        .await
        .map_err(|e| e.to_string())?;
    let Some(total) = probe.total else {
        return Ok(RelinkCheck {
            ok: false,
            reason: Some("新源未报告文件大小（流式响应），无法换源".into()),
            total: None,
            supports_range: probe.supports_range,
        });
    };
    if total != info.total {
        return Ok(RelinkCheck {
            ok: false,
            reason: Some(format!(
                "新源大小与原任务不一致（新 {total} / 原 {}），已拒绝",
                info.total
            )),
            total: probe.total,
            supports_range: probe.supports_range,
        });
    }
    if !probe.supports_range {
        return Ok(RelinkCheck {
            ok: false,
            reason: Some("新源不支持断点续传（Range），换源将丢弃现有进度，已拒绝".into()),
            total: probe.total,
            supports_range: false,
        });
    }
    Ok(RelinkCheck {
        ok: true,
        reason: None,
        total: probe.total,
        supports_range: true,
    })
}

/// Switch a paused/failed task to a new URL of the same file. The engine
/// adopts the saved progress (size/Range checks enforced in the manager)
/// and records the new URL + validator in the sidecar on the next save.
#[tauri::command]
async fn relink_task(
    app: AppHandle,
    id: u64,
    new_url: String,
) -> std::result::Result<(), String> {
    let manager = app.state::<DesktopState>().manager.clone();
    let opts = build_relink_opts(&manager, id, &new_url)?;
    let probe = blitzdl_core::engine::probe_url(&opts)
        .await
        .map_err(|e| e.to_string())?;
    manager.relink_task(id, &new_url, probe)?;
    if let Some(store) = app.try_state::<Arc<TaskStore>>() {
        if let Some(info) = manager.task_info(id) {
            let opts = manager.task_opts(id).unwrap_or_else(DownloadOptions::default);
            store.upsert(info, Some(&opts));
            if let Err(e) = store.flush() {
                log::error!("换源后任务快照落盘失败: {e}");
            }
        }
    }
    log::info!("任务 #{id} 换源续传 → {}", redact_url(&new_url));
    Ok(())
}

/// Move a completed task's output file to a new directory ("另存为" — a
/// move, not a copy). The rewritten path is persisted immediately so
/// "open" / "show in folder" keep working after the move, and survive a
/// restart (the event forwarder only upserts info snapshots, which keep
/// the stale options record).
#[tauri::command]
async fn move_task_file(
    app: AppHandle,
    id: u64,
    dest_dir: String,
) -> std::result::Result<String, String> {
    let manager = app.state::<DesktopState>().manager.clone();
    let info = manager
        .move_completed_file(id, std::path::Path::new(&dest_dir))
        .map_err(|e| e.to_string())?;
    if let Some(store) = app.try_state::<Arc<TaskStore>>() {
        if let Some(opts) = manager.task_opts(id) {
            store.upsert(info.clone(), Some(&opts));
        }
        if let Err(e) = store.flush() {
            log::error!("另存为后任务快照落盘失败: {e}");
        }
    }
    log::info!("任务 #{} 另存为 → {}", id, info.output);
    Ok(info.output)
}

/// Whether the output file of a task still exists (drives the disabled
/// state of the completed-task file actions). `None` for unknown tasks.
#[tauri::command]
fn task_file_exists(state: State<'_, DesktopState>, id: u64) -> Option<bool> {
    state.manager.task_file_exists(id)
}


pub fn run() -> Result<()> {
    // Elevated helper child (relaunched via runas with --install-force-ext
    // / --remove-force-ext): do the policy write and exit before any GUI
    // / single-instance machinery kicks in.
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().collect();
        #[cfg(windows)]
        if let Some(code) = run_force_ext_helper(args) {
            std::process::exit(code);
        }
        #[cfg(not(windows))]
        let _ = args;
    }

    let manager = DownloadManager::new();
    let manager_for_events = manager.clone();

    // Handler registration is target-dependent (see below), so the builder
    // is built up first and `.run()` is called at the end.
    let builder = tauri::Builder::default()
        // Must stay the FIRST plugin (single-instance contract). A
        // `blitzdl://` launch while the app is already running lands here.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(url) = parse_deep_link_url(argv.into_iter()) {
                log::info!("深度链接唤起: {}", redact_url(&url));
                emit_deep_link(app, url);
            } else if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        // Self-update: checks the latest.json published with each Release,
        // verifies the minisign signature and hands the download to the OS
        // installer. Signing is independent of Windows Authenticode — no
        // OV/EV certificate is needed for updates to work.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // Daily log files (`app_log_dir`/blitzdl-YYYY-MM-DD.log) via a
        // custom `DateBased` fern target — one file per day, newest 14 kept,
        // instead of the stock single size-rotated file. Stdout stays for
        // `pnpm tauri dev` visibility. Only key events are logged — task
        // progress stays out (it lives in tasks.json + the UI). When the
        // log dir cannot be resolved we fall back to the stock LogDir
        // target rather than losing file logging entirely.
        .plugin({
            let mut builder = tauri_plugin_log::Builder::new()
                .targets([Target::new(TargetKind::Stdout)])
                // Line timestamps in local time (the daily file name from
                // `dailylog` is local too — keep both consistent).
                .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                .level(if cfg!(debug_assertions) {
                    log::LevelFilter::Debug
                } else {
                    log::LevelFilter::Info
                });
            match dailylog::daily_dispatch() {
                Some(dispatch) => {
                    builder = builder.targets([
                        Target::new(TargetKind::Stdout),
                        Target::new(TargetKind::Dispatch(dispatch)),
                    ]);
                }
                None => {
                    builder = builder.targets([
                        Target::new(TargetKind::Stdout),
                        Target::new(TargetKind::LogDir {
                            file_name: Some("blitzdl".into()),
                        }),
                    ]);
                }
            }
            builder.build()
        })
        .manage(DesktopState {
            manager,
            pending_link: std::sync::Mutex::new(None),
        })
        .setup(move |app| {
            // ---- task list persistence --------------------------------
            // Snapshot every task into the app-data dir so the list survives
            // a restart, and restore it *before* the frontend can ask for
            // `list_tasks`. Restored tasks stay inert (paused) — nothing
            // resumes downloading without the user pressing continue.
            let store = {
                let dir = app.path().app_data_dir().map_err(|e| {
                    std::io::Error::other(format!("cannot resolve app data dir: {e}"))
                })?;
                std::fs::create_dir_all(&dir)?;
                Arc::new(TaskStore::load(dir.join("tasks.json")))
            };
            log::info!(
                "BlitzDL v{} 启动，任务快照：{}",
                env!("CARGO_PKG_VERSION"),
                store.path().display()
            );
            {
                let restored = store.records();
                log::info!("从快照恢复 {} 个任务（恢复后保持已暂停）", restored.len());
                let manager = app.state::<DesktopState>().manager.clone();
                // `restore_task` spawns its placeholder handle, which needs a
                // Tokio context — `setup` runs on the main thread.
                tauri::async_runtime::block_on(async move {
                    for (info, opts) in restored {
                        manager.restore_task(info, opts.to_opts());
                    }
                });
            }
            store.clone().spawn_flusher();
            app.manage(store);

            // ---- global defaults --------------------------------------
            // settings.json currently holds only the mtime default; a
            // missing/corrupt file just means factory defaults.
            {
                let settings = read_settings(app.handle());
                app.state::<DesktopState>()
                    .manager
                    .set_default_preserve_mtime(settings.default_preserve_mtime);
            }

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
                log::info!("深度链接冷启动: {}", redact_url(&url));
                let state = app.state::<DesktopState>();
                *state.pending_link.lock().unwrap() = Some(url);
            }

            // Extension hand-off over loopback (see handoff.rs). The warm
            // path for downloads: the extension asks first, so nothing is
            // cancelled unless we answer 200 — a user who declines (or an app
            // that is not running) leaves the download in the browser.
            {
                let handle = app.handle().clone();
                let started = handoff::start(move |url| {
                    log::info!("扩展交来下载: {}", redact_url(&url));
                    emit_deep_link(&handle, url);
                });
                match started {
                    Some(port) => log::info!("扩展回环桥监听 127.0.0.1:{port}"),
                    None => log::warn!(
                        "扩展回环桥未能绑定 127.0.0.1:{:?}（端口被占用）——扩展将回退到浏览器下载",
                        handoff::PORT_RANGE
                    ),
                }
            }

            let app = app.handle().clone();
            let mut rx = manager_for_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ManagerEvent::TaskUpdated(info)) => {
                            // Progress events are frequent; the store coalesces
                            // them behind a dirty flag and flushes on a timer.
                            if let Some(store) = app.try_state::<Arc<TaskStore>>() {
                                store.upsert(info.clone(), None);
                            }
                            // Log state transitions only — a log line per
                            // progress tick would bury the useful events.
                            match info.status {
                                TaskStatus::Completed => log::info!(
                                    "任务完成 #{} {} ({})",
                                    info.id,
                                    info.filename,
                                    util::fmt_bytes(info.downloaded)
                                ),
                                TaskStatus::Failed => {
                                    // One-line diagnostic summary: retry
                                    // budget burned and rescue activity —
                                    // answers "why did it fail" in the log.
                                    let mut diag: Vec<String> = Vec::new();
                                    if info.retries > 0 {
                                        diag.push(format!("重试 {} 次", info.retries));
                                    }
                                    if info.rescue_published > 0 {
                                        diag.push(format!(
                                            "救援命中 {}/{}",
                                            info.rescue_hits, info.rescue_published
                                        ));
                                    }
                                    if info.accel_disabled {
                                        diag.push("加速判定未达标".into());
                                    }
                                    let suffix = if diag.is_empty() {
                                        String::new()
                                    } else {
                                        format!("（{}）", diag.join("，"))
                                    };
                                    log::error!(
                                        "任务失败 #{} {}：{}{suffix}",
                                        info.id,
                                        info.filename,
                                        info.error.as_deref().unwrap_or("未知错误")
                                    );
                                }
                                TaskStatus::Paused => log::info!(
                                    "任务暂停 #{} {} ({}/{})",
                                    info.id,
                                    info.filename,
                                    util::fmt_bytes(info.downloaded),
                                    util::fmt_bytes(info.total.max(info.downloaded))
                                ),
                                _ => {}
                            }
                            let _ = app.emit("task-updated", info);
                        }
                        Ok(ManagerEvent::TaskRemoved { id, deleted_files }) => {
                            log::info!(
                                "任务移除 #{id}（{}）",
                                if deleted_files { "同时删除文件" } else { "保留文件" }
                            );
                            if let Some(store) = app.try_state::<Arc<TaskStore>>() {
                                store.remove(id);
                            }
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
        });

    // The admin force-install commands only exist on Windows, and
    // `generate_handler!` expands to direct symbol references — listing them
    // unconditionally breaks the Linux/macOS build. Register them per target.
    #[cfg(windows)]
    let builder = builder.invoke_handler(tauri::generate_handler![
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
        open_logs_dir,
        install_browser_extension_admin,
        remove_browser_extension_admin,
        open_extensions_page,
        open_releases_page,
        open_in_file_manager,
        open_file,
        show_in_folder,
        move_task_file,
        task_file_exists,
        redownload_task,
        probe_relink,
        relink_task,
        default_preserve_mtime,
        set_default_preserve_mtime,
    ]);
    #[cfg(not(windows))]
    let builder = builder.invoke_handler(tauri::generate_handler![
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
        open_logs_dir,
        open_extensions_page,
        open_releases_page,
        open_in_file_manager,
        open_file,
        show_in_folder,
        move_task_file,
        task_file_exists,
        redownload_task,
        probe_relink,
        relink_task,
        default_preserve_mtime,
        set_default_preserve_mtime,
    ]);

    let app = builder
        .build(tauri::generate_context!())
        .map_err(|e| blitzdl_core::Error::Other(e.into()))?;
    // The store flushes on a timer; this closes the gap between the last
    // progress event and the process going away (e.g. quitting mid-download).
    app.run(|handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            if let Some(store) = handle.try_state::<Arc<TaskStore>>() {
                if let Err(e) = store.flush() {
                    log::error!("退出时任务快照落盘失败: {e}");
                }
            }
            log::info!("BlitzDL 退出");
        }
    });
    Ok(())
}
