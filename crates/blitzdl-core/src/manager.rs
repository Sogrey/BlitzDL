//! Multi-task download manager with a broadcast event bus.
//!
//! [`DownloadManager`] wraps the engine for UI-style consumers (desktop app,
//! batch CLI): add / pause / resume / retry / remove tasks, receive
//! [`ManagerEvent::TaskUpdated`] snapshots for cheap rendering. It also owns
//! a shared global [`Throttle`] so "no per-task limit" tasks all obey one
//! runtime-adjustable budget.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::engine::{run_task, CancelToken, DownloadOptions, EngineEvent, Outcome, UNKNOWN_SIZE};
use crate::error::Error;
use crate::meta::TaskMeta;
use crate::throttle::Throttle;
use crate::Result;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Task states exposed to UIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Queued,
    Resolving,
    Downloading,
    Paused,
    Verifying,
    Completed,
    Failed,
}

impl TaskStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "排队中",
            Self::Resolving => "解析中",
            Self::Downloading => "下载中",
            Self::Paused => "已暂停",
            Self::Verifying => "校验中",
            Self::Completed => "已完成",
            Self::Failed => "失败",
        }
    }

    /// Terminal states no longer have a running engine pump.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Paused | Self::Completed | Self::Failed
        )
    }
}

/// Per-segment progress, mirroring `blitzdl_core::engine::ChunkProgress`.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkProgress {
    pub index: u32,
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
}

/// A serializable snapshot of one managed task.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub id: u64,
    pub url: String,
    pub filename: String,
    pub output: String,
    pub status: TaskStatus,
    pub downloaded: u64,
    /// `0` means unknown yet (resolving); `u64::MAX` means streamed without
    /// a known length.
    pub total: u64,
    pub speed_bps: u64,
    pub threads: u32,
    pub supports_range: bool,
    pub resumed: bool,
    pub speed_limit_bps: Option<u64>,
    pub checksum_algo: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
    /// Live per-segment view (BitComet style); empty when unavailable.
    #[serde(default)]
    pub chunks: Vec<ChunkProgress>,
    /// True when `chunks` are HLS *segments* (one unit each) instead of byte
    /// ranges. Sticky once set: the byte total gets backfilled on completion,
    /// but the strip must keep rendering the segment view.
    #[serde(default)]
    pub segment_mode: bool,
    /// Transient chunk/segment failures retried so far (current run).
    /// Explains "why is it slow / why did it fail" in the UI.
    #[serde(default)]
    pub retries: u32,
    /// Rescue windows published (slow-chunk re-splits offered to workers).
    #[serde(default)]
    pub rescue_published: u32,
    /// Rescue windows a worker claimed and streamed to completion.
    #[serde(default)]
    pub rescue_hits: u32,
    /// Gain verification failed — auto-rescue disabled for the rest of the
    /// task (extra connections did not pay for themselves).
    #[serde(default)]
    pub accel_disabled: bool,
}

/// Events broadcast to subscribers (CLI renderer, desktop forwarder).
#[derive(Debug, Clone)]
pub enum ManagerEvent {
    /// Any field of a task changed; carry the full snapshot for simple UIs.
    TaskUpdated(TaskInfo),
    /// A task left the manager (removed by user).
    TaskRemoved { id: u64, deleted_files: bool },
}

struct RemoveRequest {
    delete_files: bool,
}

struct TaskSlot {
    info: TaskInfo,
    opts: DownloadOptions,
    cancel: CancelToken,
    handle: JoinHandle<()>,
    remove_requested: Option<RemoveRequest>,
}

struct ManagerInner {
    tasks: Mutex<HashMap<u64, TaskSlot>>,
    events: broadcast::Sender<ManagerEvent>,
    next_id: AtomicU64,
    global: Throttle,
    default_throttle: Mutex<Option<Throttle>>,
    /// Global default for "preserve the server's Last-Modified as the local
    /// file mtime". A per-task explicit choice wins; `None` in a task's
    /// options resolves to this at add/resume time.
    default_preserve_mtime: AtomicBool,
}

/// Clonable manager handle.
#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<ManagerInner>,
}

