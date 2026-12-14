//! Cross-session task list persistence.
//!
//! The [`DownloadManager`] keeps tasks in memory only, so closing the app used
//! to wipe the list. This store snapshots every task (plus the resumable
//! options behind it) into `app_data_dir/tasks.json` and restores it on start.
//!
//! Two details matter:
//!
//! * **Throttled writes** — progress events fire many times per second, so
//!   writes are coalesced behind a dirty flag and flushed on a short timer.
//! * **Atomic writes** — the file is written to `tasks.json.tmp` and renamed
//!   into place, so a crash mid-write never leaves truncated JSON behind.
//!
//! Restored tasks are always inert (see [`DownloadManager::restore_task`]);
//! nothing resumes downloading without the user pressing "continue".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blitzdl_core::checksum::ChecksumSpec;
use blitzdl_core::engine::{DownloadOptions, IpVersion};
use blitzdl_core::manager::{TaskInfo, TaskStatus};

/// How many finished/interrupted tasks are kept before the oldest are dropped.
const MAX_RECORDS: usize = 200;
/// On-disk schema version (bump if `PersistedOptions` changes shape).
const STORE_VERSION: u32 = 1;
/// Flush cadence while tasks are progressing.
const FLUSH_INTERVAL: Duration = Duration::from_millis(1500);

/// The subset of [`DownloadOptions`] that survives a restart.
///
/// `shared_throttle`, timeouts and other runtime-only knobs are intentionally
/// left out: they are re-derived when the user resumes the task.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedOptions {
    url: String,
    output: String,
    output_is_dir: bool,
    threads: u32,
    min_chunk_size: u64,
    speed_limit_bps: Option<u64>,
    #[serde(default)]
    headers: Vec<(String, String)>,
    user_agent: String,
    proxy: Option<String>,
    ip_version: IpVersion,
    checksum: Option<ChecksumSpec>,
    max_retries: u32,
    allow_ytdlp: bool,
    /// Per-task "preserve server mtime" choice. `None` follows the global
    /// default; the value is persisted so a restored task keeps it.
    #[serde(default)]
    preserve_mtime: Option<bool>,
}

impl PersistedOptions {
    fn from_opts(opts: &DownloadOptions) -> Self {
        Self {
            url: opts.url.clone(),
            output: opts.output.display().to_string(),
            output_is_dir: opts.output_is_dir,
            threads: opts.threads,
            min_chunk_size: opts.min_chunk_size,
            speed_limit_bps: opts.speed_limit_bps,
            headers: opts.headers.clone(),
            user_agent: opts.user_agent.clone(),
            proxy: opts.proxy.clone(),
            ip_version: opts.ip_version,
            checksum: opts.checksum.clone(),
            max_retries: opts.max_retries,
            allow_ytdlp: opts.allow_ytdlp,
            preserve_mtime: opts.preserve_mtime,
        }
    }

    /// Best effort when only a [`TaskInfo`] snapshot survived (e.g. the task
    /// was created through a path that did not hand us its options).
    fn placeholder(info: &TaskInfo) -> Self {
        let defaults = DownloadOptions::default();
        Self {
            url: info.url.clone(),
            output: info.output.clone(),
            output_is_dir: false,
            threads: info.threads.max(1),
            min_chunk_size: defaults.min_chunk_size,
            speed_limit_bps: info.speed_limit_bps,
            headers: Vec::new(),
            user_agent: defaults.user_agent,
            proxy: None,
            ip_version: IpVersion::V4Preferred,
            checksum: None,
            max_retries: defaults.max_retries,
            allow_ytdlp: defaults.allow_ytdlp,
            preserve_mtime: None,
        }
    }

