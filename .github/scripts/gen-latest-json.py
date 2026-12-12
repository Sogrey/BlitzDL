#!/usr/bin/env python3
"""Merge the per-platform updater signatures into a single latest.json.

Tauri's updater reads this manifest, compares `version` with the running app
and downloads the platform entry it matches. Every platform builds on its own
runner, so each one only knows about its own assets — this script stitches
them together at publish time.

Usage:  GITHUB_REF_NAME=v0.3.2 GITHUB_REPOSITORY=Sogrey/BlitzDL \
        python3 .github/scripts/gen-latest-json.py release

The download URLs are prefixed with the ghfast.top mirror because raw
GitHub asset downloads are unreachable for most users in mainland China.
Set BLITZDL_UPDATE_URL_BASE to override (e.g. a self-hosted mirror).
"""

import json
import os
import pathlib
import sys
from datetime import datetime, timezone

rel_dir = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "release")
tag = os.environ["GITHUB_REF_NAME"]
repo = os.environ["GITHUB_REPOSITORY"]
version = tag.lstrip("v")

url_base = os.environ.get(
    "BLITZDL_UPDATE_URL_BASE",
    f"https://ghfast.top/https://github.com/{repo}/releases/download/{tag}",
)


def platform_of(name: str):
    """Map a signature filename to the Tauri platform key, or None."""
    n = name.lower()
    if n.endswith(".exe.sig"):
        return "windows-x86_64"
    if n.endswith(".app.tar.gz.sig"):
        if "aarch64" in n or "arm64" in n:
            return "darwin-aarch64"
        if "x64" in n or "x86_64" in n:
            return "darwin-x86_64"
        return "darwin-aarch64"  # universal / apple-silicon default
    if n.endswith(".appimage.sig"):
        if "aarch64" in n or "arm64" in n:
            return "linux-aarch64"
        return "linux-x86_64"
    return None


platforms = {}
for sig in sorted(rel_dir.glob("*.sig")):
    plat = platform_of(sig.name)
    if not plat:
        print(f"skip (unknown platform): {sig.name}")
        continue
    asset = sig.name[: -len(".sig")]
    if not (rel_dir / asset).is_file():
        print(f"skip (asset missing for {sig.name})")
        continue
    platforms[plat] = {
        "signature": sig.read_text(encoding="utf-8").strip(),
        "url": f"{url_base}/{asset}",
    }

if not platforms:
    print("no updater signatures found — did the build sign anything?", file=sys.stderr)
    sys.exit(1)

doc = {
    "version": version,
    "notes": f"BlitzDL {version} — https://github.com/{repo}/releases/tag/{tag}",
    "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": platforms,
}

out = rel_dir / "latest.json"
out.write_text(json.dumps(doc, ensure_ascii=False, indent=2), encoding="utf-8")
print(out.read_text(encoding="utf-8"))