impl Default for DownloadManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DownloadManager {
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(ManagerInner {
                tasks: Mutex::new(HashMap::new()),
                events,
                next_id: AtomicU64::new(1),
                global: Throttle::unlimited(),
                default_throttle: Mutex::new(None),
                default_preserve_mtime: AtomicBool::new(false),
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ManagerEvent> {
        self.inner.events.subscribe()
    }

    /// Global budget applied to tasks without their own limit. Hot-updates
    /// every affected running task (they share the bucket).
    pub fn set_global_speed_limit(&self, bytes_per_sec: Option<u64>) {
        self.inner.global.set_rate(bytes_per_sec.unwrap_or(0));
    }

    /// Global default for the per-task "preserve server mtime" option. A
    /// per-task explicit choice (UI checkbox / CLI flag) always wins.
    pub fn set_default_preserve_mtime(&self, on: bool) {
        self.inner
            .default_preserve_mtime
            .store(on, Ordering::SeqCst);
    }

    pub fn default_preserve_mtime(&self) -> bool {
        self.inner.default_preserve_mtime.load(Ordering::SeqCst)
    }

    /// Resolve a task's tri-state mtime choice against the global default.
    fn resolve_preserve_mtime(opts: &mut DownloadOptions, global: bool) {
        if opts.preserve_mtime.is_none() {
            opts.preserve_mtime = Some(global);
        }
    }

    pub fn global_speed_limit(&self) -> u64 {
        self.inner.global.rate_bps()
    }

    /// Per-task default bucket (e.g. "new tasks default to 2 MiB/s").
    pub fn set_default_task_limit(&self, bytes_per_sec: Option<u64>) {
        let mut guard = self.inner.default_throttle.lock().unwrap();
        *guard = match bytes_per_sec {
            None | Some(0) => None,
            Some(bps) => Some(Throttle::with_rate(bps)),
        };
    }

    pub fn default_task_limit(&self) -> Option<u64> {
        self.inner
            .default_throttle
            .lock()
            .unwrap()
            .as_ref()
            .map(Throttle::rate_bps)
    }

    /// Register a new task and start downloading immediately. Returns task id.
    ///
    /// Throttle routing is fully manager-owned here: an explicit per-task
    /// `speed_limit_bps` wins (private bucket), otherwise the task shares
    /// the manager-global bucket — which means a later
    /// `set_global_speed_limit` takes effect on running tasks instantly.
    pub fn add_task(&self, opts: DownloadOptions) -> u64 {
        let mut opts = opts;
        // Ignore any caller-provided shared throttle: the manager owns routing.
        opts.shared_throttle = None;
        Self::resolve_preserve_mtime(&mut opts, self.default_preserve_mtime());
        if opts.speed_limit_bps.is_none() {
            if let Some(def) = self.inner.default_throttle.lock().unwrap().clone() {
                opts.shared_throttle = Some(def);
            } else {
                // ride the global bucket (manager adjusts it live)
                opts.shared_throttle = Some(self.inner.global.clone());
            }
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let cancel = CancelToken::new();
        let guessed_name = PathBuf::from(&opts.output)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let info = TaskInfo {
            id,
            url: opts.url.clone(),
            filename: guessed_name,
            output: opts.output.display().to_string(),
            status: TaskStatus::Queued,
            downloaded: 0,
            total: 0,
            speed_bps: 0,
            threads: opts.threads.max(1),
            supports_range: false,
            resumed: false,
            speed_limit_bps: opts.speed_limit_bps.filter(|b| *b > 0),
            checksum_algo: opts.checksum.as_ref().map(|c| c.algorithm_name().to_string()),
            error: None,
            created_at: now_ms(),
            updated_at: now_ms(),
            finished_at: None,
            chunks: Vec::new(),
            segment_mode: false,
            retries: 0,
            rescue_published: 0,
            rescue_hits: 0,
            accel_disabled: false,
        };

        let handle = spawn_pump(Arc::clone(&self.inner), id, opts.clone(), cancel.clone());
        self.inner.tasks.lock().unwrap().insert(
            id,
            TaskSlot {
                info,
                opts,
                cancel,
                handle,
                remove_requested: None,
            },
        );
        self.emit_updated(id);
        id
    }

    /// Import a task from a saved `.blitzdl.json` sidecar and resume it.
    /// This is the cross-session resume path for the desktop UI.
    pub fn add_task_from_meta(&self, meta_path: &std::path::Path) -> Result<u64, String> {
        self.add_task_from_meta_with(meta_path, |_| {})
    }

    /// Like [`Self::add_task_from_meta`], but lets the caller tweak the
    /// options built from the sidecar (the CLI's relink path uses this to
    /// set `allow_validator_change`).
    pub fn add_task_from_meta_with(
        &self,
        meta_path: &std::path::Path,
        tweak: impl FnOnce(&mut DownloadOptions),
    ) -> Result<u64, String> {
        let raw = std::fs::read_to_string(meta_path)
            .map_err(|e| format!("cannot read meta: {e}"))?;
        let meta = TaskMeta::parse_and_validate(&raw).map_err(|e| e.to_string())?;
        let output = PathBuf::from(&meta.output);
        let mut opts = DownloadOptions::new(meta.url.clone(), output)
            .map_err(|e| e.to_string())?;
        opts.try_resume = true;
        tweak(&mut opts);
        Ok(self.add_task(opts))
    }

    /// Re-insert a task persisted by a previous session.
    ///
    /// The slot is inert: its pump handle is already finished, so the UI shows
    /// it as paused (or completed) and [`Self::resume_task`] restarts it from
    /// the `.blitzdl.json` sidecar on demand. Live segment data is dropped
    /// because it described a transfer that no longer exists; the byte
    /// counters are kept so the task card still shows where it stopped.
    ///
    /// Call from a Tokio context: the placeholder handle is spawned there.
    pub fn restore_task(&self, mut info: TaskInfo, opts: DownloadOptions) {
        if !matches!(info.status, TaskStatus::Completed) {
            // From the user's point of view every other state means
            // "interrupted by a restart".
            info.status = TaskStatus::Paused;
        }
        info.speed_bps = 0;
        info.chunks.clear();
        info.updated_at = now_ms();

        // Guarantee new ids never collide with restored ones.
        self.inner
            .next_id
            .fetch_max(info.id.saturating_add(1), Ordering::SeqCst);

        let handle = tokio::spawn(async {});
        let cancel = CancelToken::new();
        self.inner.tasks.lock().unwrap().insert(
            info.id,
            TaskSlot {
                info,
                opts,
                cancel,
                handle,
                remove_requested: None,
            },
        );
    }

    /// A copy of the options behind a managed task, so callers can persist
    /// the resumable parameters (headers, proxy, checksum…) across sessions.
    pub fn task_opts(&self, id: u64) -> Option<DownloadOptions> {
        self.inner
            .tasks
            .lock()
            .unwrap()
            .get(&id)
            .map(|s| s.opts.clone())
    }

    pub fn list_tasks(&self) -> Vec<TaskInfo> {
        let tasks = self.inner.tasks.lock().unwrap();
        let mut infos: Vec<TaskInfo> = tasks.values().map(|s| s.info.clone()).collect();
        infos.sort_by_key(|i| i.id);
        infos
    }

    pub fn task_info(&self, id: u64) -> Option<TaskInfo> {
        self.inner.tasks.lock().unwrap().get(&id).map(|s| s.info.clone())
    }

    /// Whether the output file of a task still exists on disk. `None` for
    /// unknown tasks; only meaningful for completed ones.
    pub fn task_file_exists(&self, id: u64) -> Option<bool> {
        let tasks = self.inner.tasks.lock().unwrap();
        let slot = tasks.get(&id)?;
        Some(Path::new(&slot.info.output).is_file())
    }

    /// Move a completed task's output file into `dest_dir` ("save as").
    ///
    /// The file is **moved**, not copied: a same-volume rename first, with a
    /// copy+delete fallback when the rename crosses volumes. Overwriting an
    /// existing file is refused. Both the in-memory `info.output` and the
    /// task's [`DownloadOptions`] are rewritten so every later "open" /
    /// "show in folder" / persistence snapshot points at the new location —
    /// otherwise the card would keep pointing at a path that no longer
    /// exists.
    pub fn move_completed_file(&self, id: u64, dest_dir: &Path) -> Result<TaskInfo> {
        let mut tasks = self.inner.tasks.lock().unwrap();
        let Some(slot) = tasks.get_mut(&id) else {
            return Err(Error::Other(anyhow::anyhow!("任务不存在")));
        };
        if slot.info.status != TaskStatus::Completed {
            return Err(Error::Other(anyhow::anyhow!(
                "仅已完成任务支持另存为"
            )));
        }
        let src = PathBuf::from(&slot.info.output);
        if !src.is_file() {
            return Err(Error::Other(anyhow::anyhow!(
                "文件不存在或已被移动：{}",
                src.display()
            )));
        }
        let dest = relocate_file(&src, dest_dir)?;
        slot.opts.output = dest.clone();
        slot.info.output = dest.display().to_string();
        slot.info.updated_at = now_ms();
        let info = slot.info.clone();
        drop(tasks);
        // Let the UI (and the persistence forwarder) pick up the new path.
        let _ = self
            .inner
            .events
            .send(ManagerEvent::TaskUpdated(info.clone()));
        Ok(info)
    }

    /// Stop a running task; progress is persisted and it can be resumed.
    pub fn pause_task(&self, id: u64) -> bool {
        let mut tasks = self.inner.tasks.lock().unwrap();
        let Some(slot) = tasks.get_mut(&id) else {
            return false;
        };
        if slot.info.status.is_terminal() {
            return false;
        }
        slot.cancel.cancel();
        true
    }

    /// Continue a paused or failed task (resumes from the sidecar).
    pub fn resume_task(&self, id: u64) -> bool {
        let mut tasks = self.inner.tasks.lock().unwrap();
        let Some(slot) = tasks.get_mut(&id) else {
            return false;
        };
        if slot.handle.is_finished() {
            // Terminal (paused/failed): relaunch with the same options.
            let mut opts = slot.opts.clone();
            opts.try_resume = true;
            Self::resolve_preserve_mtime(&mut opts, self.default_preserve_mtime());
            // Re-route the throttle: the user may have changed the global
            // limit while this task was paused; a stale bucket would keep
            // the old (possibly unlimited / wrong) rate forever.
            opts.shared_throttle = None;
            if opts.speed_limit_bps.is_none() {
                opts.shared_throttle = Some(self.inner.global.clone());
            }
            let cancel = CancelToken::new();
            let handle =
                spawn_pump(Arc::clone(&self.inner), id, opts.clone(), cancel.clone());
            slot.opts = opts;
            slot.handle = handle;
            slot.cancel = cancel;
            slot.info.status = TaskStatus::Resolving;
            slot.info.error = None;
            slot.info.updated_at = now_ms();
            let info = slot.info.clone();
            drop(tasks);
            let _ = self.inner.events.send(ManagerEvent::TaskUpdated(info));
            true
        } else {
            false
        }
    }

    /// Switch a paused/failed task to a NEW URL serving the same file
    /// ("换源续传"). The caller must have probed the new URL first: adoption
    /// of saved progress requires the SAME total size and Range support on
    /// the new source — anything else is rejected here so existing progress
    /// is never silently discarded or mixed with different content.
    ///
    /// Semantics: saved bytes are reused as-is (mirror-of-same-file
    /// assumption). Pair the task with a checksum when possible; the engine
    /// waives the `If-Range` validator equality only for this explicit
    /// switch (`allow_validator_change`), and the next sidecar save records
    /// the new URL + validator.
    pub fn relink_task(
        &self,
        id: u64,
        new_url: impl Into<String>,
        probe: crate::engine::UrlProbe,
    ) -> std::result::Result<(), String> {
        let new_url = new_url.into();
        {
            let mut tasks = self.inner.tasks.lock().unwrap();
            let Some(slot) = tasks.get_mut(&id) else {
                return Err("任务不存在".into());
            };
            if !slot.handle.is_finished() {
                return Err("任务仍在进行中，请先暂停再换源".into());
            }
            if !matches!(slot.info.status, TaskStatus::Paused | TaskStatus::Failed) {
                return Err("仅暂停或失败的任务支持换源续传".into());
            }
            let Some(total) = probe.total else {
                return Err("新源未报告文件大小（流式响应），无法换源".into());
            };
            if slot.info.total == 0 || slot.info.total == UNKNOWN_SIZE {
                return Err("原任务大小未知，无法比对，拒绝换源".into());
            }
            if total != slot.info.total {
                return Err(format!(
                    "新源大小与原任务不一致（新 {total} / 原 {}），已拒绝以保护现有进度",
                    slot.info.total
                ));
            }
            if !probe.supports_range {
                return Err("新源不支持断点续传（Range），已拒绝；换源将丢弃现有进度".into());
            }
            slot.opts.url = new_url;
            slot.opts.allow_validator_change = true;
            // The card must show the new source immediately, not only after
            // the engine's next Resolved event lands.
            slot.info.url = slot.opts.url.clone();
            slot.info.updated_at = now_ms();
        }
        if !self.resume_task(id) {
            return Err("换源后重启任务失败".into());
        }
        Ok(())
    }

    /// Re-download a completed task from scratch ("重新下载"). Unlike
    /// [`Self::resume_task`] the engine runs with `try_resume = false`, so
    /// any stale `.blitzdl.json` sidecar or half-present file is ignored
    /// and the output is rebuilt from zero. The point: a user whose file
    /// was deleted/moved externally (or who wants the newest upstream
    /// content) can restart without removing the task first.
    pub fn redownload_task(&self, id: u64) -> bool {
        let mut tasks = self.inner.tasks.lock().unwrap();
        let Some(slot) = tasks.get_mut(&id) else {
            return false;
        };
        // Only a finished-and-completed task can be restarted this way.
        if slot.handle.is_finished() && slot.info.status == TaskStatus::Completed {
            let mut opts = slot.opts.clone();
            opts.try_resume = false;
            // Same throttle re-routing rationale as resume_task.
            opts.shared_throttle = None;
            if opts.speed_limit_bps.is_none() {
                opts.shared_throttle = Some(self.inner.global.clone());
            }
            let cancel = CancelToken::new();
            let handle =
                spawn_pump(Arc::clone(&self.inner), id, opts.clone(), cancel.clone());
            slot.opts = opts;
            slot.handle = handle;
            slot.cancel = cancel;
            slot.info.status = TaskStatus::Resolving;
            slot.info.error = None;
            slot.info.finished_at = None;
            slot.info.updated_at = now_ms();
            let info = slot.info.clone();
            drop(tasks);
            let _ = self.inner.events.send(ManagerEvent::TaskUpdated(info));
            true
        } else {
            false
        }
    }

    /// Remove a task. Running ones are cancelled first; `delete_files` also
    /// discards the partial output and its sidecar.
    pub fn remove_task(&self, id: u64, delete_files: bool) -> bool {
        let output = {
            let mut tasks = self.inner.tasks.lock().unwrap();
            let Some(slot) = tasks.get_mut(&id) else {
                return false;
            };
            if !slot.handle.is_finished() {
                // Hand the cleanup to the pump when it lands.
                slot.remove_requested = Some(RemoveRequest { delete_files });
                slot.cancel.cancel();
                return true;
            }
            // Already terminal: clean up here.
            let output = PathBuf::from(&slot.info.output);
            tasks.remove(&id);
            output
        };
        if delete_files {
            tokio::spawn(async move {
                let meta_side = TaskMeta::sidecar_for(&output);
                let _ = tokio::fs::remove_file(&meta_side).await;
                let _ = tokio::fs::remove_file(&output).await;
            });
        }
        let _ = self.inner.events.send(ManagerEvent::TaskRemoved { id, deleted_files: delete_files });
        true
    }

    /// Number of tasks with a live engine pump.
    pub fn active_count(&self) -> usize {
        let tasks = self.inner.tasks.lock().unwrap();
        tasks.values().filter(|s| !s.handle.is_finished()).count()
    }

    /// Wait until every task reached a terminal state (CLI batch helper).
    pub async fn wait_all(&self) {
        loop {
            if self.active_count() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn emit_updated(&self, id: u64) {
        let info = self.inner.tasks.lock().unwrap().get(&id).map(|s| s.info.clone());
        if let Some(info) = info {
            let _ = self.inner.events.send(ManagerEvent::TaskUpdated(info));
        }
    }
}

/// The engine pump: forwards engine events into the task table and the
/// broadcast bus, then performs terminal cleanup (remove requests, final
/// status patches).
fn spawn_pump(
    inner: Arc<ManagerInner>,
    id: u64,
    opts: DownloadOptions,
    cancel: CancelToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::unbounded_channel::<EngineEvent>();
        let engine =
            tokio::spawn(async move { run_task(&opts, tx, cancel).await });

        loop {
            let Some(ev) = rx.recv().await else { break };
            let info = {
                let mut tasks = inner.tasks.lock().unwrap();
                match tasks.get_mut(&id) {
                    Some(slot) => {
                        patch_info(slot, &ev);
                        slot.info.updated_at = now_ms();
                        Some(slot.info.clone())
                    }
                    None => None,
                }
            };
            if let Some(info) = info {
                let _ = inner.events.send(ManagerEvent::TaskUpdated(info));
            }
        }

        // Flatten the join result: JoinError -> Error::Other, engine Result stays.
        let outcome: crate::Result<Outcome> = match engine.await {
            Ok(res) => res,
            Err(join) => Err(crate::Error::Other(anyhow::anyhow!(
                "engine task panicked: {join}"
            ))),
        };
        // Terminal state patch + optional removal.
        enum Action {
            Emit(TaskInfo),
            EmitAndRemove(TaskInfo, bool, PathBuf),
        }
        let action = {
            let mut tasks = inner.tasks.lock().unwrap();
            let Some(slot) = tasks.get_mut(&id) else {
                return;
            };
            match outcome {
                Ok(Outcome::Completed { bytes, .. }) => {
                    if slot.info.status != TaskStatus::Completed {
                        slot.info.status = TaskStatus::Completed;
                        slot.info.error = None;
                        slot.info.speed_bps = 0;
                        slot.info.downloaded = bytes;
                        if slot.info.total == 0 {
                            slot.info.total = bytes;
                        }
                        slot.info.finished_at = Some(now_ms());
                    }
                }
                Ok(Outcome::Stopped { .. }) => {
                    slot.info.status = TaskStatus::Paused;
                    slot.info.speed_bps = 0;
                    slot.info.finished_at = Some(now_ms());
                }
                Err(e) if e.is_intentional_stop() => {
                    // Engine stopped without emitting; normalize to paused.
                    slot.info.status = TaskStatus::Paused;
                    slot.info.speed_bps = 0;
                    slot.info.finished_at = Some(now_ms());
                }
                Err(e) => {
                    slot.info.status = TaskStatus::Failed;
                    slot.info.error = Some(e.to_string());
                    slot.info.speed_bps = 0;
                    slot.info.finished_at = Some(now_ms());
                }
            }
            slot.info.updated_at = now_ms();
            let info = slot.info.clone();
            match slot.remove_requested.take() {
                Some(req) => {
                    let output = PathBuf::from(&slot.info.output);
                    tasks.remove(&id);
                    Action::EmitAndRemove(info, req.delete_files, output)
                }
                None => Action::Emit(info),
            }
        };
        match action {
            Action::Emit(info) => {
                let _ = inner.events.send(ManagerEvent::TaskUpdated(info));
            }
            Action::EmitAndRemove(info, delete_files, output) => {
                let _ = inner.events.send(ManagerEvent::TaskUpdated(info));
                if delete_files {
                    let meta_side = TaskMeta::sidecar_for(&output);
                    let _ = tokio::fs::remove_file(&meta_side).await;
                    let _ = tokio::fs::remove_file(&output).await;
                }
                let _ = inner.events.send(ManagerEvent::TaskRemoved { id, deleted_files: delete_files });
            }
        }
    })
}

fn patch_info(slot: &mut TaskSlot, ev: &EngineEvent) {
    match ev {
        EngineEvent::Resolving => {
            slot.info.status = TaskStatus::Resolving;
        }
        EngineEvent::Resolved {
            filename,
            output,
            total,
            supports_range,
            resumed,
            threads,
            limit_bps,
        } => {
            slot.info.filename = filename.clone();
            slot.info.output = output.clone();
            slot.info.total = *total;
            slot.info.supports_range = *supports_range;
            slot.info.resumed = *resumed;
            slot.info.threads = *threads;
            slot.info.segment_mode = false; // fresh run
            // Keep a user-visible per-task limit only if it was their own.
            if slot.info.speed_limit_bps.is_none() {
                slot.info.speed_limit_bps = *limit_bps;
            }
            slot.info.status = TaskStatus::Downloading;
        }
        EngineEvent::Progress {
            downloaded,
            total,
            speed_bps,
            chunks,
            stats,
            ..
        } => {
            slot.info.downloaded = *downloaded;
            if *total != 0 {
                slot.info.total = *total;
            }
            slot.info.speed_bps = *speed_bps;
            slot.info.retries = stats.retries;
            slot.info.rescue_published = stats.rescue_published;
            slot.info.rescue_hits = stats.rescue_hits;
            slot.info.accel_disabled = stats.accel_disabled;
            slot.info.chunks = chunks
                .iter()
                .map(|c| ChunkProgress {
                    index: c.index,
                    start: c.start,
                    end: c.end,
                    downloaded: c.downloaded,
                })
                .collect();
            // Sticky: an HLS task keeps the segment view even after the
            // real byte total is backfilled on completion.
            if *total == UNKNOWN_SIZE && !chunks.is_empty() {
                slot.info.segment_mode = true;
            }
        }
        EngineEvent::Verifying { algorithm } => {
            slot.info.status = TaskStatus::Verifying;
            slot.info.checksum_algo = Some(algorithm.to_string());
        }
        EngineEvent::Completed { bytes, output, .. } => {
            slot.info.status = TaskStatus::Completed;
            slot.info.downloaded = *bytes;
            // Trust the engine's final path (e.g. the HLS no-ffmpeg fallback
            // renames `x.mp4` → `x.ts`); otherwise the UI would point at a
            // file that does not exist.
            slot.info.output = output.clone();
            if let Some(name) = Path::new(output).file_name() {
                slot.info.filename = name.to_string_lossy().into_owned();
            }
            if slot.info.total == 0 || slot.info.total == UNKNOWN_SIZE {
                slot.info.total = *bytes;
            }
            // Final flush: the last progress sample may predate the last
            // finished segment — mark the whole segment view done.
            if slot.info.segment_mode {
                for c in &mut slot.info.chunks {
                    c.downloaded = 2;
                }
            }
            slot.info.speed_bps = 0;
            slot.info.error = None;
            slot.info.finished_at = Some(now_ms());
        }
        EngineEvent::Stopped { downloaded, total } => {
            slot.info.status = TaskStatus::Paused;
            slot.info.downloaded = *downloaded;
            if *total != 0 {
                slot.info.total = *total;
            }
            slot.info.speed_bps = 0;
            slot.info.finished_at = Some(now_ms());
        }
        EngineEvent::Failed { error } => {
            slot.info.status = TaskStatus::Failed;
            slot.info.error = Some(error.clone());
            slot.info.speed_bps = 0;
            slot.info.finished_at = Some(now_ms());
        }
    }
}

/// Move `src` into `dest_dir`, keeping its file name. Refuses to overwrite
/// an existing file. A same-volume move is a rename; when that fails (e.g.
/// across volumes) it degrades to copy + delete so the semantics stay
/// "move, not copy" everywhere.
fn relocate_file(src: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let name = src
        .file_name()
        .ok_or_else(|| Error::Other(anyhow::anyhow!("无法确定文件名：{}", src.display())))?
        .to_owned();
    let dest = dest_dir.join(name);
    if dest.exists() {
        return Err(Error::Other(anyhow::anyhow!(
            "目标目录已存在同名文件：{}",
            dest.display()
        )));
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| {
        Error::Other(anyhow::anyhow!("无法创建目录 {}：{e}", dest_dir.display()))
    })?;
    match std::fs::rename(src, &dest) {
        Ok(()) => Ok(dest),
        Err(_) => {
            // Cross-volume (or locked source): copy, then delete the source.
            // If only the delete fails we still report the copy so the user
            // can clean up manually instead of silently ending up with two
            // files and no error.
            std::fs::copy(src, &dest).map_err(|e| {
                Error::Other(anyhow::anyhow!("复制到 {} 失败：{e}", dest.display()))
            })?;
            std::fs::remove_file(src).map_err(|e| {
                Error::Other(anyhow::anyhow!(
                    "已复制到 {}，但删除原文件失败：{e}（请手动清理）",
                    dest.display()
                ))
            })?;
            Ok(dest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info(id: u64) -> TaskInfo {
        TaskInfo {
            id,
            url: format!("https://example.com/{id}.zip"),
            filename: format!("{id}.zip"),
            output: format!("C:\\tmp\\{id}.zip"),
            status: TaskStatus::Downloading,
            downloaded: 512,
            total: 1024,
            speed_bps: 4096,
            threads: 8,
            supports_range: true,
            resumed: false,
            speed_limit_bps: None,
            checksum_algo: None,
            error: None,
            created_at: 1,
            updated_at: 1,
            finished_at: None,
            chunks: vec![ChunkProgress {
                index: 0,
                start: 0,
                end: 1024,
                downloaded: 512,
            }],
            segment_mode: false,
            retries: 0,
            rescue_published: 0,
            rescue_hits: 0,
            accel_disabled: false,
        }
    }

    #[tokio::test]
    async fn restore_task_pauses_and_drops_live_segments() {
        let m = DownloadManager::new();
        let mut opts = DownloadOptions::default();
        opts.url = "https://example.com/42.zip".into();
        opts.output = "C:\\tmp\\42.zip".into();
        opts.threads = 16;
        m.restore_task(sample_info(42), opts);

        let list = m.list_tasks();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, 42);
        assert_eq!(list[0].status, TaskStatus::Paused);
        assert!(list[0].chunks.is_empty(), "segment view must not survive a restart");
        assert_eq!(list[0].downloaded, 512, "byte counters are kept");
        assert_eq!(list[0].speed_bps, 0);
        assert_eq!(m.task_opts(42).unwrap().threads, 16);

        // A restored task is inert: pausing a terminal task is a no-op.
        assert!(!m.pause_task(42));
    }

    #[tokio::test]
    async fn restore_task_keeps_next_id_ahead() {
        let m = DownloadManager::new();
        m.restore_task(sample_info(7), DownloadOptions::default());
        let next = m.inner.next_id.load(Ordering::SeqCst);
        assert!(next > 7, "restored ids must never be handed out again");
    }

    #[tokio::test]
    async fn restore_task_keeps_completed_status() {
        let m = DownloadManager::new();
        let mut info = sample_info(9);
        info.status = TaskStatus::Completed;
        info.finished_at = Some(2);
        m.restore_task(info, DownloadOptions::default());
        assert_eq!(m.list_tasks()[0].status, TaskStatus::Completed);
    }

    #[test]
    fn relocate_moves_file_and_refuses_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.txt");
        std::fs::write(&src, "data").unwrap();
        let dest_dir = dir.path().join("sub");

        let dest = relocate_file(&src, &dest_dir).unwrap();
        assert!(dest.is_file(), "moved file exists at the destination");
        assert!(!src.exists(), "source must be gone — this is a move");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "data");

        // A second file with the same name is refused; nothing is touched.
        let src2 = dir.path().join("a.txt"); // recreate under the source name
        std::fs::write(&src2, "other").unwrap();
        assert!(relocate_file(&src2, &dest_dir).is_err());
        assert!(src2.exists(), "refused move leaves the source untouched");
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "data",
            "existing target is not overwritten"
        );
    }

    #[test]
    fn relocate_missing_source_fails() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("nope.txt");
        let out = dir.path().join("out");
        assert!(relocate_file(&src, &out).is_err());
    }

    #[tokio::test]
    async fn move_completed_file_rewrites_info_and_opts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("7.zip");
        std::fs::write(&file, "payload").unwrap();

        let m = DownloadManager::new();
        let mut info = sample_info(7);
        info.status = TaskStatus::Completed;
        info.output = file.display().to_string();
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = file.clone();
        m.restore_task(info, opts);

        let dest_dir = tempfile::tempdir().unwrap();
        let moved = m.move_completed_file(7, dest_dir.path()).unwrap();
        let expected = dest_dir.path().join("7.zip");
        assert_eq!(PathBuf::from(&moved.output), expected);
        assert!(expected.is_file());
        assert!(!file.exists());
        // Both the persisted-options path and the info path must point at
        // the new location — otherwise "open" after a restart breaks.
        assert_eq!(m.task_opts(7).unwrap().output, expected);
        assert_eq!(m.task_info(7).unwrap().output, moved.output);
        assert_eq!(
            std::fs::read_to_string(&expected).unwrap(),
            "payload",
            "content survives the move"
        );
    }