    /// Rebuild runnable options. `try_resume` is on because a restored task is
    /// by definition a continuation candidate.
    pub fn to_opts(&self) -> DownloadOptions {
        let mut o = DownloadOptions::default();
        o.url = self.url.clone();
        o.output = PathBuf::from(&self.output);
        o.output_is_dir = self.output_is_dir;
        o.threads = self.threads.max(1);
        o.min_chunk_size = self.min_chunk_size.max(1);
        o.speed_limit_bps = self.speed_limit_bps.filter(|b| *b > 0);
        o.headers = self.headers.clone();
        if !self.user_agent.trim().is_empty() {
            o.user_agent = self.user_agent.clone();
        }
        o.proxy = self.proxy.clone();
        o.ip_version = self.ip_version;
        o.checksum = self.checksum.clone();
        o.max_retries = self.max_retries;
        o.allow_ytdlp = self.allow_ytdlp;
        o.preserve_mtime = self.preserve_mtime;
        o.try_resume = true;
        o
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRecord {
    info: TaskInfo,
    opts: PersistedOptions,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreFile {
    version: u32,
    tasks: Vec<TaskRecord>,
}

/// Snapshot store shared between the Tauri command handlers and the event
/// forwarder.
pub struct TaskStore {
    path: PathBuf,
    records: Mutex<Vec<TaskRecord>>,
    dirty: AtomicBool,
}

impl TaskStore {
    /// Load the store, tolerating a missing or corrupt file (a corrupt one is
    /// kept as `tasks.json.corrupt` for inspection instead of being silently
    /// overwritten).
    pub fn load(path: PathBuf) -> Self {
        let mut records = Vec::new();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<StoreFile>(&raw) {
                Ok(file) if file.version == STORE_VERSION => records = file.tasks,
                Ok(file) => {
                    eprintln!(
                        "[blitzdl] tasks.json version {} (expected {STORE_VERSION}); starting empty",
                        file.version
                    );
                }
                Err(e) => {
                    eprintln!("[blitzdl] tasks.json unreadable ({e}); keeping a .corrupt copy");
                    let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("[blitzdl] cannot read tasks.json: {e}"),
        }
        if records.len() > MAX_RECORDS {
            trim(&mut records);
        }
        Self {
            path,
            records: Mutex::new(records),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Everything worth restoring, oldest first.
    pub fn records(&self) -> Vec<(TaskInfo, PersistedOptions)> {
        self.records
            .lock()
            .unwrap()
            .iter()
            .map(|r| (r.info.clone(), r.opts.clone()))
            .collect()
    }

    /// Insert or update one task. `opts` is only consumed the first time a
    /// task id is seen — later calls keep the originally persisted options.
    pub fn upsert(&self, info: TaskInfo, opts: Option<&DownloadOptions>) {
        {
            let mut records = self.records.lock().unwrap();
            match records.iter_mut().find(|r| r.info.id == info.id) {
                Some(rec) => {
                    rec.info = info;
                    if let Some(o) = opts {
                        rec.opts = PersistedOptions::from_opts(o);
                    }
                }
                None => {
                    let opts = opts
                        .map(PersistedOptions::from_opts)
                        .unwrap_or_else(|| PersistedOptions::placeholder(&info));
                    records.push(TaskRecord { info, opts });
                    if records.len() > MAX_RECORDS {
                        trim(&mut records);
                    }
                }
            }
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Drop a task the user removed, and flush immediately (the UI expects
    /// the task to be gone after a restart too).
    pub fn remove(&self, id: u64) {
        {
            let mut records = self.records.lock().unwrap();
            records.retain(|r| r.info.id != id);
        }
        self.dirty.store(true, Ordering::SeqCst);
        let _ = self.flush();
    }

    /// Write the snapshot atomically. No-op when nothing changed.
    pub fn flush(&self) -> std::io::Result<()> {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let file = StoreFile {
            version: STORE_VERSION,
            tasks: self.records.lock().unwrap().clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        // On Windows `rename` maps to MoveFileEx(MOVEFILE_REPLACE_EXISTING),
        // so this replaces the previous snapshot in one step.
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// Background writer: coalesces progress updates into periodic flushes.
    pub fn spawn_flusher(self: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(FLUSH_INTERVAL).await;
                if let Err(e) = self.flush() {
                    eprintln!("[blitzdl] cannot persist tasks.json: {e}");
                }
            }
        });
    }
}

/// Keep the newest `MAX_RECORDS` entries, evicting finished tasks first so an
/// in-flight or paused download is never dropped for a stale completed one.
fn trim(records: &mut Vec<TaskRecord>) {
    records.sort_by_key(|r| r.info.id);
    let mut excess = records.len().saturating_sub(MAX_RECORDS);
    let mut i = 0;
    while excess > 0 && i < records.len() {
        if records[i].info.status == TaskStatus::Completed {
            records.remove(i);
            excess -= 1;
        } else {
            i += 1;
        }
    }
    while records.len() > MAX_RECORDS {
        records.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "blitzdl-store-test-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("tasks.json")
    }

    fn info(id: u64, status: TaskStatus) -> TaskInfo {
        TaskInfo {
            id,
            url: format!("https://example.com/file{id}.zip"),
            filename: format!("file{id}.zip"),
            output: format!("C:\\downloads\\file{id}.zip"),
            status,
            downloaded: 1234,
            total: 4096,
            speed_bps: 99,
            threads: 8,
            supports_range: true,
            resumed: true,
            speed_limit_bps: Some(2_000_000),
            checksum_algo: Some("sha256".to_string()),
            error: None,
            created_at: 1_700_000_000_000 + id as i64,
            updated_at: 1_700_000_000_000 + id as i64,
            finished_at: None,
            chunks: vec![],
            segment_mode: false,
            retries: 0,
            rescue_published: 0,
            rescue_hits: 0,
            accel_disabled: false,
        }
    }

    #[test]
    fn roundtrip_keeps_task_and_options() {
        let path = temp_path("roundtrip");
        let store = TaskStore::load(path.clone());
        let mut opts = DownloadOptions::default();
        opts.url = "https://example.com/file1.zip".into();
        opts.output = PathBuf::from("C:\\downloads\\file1.zip");
        opts.threads = 12;
        opts.headers = vec![("Authorization".into(), "Bearer t".into())];
        store.upsert(info(1, TaskStatus::Downloading), Some(&opts));
        store.flush().unwrap();

        let reloaded = TaskStore::load(path);
        let records = reloaded.records();
        assert_eq!(records.len(), 1);
        let (restored, popts) = &records[0];
        assert_eq!(restored.id, 1);
        assert_eq!(restored.downloaded, 1234);
        let rebuilt = popts.to_opts();
        assert_eq!(rebuilt.url, "https://example.com/file1.zip");
        assert_eq!(rebuilt.threads, 12);
        assert_eq!(rebuilt.headers.len(), 1);
        assert!(rebuilt.try_resume);
    }

    /// Snapshots written before `preserveMtime` existed must keep loading —
    /// the field is `#[serde(default)]`, never an error.
    #[test]
    fn old_snapshot_without_preserve_mtime_loads_with_default() {
        let path = temp_path("oldmtime");
        let store = TaskStore::load(path.clone());
        store.upsert(info(4, TaskStatus::Paused), Some(&DownloadOptions::default()));
        store.flush().unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let task = &mut v["tasks"][0];
        task["opts"]
            .as_object_mut()
            .unwrap()
            .remove("preserveMtime")
            .expect("field must be present before the strip");
        std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();

        let reloaded = TaskStore::load(path);
        let (_, popts) = &reloaded.records()[0];
        assert_eq!(popts.to_opts().preserve_mtime, None);
    }

    #[test]
    fn same_id_is_updated_not_duplicated() {
        let path = temp_path("upsert");
        let store = TaskStore::load(path);
        store.upsert(info(7, TaskStatus::Downloading), None);
        let mut later = info(7, TaskStatus::Completed);
        later.downloaded = 4096;
        store.upsert(later, None);
        let records = store.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].0.status, TaskStatus::Completed);
        assert_eq!(records[0].0.downloaded, 4096);
    }

    #[test]
    fn remove_drops_the_record() {
        let path = temp_path("remove");
        let store = TaskStore::load(path.clone());
        store.upsert(info(1, TaskStatus::Downloading), None);
        store.upsert(info(2, TaskStatus::Paused), None);
        store.remove(1);
        let records = store.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].0.id, 2);
        // remove() flushes, so a fresh load must agree.
        assert_eq!(TaskStore::load(path).records().len(), 1);
    }

    #[test]
    fn trim_prefers_dropping_completed() {
        let path = temp_path("trim");
        let store = TaskStore::load(path);
        // 200 paused tasks + one old completed task: the completed one goes.
        for id in 2..=(MAX_RECORDS as u64 + 1) {
            store.upsert(info(id, TaskStatus::Paused), None);
        }
        store.upsert(info(1, TaskStatus::Completed), None);
        let records = store.records();
        assert_eq!(records.len(), MAX_RECORDS);
        assert!(
            !records.iter().any(|r| r.0.id == 1),
            "completed task should be evicted first"
        );
    }

    #[test]
    fn corrupt_file_is_preserved_not_overwritten() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "{ not json").unwrap();
        let store = TaskStore::load(path.clone());
        assert!(store.records().is_empty());
        assert!(PathBuf::from(path.with_extension("json.corrupt")).exists());
    }

    /// Snapshots written before the diagnostics fields existed must keep
    /// loading — `#[serde(default)]` backfills zeros, never an error.
    #[test]
    fn old_snapshot_without_stats_loads_with_defaults() {
        let path = temp_path("oldstats");
        let store = TaskStore::load(path.clone());
        store.upsert(info(3, TaskStatus::Paused), None);
        store.flush().unwrap();

        // Strip the diagnostics fields, simulating a pre-v0.3.15 snapshot.
        let raw = std::fs::read_to_string(&path).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        for task in v["tasks"].as_array_mut().unwrap() {
            let info = &mut task["info"];
            if let Some(obj) = info.as_object_mut() {
                assert!(obj.remove("retries").is_some());
                assert!(obj.remove("rescuePublished").is_some());
                assert!(obj.remove("rescueHits").is_some());
                assert!(obj.remove("accelDisabled").is_some());
            }
        }
        std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();

        let reloaded = TaskStore::load(path);
        let records = reloaded.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].0.id, 3);
        assert_eq!(records[0].0.retries, 0);
        assert_eq!(records[0].0.rescue_published, 0);
        assert_eq!(records[0].0.rescue_hits, 0);
        assert!(!records[0].0.accel_disabled);
    }
}
