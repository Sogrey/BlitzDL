//! Small helpers shared by CLI / GUI / engine: human speed parsing and
//! formatting, filename extraction from URLs and `Content-Disposition`.

use std::path::{Path, PathBuf};

/// Parse a human speed like `2MB`, `512KB/s`, `1.5MiB`, `2M`, `800` into bytes/s.
///
/// Suffix matching is case-insensitive; decimal (`KB`=1000) and IEC
/// (`KiB`=1024) units are honored; a bare number is bytes/s.
pub fn parse_speed(text: &str) -> Option<u64> {
    let text = text.trim().trim_end_matches("/s").trim();
    if text.is_empty() {
        return None;
    }
    // Split into numeric prefix and unit suffix at the first non-numeric char.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
    }
    let (num_part, suffix) = text.split_at(i);
    if num_part.is_empty() || suffix.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let num: f64 = num_part.parse().ok()?;
    if !num.is_finite() || num < 0.0 {
        return None;
    }
    let unit = suffix.trim().to_ascii_lowercase();
    let mult: u64 = match unit.as_str() {
        "" => 1,
        "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "kib" => 1024,
        "mib" => 1024 * 1024,
        "gib" => 1024 * 1024 * 1024,
        "tib" => 1_099_511_627_776,
        _ => return None,
    };
    Some((num * mult as f64).round() as u64)
}

/// `1234567` -> `1.18 MB/s` style formatting (binary units, one decimal).
pub fn fmt_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", fmt_bytes(bytes_per_sec))
}

/// `1234567` -> `1.18 MB`
pub fn fmt_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// Extract a sane filename from a URL (used when the caller passes a
/// directory as the output).
pub fn filename_from_url(url: &url::Url) -> Option<String> {
    let last = url.path().rsplit('/').next()?;
    let decoded = percent_decode(last);
    if decoded.is_empty() {
        None
    } else {
        sanitize_filename(&decoded)
    }
}

/// Parse `Content-Disposition: attachment; filename="x.zip"` /
/// `filename*=UTF-8''%E4%B8%AD.zip`.
pub fn filename_from_content_disposition(value: &str) -> Option<String> {
    // RFC 5987 ext-encoded name wins.
    for part in value.split(';') {
        let part = part.trim();
        if let Some(rest) = part
            .strip_prefix("filename*=")
            .or_else(|| part.strip_prefix("FILENAME*="))
        {
            // charset''percent-encoded
            let encoded = rest.split("''").nth(1)?;
            return sanitize_filename(&percent_decode(encoded));
        }
    }
    for part in value.split(';') {
        let part = part.trim();
        if let Some(rest) = part
            .strip_prefix("filename=")
            .or_else(|| part.strip_prefix("FILENAME="))
        {
            let name = rest.trim().trim_matches('"');
            if !name.is_empty() {
                return sanitize_filename(&percent_decode(name));
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                hex_val(bytes.get(i + 1).copied()),
                hex_val(bytes.get(i + 2).copied()),
            ) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: Option<u8>) -> Option<u8> {
    match b? {
        c @ b'0'..=b'9' => Some(c - b'0'),
        c @ b'a'..=b'f' => Some(c - b'a' + 10),
        c @ b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn sanitize_filename(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect();
    Some(cleaned)
}

/// Choose the concrete output file path:
/// - `base` is a directory (existing, or `dir_hint`) -> append the derived filename
/// - `base` is a file path -> use as-is
pub fn resolve_output(base: &Path, filename_hint: Option<&str>, is_dir_hint: bool) -> PathBuf {
    if is_dir_hint {
        let name = filename_hint.unwrap_or("download.bin");
        base.join(name)
    } else {
        base.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_parsing() {
        assert_eq!(parse_speed("2MB"), Some(2_000_000));
        assert_eq!(parse_speed("2MiB"), Some(2 * 1024 * 1024));
        assert_eq!(parse_speed("512KB/s"), Some(512_000));
        assert_eq!(parse_speed("1.5M"), Some(1_500_000));
        assert_eq!(parse_speed("1G"), Some(1_000_000_000));
        assert_eq!(parse_speed("1024"), Some(1024));
        assert_eq!(parse_speed("0"), Some(0));
        assert_eq!(parse_speed("abc"), None);
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1024 * 1024), "1.00 MB");
        assert_eq!(fmt_speed(1_500_000), "1.43 MB/s");
    }

    #[test]
    fn filenames_from_urls() {
        let u = url::Url::parse("https://example.com/files/data%20set.zip?token=1").unwrap();
        assert_eq!(filename_from_url(&u).as_deref(), Some("data set.zip"));
        let u = url::Url::parse("https://example.com/").unwrap();
        assert_eq!(filename_from_url(&u), None);
    }

    #[test]
    fn filenames_from_disposition() {
        assert_eq!(
            filename_from_content_disposition("attachment; filename=\"report.tar.gz\"")
                .as_deref(),
            Some("report.tar.gz")
        );
        assert_eq!(
            filename_from_content_disposition("attachment; filename*=UTF-8''%E6%8A%A5%E5%91%8A.zip")
                .as_deref(),
            Some("报告.zip")
        );
    }

    #[test]
    fn sanitize_rejects_traversal() {
        assert_eq!(sanitize_filename(".."), None);
        assert_eq!(sanitize_filename("a/b.txt").as_deref(), Some("a_b.txt"));
    }
}
