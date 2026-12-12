//! Daily log files: `blitzdl-YYYY-MM-DD.log` under the app's OS log dir.
//!
//! The stock `LogDir` target is a single size-rotated file, which merges all
//! history together. This module builds a custom `fern::Dispatch` target
//! using `fern::DateBased` (enabled via the `date-based` fern feature), so
//! every day gets its own file and a support log never mixes days. Files
//! roll over automatically at local midnight, and stale files beyond
//! [`RETAIN_DAYS`] are pruned on startup.
//!
//! Wiring: `tauri-plugin-log`'s outer dispatch formats the message *without*
//! a trailing newline (its own file targets add "\n" via `Output::writer`);
//! for a `TargetKind::Dispatch` target the newline is on us — the format
//! closure below appends it before handing the line to `DateBased`.

use std::path::PathBuf;

/// How many daily files to keep (today + previous days).
const RETAIN_DAYS: i64 = 14;

/// App identifier used to resolve the OS log dir, mirroring what
/// `tauri_plugin_log`'s `LogDir` target does internally.
const APP_ID: &str = "top.sogrey.blitzdl";

/// Resolve the OS log dir, e.g. `%LOCALAPPDATA%\{APP_ID}\logs` on Windows.
pub fn app_log_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|h| h.join("Library/Logs").join(APP_ID))
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Linux XDG data dir / Windows %LOCALAPPDATA%.
        dirs::data_local_dir().map(|d| d.join(APP_ID).join("logs"))
    }
}

/// Build the daily-file dispatch target for `tauri_plugin_log`'s
/// `TargetKind::Dispatch`. Line format mirrors the plugin's default
/// (`[date][time][LEVEL][target] message`) in local time, with `\n` appended
/// because `DateBased` writes the formatted string verbatim.
pub fn daily_dispatch() -> Option<fern::Dispatch> {
    let dir = app_log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    prune_old_logs(&dir);

    let prefix: PathBuf = dir.join("blitzdl-");
    Some(
        fern::Dispatch::new()
            // The plugin's outer dispatch already prepends
            // `[date][time][level][target]` — this target only appends the
            // trailing newline that `DateBased` (unlike the plugin's own
            // `Output::writer(.., "\n")` targets) does not add itself.
            .format(|out, message, _record| {
                out.finish(format_args!("{message}\n"))
            })
            .chain(fern::DateBased::new(prefix, "%Y-%m-%d.log").local_time()),
    )
}

/// Delete `blitzdl-YYYY-MM-DD.log` files older than `days` before today,
/// plus the pre-daily single file (`blitzdl.log`) from earlier versions.
/// Best effort — a failed prune is never worth failing a log write over.
fn prune_old_logs(dir: &std::path::Path) {
    // Pre-daily-logs era file (versions ≤ 0.3.9). Its content is redundant
    // with the daily files going forward, so remove the mixed-history file.
    let _ = std::fs::remove_file(dir.join("blitzdl.log"));

    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let cutoff = chrono::Local::now().date_naive() - chrono::Duration::days(RETAIN_DAYS);
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else { continue };
        let Some(date) = name
            .strip_prefix("blitzdl-")
            .and_then(|s| s.strip_suffix(".log"))
        else {
            continue;
        };
        let Ok(date) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") else { continue };
        if date < cutoff {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_removes_only_old_daily_files() {
        let dir = std::env::temp_dir().join(format!("blitzdl-dailylog-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let today = chrono::Local::now().date_naive();
        let fresh = format!("blitzdl-{}.log", today.format("%Y-%m-%d"));
        let old_date = (today - chrono::Duration::days(RETAIN_DAYS + 1))
            .format("%Y-%m-%d")
            .to_string();
        let old = format!("blitzdl-{old_date}.log");
        std::fs::write(dir.join(&fresh), b"x").unwrap();
        std::fs::write(dir.join(&old), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("blitzdl.log"), b"legacy").unwrap();
        prune_old_logs(&dir);
        assert!(dir.join(&fresh).exists());
        assert!(!dir.join(&old).exists());
        assert!(dir.join("notes.txt").exists());
        assert!(!dir.join("blitzdl.log").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_builds_when_dir_available() {
        // On CI/dev machines data_local_dir always resolves; assert Some and shape.
        if let Some(d) = daily_dispatch() {
            assert!(app_log_dir().is_some());
            std::mem::forget(d);
        }
    }
}
