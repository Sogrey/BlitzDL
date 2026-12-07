//! Task metadata: per-chunk progress persisted next to the output file so a
//! download can be resumed after interruption (retry, pause, crash or reboot).
//!
//! Layout on disk: `<output>.blitzdl.json`, written atomically (tmp + rename).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Metadata schema version.
pub const META_VERSION: u32 = 1;

/// A single chunk's layout and progress. `end` is exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkState {
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
}

impl ChunkState {
    pub fn len(&self) -> u64 {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }

    pub fn is_done(&self) -> bool {
        self.downloaded >= self.len()
    }

    /// Resolved position in the file for a resume request.
    pub fn cursor(&self) -> u64 {
        self.start + self.downloaded.min(self.len())
    }
}

/// On-disk task metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMeta {
    pub version: u32,
    pub url: String,
    /// Absolute path of the output file (not a directory).
    pub output: String,
    pub total_size: u64,
    /// Whether the server supports `Range` for this resource.
    pub supports_range: bool,
    /// Total size derived from headers vs. streamed (unknown up-front).
    #[serde(default)]
    pub stream_without_length: bool,
    /// Validator (`ETag` or `Last-Modified`) used with `If-Range`; guarantees
    /// the remote resource has not changed between sessions.
    #[serde(default)]
    pub validator: Option<String>,
    pub chunks: Vec<ChunkState>,
    /// Wall-clock seconds since epoch, last time the meta was saved.
    pub updated_at: u64,
}

impl TaskMeta {
    /// Sidecar meta path for a given output file: `file.zip` -> `file.zip.blitzdl.json`.
    pub fn sidecar_for(output: &Path) -> PathBuf {
        let mut os = output.as_os_str().to_os_string();
        os.push(".blitzdl.json");
        PathBuf::from(os)
    }

    pub fn downloaded_bytes(&self) -> u64 {
        self.chunks.iter().map(|c| c.downloaded).sum()
    }

    pub fn is_complete(&self) -> bool {
        !self.chunks.is_empty()
            && !self.stream_without_length
            && self.chunks.iter().all(ChunkState::is_done)
    }

    /// Split `total` bytes into `threads` chunks, each at least `min_chunk`
    /// bytes. Returns `None` when `total == 0` (empty file needs no chunks).
    pub fn plan_chunks(total: u64, threads: u32, min_chunk: u64) -> Option<Vec<ChunkState>> {
        if total == 0 {
            return Some(Vec::new());
        }
        // Never split below the minimum chunk size — a 1 MiB file does not
        // benefit from 16 connections.
        let by_min = if min_chunk > 0 { total.div_ceil(min_chunk) } else { 1 };
        let n = (threads.max(1) as u64).min(by_min.max(1)).min(256);
        let base = total / n;
        let rem = total % n;
        let mut chunks = Vec::with_capacity(n as usize);
        let mut pos = 0u64;
        for i in 0..n {
            let size = base + if i < rem { 1 } else { 0 };
            chunks.push(ChunkState {
                start: pos,
                end: pos + size,
                downloaded: 0,
            });
            pos += size;
        }
        Some(chunks)
    }

    pub fn load_for(output: &Path) -> Option<TaskMeta> {
        let path = Self::sidecar_for(output);
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Write the meta atomically (tmp file + rename) so a crash mid-write
    /// never corrupts a resumable task.
    pub fn save_for(&self, output: &Path) -> io::Result<()> {
        let path = Self::sidecar_for(output);
        let tmp = path.with_extension("json.tmp-blitzdl");
        let body = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::other(format!("serialize meta: {e}")))?;
        fs::write(&tmp, body)?;
        // Windows rename fails if dest exists — remove first.
        let _ = fs::remove_file(&path);
        fs::rename(&tmp, &path)
    }

    pub fn remove_for(output: &Path) {
        let _ = fs::remove_file(Self::sidecar_for(output));
    }

