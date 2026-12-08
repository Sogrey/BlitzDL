//! # blitzdl-core
//!
//! Blazing fast multithreaded HTTP downloader engine in pure Rust.
//!
//! - **Multithreaded chunked downloads** via HTTP `Range` requests
//! - **Resume** across sessions (`.blitzdl.json` sidecar, `If-Range` guarded)
//! - **Speed limiting** with a shared async token bucket
//! - **Checksum verification** (MD5 / SHA-1 / SHA-256)
//! - **Proxy support** (HTTP / HTTPS / SOCKS5)
//! - No output of its own: everything is reported through channels/events
//!
//! Two consumption models:
//! - [`engine::run_download`] — run a single task, drive it yourself (CLI).
//! - [`manager::DownloadManager`] — manage many tasks with events (GUI).
//!
//! ```no_run
//! use blitzdl_core::engine::{run_download, CancelToken, DownloadOptions};
//!
//! #[tokio::main]
//! async fn main() -> blitzdl_core::Result<()> {
//!     let opts = DownloadOptions::new(
//!         "https://example.com/big-file.zip",
//!         "big-file.zip",
//!     )?;
//!     let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
//!     let handle = tokio::spawn(async move { run_download(&opts, tx, CancelToken::new()).await });
//!     while let Some(ev) = rx.recv().await {
//!         println!("{ev:?}");
//!     }
//!     handle
//!         .await
//!         .map_err(|e| blitzdl_core::Error::Other(e.into()))??;
//!     Ok(())
//! }
//! ```

pub mod checksum;
pub mod engine;
pub mod error;
pub mod hls;
pub mod manager;
pub mod meta;
pub mod sniff;
pub mod throttle;
pub mod util;
pub mod ytdlp;

pub use error::{Error, Result};

/// Crate version as reported in the default user agent.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
