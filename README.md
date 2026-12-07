<div align="center">

# ⚡ BlitzDL

**BlitzDL — A fast, free multithreaded downloader written in Rust.**

Cross-platform CLI + Desktop (Tauri 2) · Parallel chunked download · Resume · Speed limit · Checksum · Proxy

[English](README.md) | [简体中文](README.zh-CN.md)

![Made with Rust](https://img.shields.io/badge/Rust-1.75%2B-orange) ![License: MIT](https://img.shields.io/badge/License-MIT-yellow) ![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-green)

</div>

---

BlitzDL is an open-source downloader, built to provide **parallel chunked
downloading and resume support**, as a free alternative to commercial
multithread download tools (IDM, TDM Fast…). Pure Rust core, no bundled
runtime, no telemetry.

- **CLI** — scriptable single / batch downloads with progress bars
- **Desktop** — Tauri 2 + Vue 3 task manager, pause/resume/retry with one click

## Features

- ✅ Multithreaded chunked HTTP(S) download (`Range` requests)
- ✅ Resume interrupted downloads (`.blitzdl.json` sidecar + `If-Range` change detection)
- ✅ Per-task and global speed limiting (shared async token bucket)
- ✅ Checksum verification (MD5 / SHA-1 / SHA-256, streamed hashing)
- ✅ Proxy support (`http://` / `https://` / `socks5://`)
- ✅ Batch download from a URL list file
- ✅ Automatic single-stream fallback for servers without `Range`
- ✅ Custom headers / User-Agent
- ✅ ⚡ BitComet/Thunder style segment view (CLI `-S`, desktop task card)
- ✅ Pure Rust, cross-platform (Linux / macOS / Windows), free & MIT licensed

## Repository layout

```
blitzdl/
├── crates/
│   ├── blitzdl-core/   # download engine (chunking, resume, throttle, checksum)
│   └── blitzdl-cli/    # `blitzdl` CLI (clap + indicatif)
└── apps/
    └── desktop/        # Tauri 2 + Vue 3 desktop app
        ├── src/        # frontend
        └── src-tauri/  # Rust commands + event bridge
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
    --ipv6             Prefer IPv6 (default prefers IPv4)
    --any-ip           Use OS resolver ordering (happy-eyeballs)
-q, --quiet            No progress bars, only result lines
-A, --user-agent <UA>  Custom User-Agent
    --timeout <SECS>   Request timeout [default: 60]
-V, --version          Print version
-h, --help             Print help
```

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

## Roadmap

- [x] Range chunk download
- [x] Resume support (incl. `If-Range` resource-change detection)
- [x] Progress bar (CLI & desktop)
- [x] ⚡ Segment view: BitComet/Thunder style segment strip + per-thread detail (CLI `-S`, desktop task card)
- [x] Speed limit (per-task + global, hot-adjustable)
- [x] Checksum verify (MD5 / SHA-1 / SHA-256)
- [x] Proxy support
- [x] Batch download
- [x] Multi-platform CI/CD (tag `v*` → GitHub Release with CLI binaries + desktop installers)
- [ ] Task list persistence across desktop restarts
- [ ] Browser clipboard / deep-link integration
- [ ] Torrent / Metalink (via external helpers)

## Releasing

Push a tag to publish:

```
git tag v0.1.0
git push origin v0.1.0
```

The [Release workflow](.github/workflows/release.yml) builds on all three
platforms (CLI: Linux x86_64 glibc/musl, Windows x64, macOS x64/ARM64;
Desktop: NSIS `.exe`, `.deb`/`.AppImage`, `.dmg`) and publishes a GitHub
Release with `SHA256SUMS.txt`. Pre-release tags (e.g. `v0.2.0-rc1`) are
marked as pre-releases.

## Similar projects

- [Para-DL](https://github.com/tawsifx/Para-DL) — 16-channel Rust CLI with
  anti-throttle watchdog (inspiration for this project's scope).
- aria2 / Motrix — mature open-source alternatives.

## License

MIT © [Sogrey](https://github.com/Sogrey)


