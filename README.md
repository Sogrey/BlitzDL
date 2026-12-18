<div align="center">

# ⚡ BlitzDL

**BlitzDL — A fast, free multithreaded downloader written in Rust.**

Cross-platform CLI + Desktop (Tauri 2) · Parallel chunked download · Resume · Speed limit · Checksum · Proxy · HLS video (m3u8 → mp4)

[English](README.md) | [简体中文](README.zh-CN.md) | [Wiki](https://github.com/Sogrey/BlitzDL/wiki)

![Made with Rust](https://img.shields.io/badge/Rust-1.75%2B-orange) ![License: MIT](https://img.shields.io/badge/License-MIT-yellow) ![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-green)

</div>

---

BlitzDL is an open-source downloader, built to provide **parallel chunked
downloading and resume support**, as a free alternative to commercial
multithread download tools (IDM, TDM Fast…). Pure Rust core, no bundled
runtime, no telemetry.

> Developer handbook (build state / release SOP / pitfalls): see [DEV-STATUS.md](DEV-STATUS.md).
>
> User guide (install / quick start / features / HLS / browser extension / CLI / FAQ / architecture): see the [Wiki](https://github.com/Sogrey/BlitzDL/wiki).

- **CLI** — scriptable single / batch downloads with progress bars
- **Desktop** — Tauri 2 + Vue 3 task manager, pause/resume/retry with one click

## Features

- ✅ Multithreaded chunked HTTP(S) download (`Range` requests)
- ✅ Slow-segment rescue: a worker that finishes early claims the tail of a throttled chunk on a fresh connection (dynamic, per-chunk, once)
- ✅ Resume interrupted downloads (`.blitzdl.json` sidecar + `If-Range` change detection)
- ✅ HLS video download (m3u8): master playlists, AES-128 decryption, fMP4 init, concurrent segment fetch, resume, ffmpeg remux to mp4 (falls back to `.ts` without ffmpeg)
- ✅ Video page auto-resolve: HTML sniffing for embedded media, managed [yt-dlp](https://github.com/yt-dlp/yt-dlp) fallback (auto-downloaded on first use, no manual install)
- ✅ Per-task and global speed limiting (shared async token bucket)
- ✅ Checksum verification (MD5 / SHA-1 / SHA-256, streamed hashing)
- ✅ Proxy support (`http://` / `https://` / `socks5://`) — also applied to the yt-dlp fallback
- ✅ Batch download from a URL list file
- ✅ Automatic single-stream fallback for servers without `Range`
- ✅ Custom headers / User-Agent
- ✅ ⚡ BitComet/Thunder style segment view (CLI `-S`, desktop task card)
- ✅ Deep-link hand-off: browser clicks can wake the app with a pre-filled task (`blitzdl://add?url=…`, registered by the installer)
- ✅ Browser extension (Chrome / Edge MV3): asks the running app over loopback first; if it is not running the browser keeps the download
- ✅ Task list survives restarts: unfinished tasks come back as paused, with their headers, proxy and checksum intact
- ✅ Bilingual UI (vue-i18n): one-click Chinese / English toggle in the top bar, choice remembered, OS language followed on first run
- ✅ Built-in self-update: verifies a minisign-signed update package (no OV/EV code-signing certificate required)
- ✅ Pure Rust, cross-platform (Linux / macOS / Windows), free & MIT licensed

## Repository layout

```
blitzdl/
├── crates/
│   ├── blitzdl-core/   # download engine (chunking, resume, throttle, checksum)
│   └── blitzdl-cli/    # `blitzdl` CLI (clap + indicatif)
└── apps/
    ├── desktop/        # Tauri 2 + Vue 3 desktop app
    │   ├── src/        # frontend
    │   └── src-tauri/  # Rust commands + event bridge
    └── extension/      # Chrome/Edge MV3 browser extension
```

## Build from source

Requires Rust 1.75+ (Node 18+ with pnpm for the desktop app).

```
git clone https://github.com/Sogrey/blitzdl
cd blitzdl

# CLI
cargo build --release -p blitzdl-cli
# binary: target/release/blitzdl

# Tests (unit + integration with an in-process HTTP server)
cargo test

# Desktop app (dev mode)
cd apps/desktop
pnpm install
pnpm tauri dev
```

## CLI usage

```
# Basic download (8 threads by default, saved into the current directory)
blitzdl https://example.com/file.zip

# HLS video: m3u8 → mp4 (ffmpeg remux; without ffmpeg a playable .ts is kept)
blitzdl -o video.mp4 https://example.com/stream/master.m3u8

# A video page link: BlitzDL sniffs the HTML for media links and falls
# back to a managed yt-dlp (auto-downloaded on first use) when needed
blitzdl https://www.some-video-site.com/watch/12345

# Specify output file or directory
blitzdl -o output.zip https://example.com/file.zip

# 16 concurrent connections
blitzdl -t 16 https://example.com/big.iso

# BitComet/Thunder style segment view (segment strip + one line per thread)
blitzdl -S -t 16 https://example.com/big.iso

# Limit the whole run to 2 MB/s
blitzdl -L 2MB https://example.com/big.iso

# Verify after download
blitzdl -c sha256:0f5e1a... https://example.com/file.zip

# Batch from a list file (one URL per line, '#' comments)
blitzdl -b links.txt -o downloads/

# Resume an interrupted task (or just re-run the same command — it auto-resumes)
blitzdl -r file.zip.blitzdl.json

# Via proxy
blitzdl -x http://127.0.0.1:7897 https://example.com/file.zip

# Extra header
blitzdl -H "Authorization: Bearer xxx" https://example.com/file.zip
```

Interrupt any download with **Ctrl+C**: progress is saved and resumable. A
second Ctrl+C force-quits.

### Options

```
-o, --output <PATH>    Output file (single URL) or directory
-t, --threads <NUM>    Concurrent connections [default: 8]
-L, --limit <SPEED>    Speed limit for the run, e.g. 2MB / 1.5MiB / 512KB
-c, --checksum <SPEC>  Verify checksum: sha256:<hex> | md5:<hex> | sha1:<hex>
-x, --proxy <URL>      http:// | https:// | socks5:// proxy
-H, --header <H>       Extra request header `Name: value` (repeatable)
-b, --batch <FILE>     Read URLs from a file
-r, --resume <META>    Resume from `.blitzdl.json` sidecar(s)
-S, --segments         BitComet/Thunder style segment view
    --no-resume        Force a fresh download
    --no-ytdlp         Disable the managed yt-dlp fallback for video pages
    --ipv6             Prefer IPv6 (default prefers IPv4)
    --any-ip           Use OS resolver ordering (happy-eyeballs)
-q, --quiet            No progress bars, only result lines
-A, --user-agent <UA>  Custom User-Agent
    --timeout <SECS>   Request timeout [default: 60]
-V, --version          Print version
-h, --help             Print help
```

## Browser extension (Chrome / Edge)

The bundled extension (`apps/extension`) hands browser downloads to BlitzDL:
click a download link and the extension **asks the app over loopback**
(`127.0.0.1:39100`) first. If the app answers, the browser download is
cancelled and the URL is pre-filled in the "new task" dialog (nothing starts
without your confirmation). **If the app is not running, the browser download
simply proceeds** — nothing is ever cancelled up front, and there is no
custom-protocol prompt.

Install (two ways, pick one):

**Option 1 — admin one-click (recommended for Chrome)** — open the
**Extension** panel in the app toolbar and click **Install to browser**,
then approve one UAC prompt. The app writes a force-install policy to
`HKLM\SOFTWARE\Policies\Google\Chrome\ExtensionInstallForcelist` (it reuses
an existing numeric slot and never clobbers other products' entries), so
**Chrome installs and enables the extension from the public update source
on next launch** — no developer mode involved. The panel's **Remove browser
integration** button deletes that policy again (also one UAC prompt).

> Edge limitation: Microsoft restricts force-install policies on Windows
> instances **not joined to an Active Directory domain** to extensions listed
> in the Edge Add-ons store. On such machines this option skips Edge
> automatically and tells you to use Option 2; Edge force-install only works
> on domain machines, or once the extension is published to Edge Add-ons.

**Option 2 — guided install (no admin rights, works for Chrome and Edge)** —
click **Guided install** in the Extension panel: it opens the browser's
extension page and copies the extension path to the clipboard. Then enable
**Developer mode**, click **Load unpacked** and paste the path (Ctrl+V).

Manual fallback (developer mode): open `edge://extensions`, enable
**Developer mode**, click **Load unpacked** and select the `extension`
folder inside the BlitzDL install directory (the panel shows the path
and can copy it for you). Every GitHub Release also attaches a standalone
`blitzdl-extension-<tag>.zip`.

Notes:

- Requires the desktop app; the `blitzdl://` deep link still exists (registered
  by the installer) for cold starts, but day-to-day hand-off uses loopback.
- **The signing key rotated in 0.3.2, so the extension ID is now
  `dpmihmfoalenmdodnpkapinocedodcpl`**: if you loaded the 0.3.1 extension
  manually before, remove that old entry in the extensions page first — it
  will not disappear on its own — then install the new package as above.
- The extension popup has a master switch and shows recently captured links
  with the outcome ("handed to BlitzDL", "app not running — browser download",
  "Alt bypass", …).
- **The Alt bypass is off by default**: tick "hold Alt to keep downloads in the
  browser" in the popup and grant the "read websites" permission once. A
  background service worker cannot read keyboard state, so a tiny content
  script records the Alt+click; it is used for that only and never reads page
  content.
- Non-http(s) links are never intercepted. Loopback hand-off needs both app and
  extension at 0.3.19 or newer (older extensions still use the protocol prompt).

## How it works

1. **Probe** — `GET` with `Range: bytes=0-0` to learn the total size, whether
   the server honours ranges, an `ETag`/`Last-Modified` validator and a
   filename from `Content-Disposition`.
2. **Plan** — split the file into chunks (never smaller than 1 MiB), pre-allocate
   the output file and persist the `.blitzdl.json` sidecar immediately.
3. **Workers** — one connection per chunk (HTTP/1.1, one congestion window per
   stream), each seeking to its own offset in the file, all sharing one
   rate-limit bucket. Broken chunk bodies are retried with exponential
   backoff. `If-Range` guarantees a resume refuses to mix data from a changed
   remote file: it restarts from zero instead.
4. **Finalize** — sync, optional checksum verification, sidecar cleanup.

For `m3u8` links the task flows through a dedicated HLS pipeline instead:
master playlists are resolved to the highest-bandwidth variant; segments are
fetched concurrently (AES-128 decrypted and fMP4 init segments handled),
staged into a `<output>.parts/` directory that doubles as the resume state,
then concatenated and remuxed with `ffmpeg -c copy` when the output is
`*.mp4`. Live streams (no `#EXT-X-ENDLIST`) are rejected — VOD only.

## Auto-update

The current version is shown next to the app name in the toolbar — click it
to check for updates; when one exists a **Download and install** button
appears below. The app also checks silently once on startup and only shows
the banner when an update actually exists (never when up to date or offline).

- Update packages are signed with a **minisign key**; the app verifies the
  bundled public key before running the installer. This is independent of
  Windows Authenticode, so **updates work without an OV/EV certificate**.
- First install and later updates are different things: the SmartScreen
  warning comes from an Authenticode-unsigned installer, while updates just
  hand an already-verified installer to the OS and are not blocked.
- Desktop auto-update covers Windows and macOS **Apple Silicon**. Intel Mac
  desktop builds were dropped in 0.3.2 (GitHub retired the Intel macOS
  runner); Intel Mac users can use the CLI builds.
- Update checks and installer downloads go straight to GitHub Releases. No
  third-party mirror is baked in: those free "accelerator" domains die often,
  and a mirror pinned inside `latest.json` takes OTA down for every installed
  version at once. A mirror can be opted in at release time via
  `BLITZDL_UPDATE_URL_BASE`; a failed download offers retry and a manual
  download link instead of a dead end.

## Roadmap

- [x] Range chunk download
- [x] Resume support (incl. `If-Range` resource-change detection)
- [x] Progress bar (CLI & desktop)
- [x] ⚡ Segment view: BitComet/Thunder style segment strip + per-thread detail (CLI `-S`, desktop task card)
- [x] Speed limit (per-task + global, hot-adjustable)
- [x] Checksum verify (MD5 / SHA-1 / SHA-256)
- [x] Proxy support
- [x] Batch download
- [x] HLS video download (m3u8 → mp4, AES-128, fMP4, resume)
- [x] Video page auto-resolve (HTML sniffing + managed yt-dlp fallback)
- [x] Multi-platform CI/CD (tag `v*` → GitHub Release with CLI binaries + desktop installers)
- [x] Deep-link `blitzdl://add?url=…`: wakes the app and pre-fills the "new task" dialog for the user to confirm (protocol registered/unregistered by the installer)
- [x] Browser extension (Chrome/Edge): intercept download links and hand them to BlitzDL via the deep link
- [x] Two install paths: admin one-click (Chrome policy force-install; Edge store-only on non-domain machines) + guided install
- [x] In-app self-update (minisign-verified, no OV/EV certificate needed)
- [ ] Publish the extension to Edge Add-ons (unlocks full one-click install for Edge)
- [ ] Live stream recording (HLS without `ENDLIST`)
- [x] Task list persistence across desktop restarts (atomic snapshot, newest 200 kept, flushed on exit)
- [ ] Torrent / Metalink (via external helpers)

Next up:

- [x] Structured logging via `tauri-plugin-log` (daily files `blitzdl-YYYY-MM-DD.log` in the OS log dir, key events only, newest 14 days kept; "logs" entry in the status bar opens the folder; CLI already logs)
- [x] Frontend unit tests (Vitest, 113 cases: format/types helpers, useTasks event store, useUpdater state machine, TaskCard & AddTaskPanel interactions, i18n catalogs & switching, App-level language toggle; wired into CI)
- [x] UI internationalization (vue-i18n: zh-CN / en-US, one-click toggle in the top bar, choice persisted to localStorage, OS language followed on first run; Rust-side logs stay Chinese)

## Releasing

Push a tag to publish:

```
git tag v0.1.0
git push origin v0.1.0
```

The [Release workflow](.github/workflows/release.yml) builds on all three
platforms (CLI: Linux x86_64 glibc/musl, Windows x64, macOS x64/ARM64;
Desktop: NSIS `.exe`, `.deb`/`.AppImage`, `.dmg`/`.app.tar.gz` —
macOS desktop builds are **Apple Silicon only**) and publishes
a GitHub Release with `SHA256SUMS.txt` and `latest.json` (the updater
manifest). Pre-release tags (e.g. `v0.2.0-rc1`) are marked as pre-releases.

### Repository secrets required to release

Desktop update packages must be signed; the `desktop` job fails if either
secret is missing:

| Secret | Value |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Full contents of the private key emitted by `tauri signer generate` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password of that key |

Lose the private key and you can no longer ship updates that existing
clients will accept — keep an offline backup. For local release builds,
point `TAURI_SIGNING_PRIVATE_KEY` at the key file path.

## Similar projects

- [Para-DL](https://github.com/tawsifx/Para-DL) — 16-channel Rust CLI with
  anti-throttle watchdog (inspiration for this project's scope).
- aria2 / Motrix — mature open-source alternatives.

## License

MIT © [Sogrey](https://github.com/Sogrey)

> AI生成
