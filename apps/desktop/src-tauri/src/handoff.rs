//! Loopback hand-off server for the browser extension.
//!
//! Why this exists: the extension used to hand a download over by opening
//! `blitzdl://add?url=…` in a tab, which makes Chrome show its "此站点正在
//! 尝试打开 BlitzDL" prompt. The extension cannot observe the user's answer
//! (no event, no callback) and had *already* cancelled + erased the browser
//! download — so clicking "取消" lost the file entirely (≤ v0.3.18).
//!
//! Now the extension asks first over loopback:
//!
//!   POST /add  → 200 means "accepted, cancel the browser download"
//!              → anything else (no listener, 403, 4xx/5xx) means
//!                "leave it to the browser"
//!
//! No OS prompt, and the browser keeps the download whenever this app is
//! absent. This is the URL-hand-off subset of the phase-2 in-app bridge; it
//! deliberately does NOT pass cookies/headers (that stays a separate,
//! security-reviewed step).
//!
//! Security posture:
//! - bound to 127.0.0.1 only (no LAN exposure, no firewall prompt in practice)
//! - a request that arrives with a browser `Origin` header is accepted only
//!   from our extension ID, so a random web page cannot POST tasks here
//! - only http(s) targets, same rule as the deep link
//! - request line / header count / body size are all capped

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Ports scanned by the extension, in order. Keep in sync with
/// `apps/extension/background.js` (`BLITZDL_PORTS`).
pub const PORT_RANGE: std::ops::RangeInclusive<u16> = 39100..=39109;

/// `chrome-extension://<id>` for the bundled MV3 extension (fixed by the
/// manifest `key`). Edge uses the same ID because the key is identical.
const EXTENSION_ORIGIN: &str = "chrome-extension://dpmihmfoalenmdodnpkapinocedodcpl";

const MAX_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY: usize = 8 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

static BOUND_PORT: OnceLock<u16> = OnceLock::new();

/// Bind the first free port in [`PORT_RANGE`] and serve on a background
/// thread. `on_add` is called for every accepted download URL — it runs on
/// the listener thread, so it must stay quick (ours only emits a Tauri event).
///
/// Returns the port, or `None` when every port in the range is taken.
pub fn start<F>(on_add: F) -> Option<u16>
where
    F: Fn(String) + Send + Sync + 'static,
{
    let listener = PORT_RANGE
        .clone()
        .find_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok())?;
    let port = listener.local_addr().ok()?.port();
    let _ = BOUND_PORT.set(port);

    let handler: Arc<dyn Fn(String) + Send + Sync> = Arc::new(on_add);
    std::thread::Builder::new()
        .name("blitzdl-handoff".into())
        .spawn(move || serve(listener, handler))
        .ok()?;
    Some(port)
}

/// Accept loop. One connection at a time is plenty (a hand-off happens when a
/// human clicks a download link) and keeps the thread count flat.
fn serve(listener: TcpListener, on_add: Arc<dyn Fn(String) + Send + Sync>) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        if let Some(req) = read_request(&mut stream) {
            let (status, extra_cors, body, accepted) = route(&req);
            if let Some(url) = accepted {
                on_add(url);
            }
            let _ = write_response(&mut stream, status, extra_cors, &body);
        }
    }
}