    #[tokio::test]
    async fn move_refuses_non_completed_task() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("5.zip");
        std::fs::write(&file, "x").unwrap();

        let m = DownloadManager::new();
        let mut info = sample_info(5); // Downloading → restore_task pauses it
        info.output = file.display().to_string();
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = file.clone();
        m.restore_task(info, opts);

        let dest_dir = tempfile::tempdir().unwrap();
        assert!(m.move_completed_file(5, dest_dir.path()).is_err());
        assert!(file.exists(), "file must stay in place on refusal");
    }

    #[tokio::test]
    async fn move_reports_missing_file() {
        let m = DownloadManager::new();
        let mut info = sample_info(3);
        info.status = TaskStatus::Completed;
        info.output = "C:\\definitely\\not\\here.zip".into();
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\definitely\\not\\here.zip".into();
        m.restore_task(info, opts);
        let dest_dir = tempfile::tempdir().unwrap();
        assert!(m.move_completed_file(3, dest_dir.path()).is_err());
    }

    #[tokio::test]
    async fn redownload_restarts_completed_task_fresh() {
        let m = DownloadManager::new();
        let mut info = sample_info(11);
        info.status = TaskStatus::Completed;
        info.finished_at = Some(5);
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\11.zip".into();
        opts.try_resume = true; // even if a stale sidecar flag survived
        m.restore_task(info, opts);
        // restore_task's placeholder handle needs one runtime poll to read
        // as "finished" — in the desktop app commands arrive much later.
        tokio::task::yield_now().await;

        assert!(m.redownload_task(11));
        let after = m.task_info(11).unwrap();
        assert_eq!(after.status, TaskStatus::Resolving, "task is running again");
        assert_eq!(after.error, None);
        assert_eq!(after.finished_at, None);
        // The relaunch must be a FRESH download: no sidecar resume.
        assert!(!m.task_opts(11).unwrap().try_resume);
        // Headers/proxy etc. survive — only the resume flag changes.
        assert_eq!(m.task_opts(11).unwrap().url, "https://example.com/11.zip");
    }

    #[tokio::test]
    async fn redownload_refuses_non_completed_tasks() {
        let m = DownloadManager::new();
        let mut info = sample_info(12);
        info.status = TaskStatus::Paused; // stays paused after restore
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\12.zip".into();
        m.restore_task(info, opts);

        assert!(!m.redownload_task(12), "paused tasks use resume, not redownload");
        assert_eq!(m.task_info(12).unwrap().status, TaskStatus::Paused);
    }

    /// 换源续传: the manager refuses a size mismatch / Range-less source and
    /// re-points the stored options at the new URL on success.
    #[tokio::test]
    async fn relink_task_validates_and_switches() {
        let m = DownloadManager::new();
        let info = sample_info(21); // Downloading → restore_task pauses it
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\21.zip".into();
        m.restore_task(info, opts);
        // restore_task's placeholder handle needs one runtime poll to read
        // as "finished" — in the desktop app commands arrive much later.
        tokio::task::yield_now().await;

        let probe = |total, range| crate::engine::UrlProbe {
            total,
            supports_range: range,
            validator: None,
        };

        let err = m
            .relink_task(21, "https://mirror.example/21.zip", probe(Some(2048), true))
            .unwrap_err();
        assert!(err.contains("不一致"), "{err}");

        let err = m
            .relink_task(21, "https://mirror.example/21.zip", probe(Some(1024), false))
            .unwrap_err();
        assert!(err.contains("Range"), "{err}");

        m.relink_task(21, "https://mirror.example/21.zip", probe(Some(1024), true))
            .unwrap();
        let after = m.task_info(21).unwrap();
        assert_eq!(after.status, TaskStatus::Resolving, "task restarted");
        assert_eq!(after.url, "https://mirror.example/21.zip");
        let opts = m.task_opts(21).unwrap();
        assert_eq!(opts.url, "https://mirror.example/21.zip");
        assert!(opts.allow_validator_change, "relink must waive If-Range");
    }

    #[tokio::test]
    async fn relink_refuses_completed_tasks() {
        let m = DownloadManager::new();
        let mut info = sample_info(22);
        info.status = TaskStatus::Completed;
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\22.zip".into();
        m.restore_task(info, opts);
        tokio::task::yield_now().await;

        let probe = crate::engine::UrlProbe { total: Some(1024), supports_range: true, validator: None };
        let err = m
            .relink_task(22, "https://mirror.example/22.zip", probe)
            .unwrap_err();
        assert!(err.contains("仅暂停或失败"), "{err}");
    }

    /// `preserve_mtime: None` resolves to the manager's global default at
    /// relaunch; an explicit per-task choice is never overridden.
    #[tokio::test]
    async fn default_preserve_mtime_resolves_unset_tasks() {
        let m = DownloadManager::new();
        assert!(!m.default_preserve_mtime());
        m.set_default_preserve_mtime(true);

        let info = sample_info(23);
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\23.zip".into();
        opts.preserve_mtime = Some(false); // explicit per-task choice wins
        m.restore_task(info, opts);
        tokio::task::yield_now().await;
        m.resume_task(23);
        assert_eq!(
            m.task_opts(23).unwrap().preserve_mtime,
            Some(false),
            "explicit choice must win over the global default"
        );

        let info = sample_info(24);
        let mut opts = DownloadOptions::default();
        opts.url = info.url.clone();
        opts.output = "C:\\tmp\\24.zip".into();
        opts.preserve_mtime = None;
        m.restore_task(info, opts);
        tokio::task::yield_now().await;
        m.resume_task(24);
        assert_eq!(
            m.task_opts(24).unwrap().preserve_mtime,
            Some(true),
            "None follows the global default"
        );
    }

    /// The diagnostics carried by `EngineEvent::Progress` must land in the
    /// `TaskInfo` snapshot — the task card renders them directly.
    #[tokio::test]
    async fn patch_info_maps_progress_stats() {
        let mut slot = TaskSlot {
            info: sample_info(9),
            opts: DownloadOptions::default(),
            cancel: CancelToken::new(),
            handle: tokio::spawn(async {}),
            remove_requested: None,
        };
        assert_eq!(slot.info.retries, 0, "fresh tasks start at zero");
        let ev = EngineEvent::Progress {
            downloaded: 600,
            total: 1024,
            speed_bps: 4096,
            active_workers: 3,
            chunks: vec![],
            stats: crate::engine::EngineStats {
                retries: 7,
                rescue_published: 3,
                rescue_hits: 2,
                accel_disabled: true,
            },
        };
        patch_info(&mut slot, &ev);
        assert_eq!(slot.info.downloaded, 600);
        assert_eq!(slot.info.retries, 7);
        assert_eq!(slot.info.rescue_published, 3);
        assert_eq!(slot.info.rescue_hits, 2);
        assert!(slot.info.accel_disabled);
    }
}