    /// Parse and validate a saved meta strictly.
    pub fn parse_and_validate(raw: &str) -> Result<TaskMeta> {
        let meta: TaskMeta = serde_json::from_str(raw)
            .map_err(|e| Error::MetaCorrupted(format!("invalid JSON: {e}")))?;
        if meta.version > META_VERSION {
            return Err(Error::MetaCorrupted(format!(
                "meta version {} is newer than supported {}",
                meta.version, META_VERSION
            )));
        }
        if meta.chunks.is_empty() && !(meta.total_size == 0 || meta.stream_without_length) {
            return Err(Error::MetaCorrupted("no chunks recorded".into()));
        }
        // chunk bounds must tile the file without holes/overlap
        if !meta.stream_without_length {
            let mut expect = 0u64;
            for c in &meta.chunks {
                if c.start != expect || c.end < c.start || c.end > meta.total_size {
                    return Err(Error::MetaCorrupted(format!(
                        "chunk layout invalid at start={} end={} total={}",
                        c.start, c.end, meta.total_size
                    )));
                }
                expect = c.end;
            }
            if expect != meta.total_size {
                return Err(Error::MetaCorrupted(format!(
                    "chunks cover {} bytes but total is {}",
                    expect, meta.total_size
                )));
            }
        }
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_chunks_exact() {
        let chunks = TaskMeta::plan_chunks(10_000, 4, 1).unwrap();
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].start, 0);
        assert_eq!(chunks[3].end, 10_000);
        for w in chunks.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }

    #[test]
    fn plan_chunks_remainder_spread() {
        let chunks = TaskMeta::plan_chunks(10_003, 4, 1).unwrap();
        assert_eq!(chunks.len(), 4);
        let sum: u64 = chunks.iter().map(|c| c.len()).sum();
        assert_eq!(sum, 10_003);
        assert_eq!(chunks[0].len(), 2_501); // first chunks get the +1
        assert_eq!(chunks[3].len(), 2_500);
    }

    #[test]
    fn plan_chunks_respects_min_size() {
        // 10 MB / 16 threads with 1 MiB min chunk -> 10 chunks, not 16
        let chunks = TaskMeta::plan_chunks(10 * 1024 * 1024, 16, 1024 * 1024).unwrap();
        assert_eq!(chunks.len(), 10);
        // tiny files stay single-threaded
        let one = TaskMeta::plan_chunks(1024, 8, 1024 * 1024).unwrap();
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn plan_chunks_empty_file() {
        let chunks = TaskMeta::plan_chunks(0, 8, 1024).unwrap();
        assert!(chunks.is_empty());
    }

    #[test]
    fn chunk_state_progress() {
        let mut c = ChunkState { start: 100, end: 200, downloaded: 40 };
        assert_eq!(c.len(), 100);
        assert!(!c.is_done());
        assert_eq!(c.cursor(), 140);
        c.downloaded = 100;
        assert!(c.is_done());
    }

    #[test]
    fn meta_roundtrip_and_validate() {
        let meta = TaskMeta {
            version: META_VERSION,
            url: "https://example.com/a.zip".into(),
            output: "a.zip".into(),
            total_size: 8,
            supports_range: true,
            stream_without_length: false,
            validator: Some("W/\"x1\"".into()),
            chunks: vec![
                ChunkState { start: 0, end: 4, downloaded: 3 },
                ChunkState { start: 4, end: 8, downloaded: 0 },
            ],
            updated_at: 42,
        };
        let raw = serde_json::to_string(&meta).unwrap();
        assert_eq!(meta.downloaded_bytes(), 3);
        let back = TaskMeta::parse_and_validate(&raw).unwrap();
        assert_eq!(back.chunks.len(), 2);
        assert!(!back.is_complete());
    }

    #[test]
    fn meta_validate_rejects_holes() {
        let broken = TaskMeta {
            version: META_VERSION,
            url: "https://x.example/a".into(),
            output: "a".into(),
            total_size: 10,
            supports_range: true,
            stream_without_length: false,
            validator: None,
            chunks: vec![ChunkState { start: 0, end: 3, downloaded: 0 }],
            updated_at: 0,
        };
        let raw = serde_json::to_string(&broken).unwrap();
        assert!(TaskMeta::parse_and_validate(&raw).is_err());
    }
}