#[derive(Debug)]
struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Read one HTTP/1.1 request. Anything malformed or oversized returns `None`
/// (the connection is simply dropped).
fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];

    // Read until the header block is complete.
    let head_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_LINE + MAX_HEADERS * MAX_LINE {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = std::str::from_utf8(&buf[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut headers = Vec::new();
    for line in lines.take(MAX_HEADERS) {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }

    // Body: whatever already arrived plus exactly Content-Length more.
    let mut body = buf[head_end + 4..].to_vec();
    let want: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    if want > MAX_BODY {
        return None;
    }
    while body.len() < want {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(want);

    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Route a request. Returns `(status, extra CORS header or "", body, url to
/// accept)`. The URL is only set for a successful `/add`, so the caller does
/// the side effect after the response is known-good.
fn route(req: &Request) -> (u16, Option<String>, String, Option<String>) {
    // Preflight is unnecessary for the extension (it posts text/plain), but
    // browsers may still send one — answer it instead of failing weirdly.
    if req.method == "OPTIONS" {
        return (204, cors_for(req), String::new(), None);
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/ping") => (
            200,
            // Read-only and side-effect free, so a wildcard is fine here and
            // keeps the probe working even when no Origin header is sent.
            Some("Access-Control-Allow-Origin: *".to_string()),
            json_ok(&[("app", "blitzdl"), ("version", env!("CARGO_PKG_VERSION"))]),
            None,
        ),
        ("POST", "/add") => {
            // A browser-attached Origin that is not our extension = a web page
            // trying to enqueue downloads. Refuse it. No Origin at all means a
            // local process (or our own tests) — allowed, it cannot be reached
            // from a web page without an Origin header.
            if let Some(origin) = req.header("origin") {
                if origin != EXTENSION_ORIGIN {
                    return (403, cors_for(req), json_err("bad origin"), None);
                }
            }
            let Some(url) = parse_body_url(&req.body) else {
                return (400, cors_for(req), json_err("missing url"), None);
            };
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return (400, cors_for(req), json_err("unsupported scheme"), None);
            }
            (200, cors_for(req), json_ok(&[("ok", "true")]), Some(url))
        }
        _ => (404, cors_for(req), json_err("not found"), None),
    }
}

/// Echo the request origin back only when it is ours; otherwise send nothing
/// (the browser then blocks the cross-origin read, which is the intent).
fn cors_for(req: &Request) -> Option<String> {
    match req.header("origin") {
        Some(o) if o == EXTENSION_ORIGIN => Some(format!(
            "Access-Control-Allow-Origin: {o}\r\n\
             Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
             Access-Control-Allow-Headers: Content-Type\r\n\
             Access-Control-Max-Age: 600"
        )),
        _ => None,
    }
}

/// `{"url": "…"}` — tolerant about extra keys, strict about the type.
fn parse_body_url(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let url = value.get("url")?.as_str()?.trim();
    if url.is_empty() {
        return None;
    }
    Some(url.to_string())
}

fn json_ok(pairs: &[(&str, &str)]) -> String {
    let map: serde_json::Map<String, serde_json::Value> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
        .collect();
    serde_json::Value::Object(map).to_string()
}

fn json_err(msg: &str) -> String {
    serde_json::json!({ "ok": false, "error": msg }).to_string()
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    extra_cors: Option<String>,
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        _ => "Not Found",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n",
        body.len()
    );
    if let Some(cors) = extra_cors {
        head.push_str(&cors);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

/// Convenience for tests: the address the server binds to.
#[cfg(test)]
pub fn loopback_addr(port: u16) -> std::net::SocketAddr {
    std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Request {
        Request {
            method: method.into(),
            path: path.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn ping_is_side_effect_free_and_cors_open() {
        let (status, cors, body, accepted) = route(&req("GET", "/ping", &[], ""));
        assert_eq!(status, 200);
        assert_eq!(cors.as_deref(), Some("Access-Control-Allow-Origin: *"));
        assert!(body.contains("\"app\":\"blitzdl\""));
        assert!(accepted.is_none());
    }

    #[test]
    fn add_accepts_our_extension_origin_and_returns_the_url() {
        let r = req(
            "POST",
            "/add",
            &[("Origin", EXTENSION_ORIGIN), ("Content-Type", "text/plain")],
            r#"{"url":"https://example.com/a.zip"}"#,
        );
        let (status, cors, _, accepted) = route(&r);
        assert_eq!(status, 200);
        assert_eq!(accepted.as_deref(), Some("https://example.com/a.zip"));
        assert!(cors.unwrap().contains(EXTENSION_ORIGIN));
    }

    #[test]
    fn add_rejects_a_foreign_browser_origin() {
        // A page script posting to localhost must not enqueue downloads.
        let r = req(
            "POST",
            "/add",
            &[("Origin", "https://evil.example")],
            r#"{"url":"https://example.com/a.zip"}"#,
        );
        let (status, cors, _, accepted) = route(&r);
        assert_eq!(status, 403);
        assert!(accepted.is_none());
        assert!(cors.is_none(), "no ACAO for a foreign origin");
    }

    #[test]
    fn add_rejects_non_http_targets_and_missing_url() {
        for body in [
            r#"{"url":"file:///etc/passwd"}"#,
            r#"{"url":"blitzdl://add?url=x"}"#,
            r#"{"url":""}"#,
            r#"{"nope":1}"#,
            "not json",
        ] {
            let r = req("POST", "/add", &[], body);
            let (status, _, _, accepted) = route(&r);
            assert!(status >= 400, "body {body} must be rejected");
            assert!(accepted.is_none(), "body {body} must not be accepted");
        }
    }

    #[test]
    fn unknown_paths_and_methods_are_404() {
        assert_eq!(route(&req("GET", "/add", &[], "")).0, 404);
        assert_eq!(route(&req("GET", "/nope", &[], "")).0, 404);
        assert_eq!(route(&req("DELETE", "/ping", &[], "")).0, 404);
    }

    /// End-to-end through `start()` (the entry point the app uses): it must
    /// bind the first free port in the range and hand the URL to the caller.
    #[test]
    fn start_binds_a_port_and_accepts_an_extension_handoff() {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let port = start(move |url| {
            let _ = tx.send(url);
        })
        .expect("a port in the range must be bindable");
        assert!(
            PORT_RANGE.contains(&port),
            "bound {port} outside {PORT_RANGE:?}"
        );

        let mut client = TcpStream::connect(loopback_addr(port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = r#"{"url":"https://example.com/from-start.bin"}"#;
        let request = format!(
            "POST /add HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {EXTENSION_ORIGIN}\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "got: {response}");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "https://example.com/from-start.bin"
        );
    }

    /// End-to-end over a real socket: the handler receives the URL and the
    /// extension gets a 200 it can trust.
    #[test]
    fn serves_a_real_post_over_loopback() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let handler: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |url| {
            let _ = tx.send(url);
        });
        std::thread::spawn(move || serve(listener, handler));

        let mut client = TcpStream::connect(loopback_addr(port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = r#"{"url":"https://example.com/b.bin"}"#;
        let request = format!(
            "POST /add HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {EXTENSION_ORIGIN}\r\n\
             Content-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(request.as_bytes()).unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "got: {response}");
        assert!(response.contains(EXTENSION_ORIGIN));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "https://example.com/b.bin"
        );
    }
}
