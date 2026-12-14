use thiserror::Error;

/// BlitzDL core error type.
#[derive(Error, Debug)]
pub enum Error {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid URL `{0}`")]
    InvalidUrl(String),

    #[error("server did not report a content length for `{0}`")]
    UnknownLength(String),

    #[error("metadata file is corrupted: {0}")]
    MetaCorrupted(String),

    #[error("task paused at {downloaded}/{total} bytes")]
    Paused { downloaded: u64, total: u64 },

    #[error("task cancelled")]
    Cancelled,

    /// The remote resource changed while resuming (`If-Range` mismatch or a
    /// server that ignores ranges mid-transfer). The engine restarts the
    /// task from zero; this variant is internal plumbing.
    #[error("remote resource changed during resume")]
    ResourceChanged,

    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("unsupported proxy `{0}` (expect http://, https:// or socks5://)")]
    BadProxy(String),

    /// The server answered with `cf-mitigated: challenge` — a human-verification
    /// wall (Cloudflare or similar). BlitzDL detects but never bypasses it:
    /// a permanent failure, no retry budget is burned. The user should switch
    /// to a mirror or fetch a direct link in a browser.
    #[error("目标站要求人机验证（cf-mitigated: challenge），下载器不绕过；请换用镜像直链或在浏览器中获取直链后重试")]
    BlockedByChallenge,

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl Error {
    /// True when the error represents an intentional stop (pause/cancel)
    /// rather than a real failure. A paused task keeps its progress and
    /// can be resumed later.
    pub fn is_intentional_stop(&self) -> bool {
        matches!(self, Error::Paused { .. } | Error::Cancelled)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
