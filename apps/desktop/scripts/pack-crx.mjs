/**
 * Build the signed CRX3 of the browser extension before `tauri build`
 * bundles it as a resource. The desktop app registers this CRX in the
 * per-user registry so Edge/Chrome auto-install it on next start.
 *
 * Key sources (in order):
 *   1. BLITZDL_CRX_KEY          — PEM content, set by CI from a repo secret
 *   2. BLITZDL_CRX_KEY_PATH     — local dev: path to a PEM file
 *
 * The "key" field in apps/extension/manifest.json locks the extension ID;
 * the CRX must be signed with the matching private key or the browsers
 * will treat it as a different extension.
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..", "..");
const extDir = path.join(repo, "apps", "extension");
const outDir = path.join(repo, "apps", "desktop", "src-tauri", "crx");
const crxPath = path.join(outDir, "blitzdl-extension.crx");

const ci = process.env.CI === "true";
const keyInline = process.env.BLITZDL_CRX_KEY;
const keyPath = process.env.BLITZDL_CRX_KEY_PATH;

let pem = null;
if (keyInline) {
  pem = keyInline.includes("\n") ? keyInline : Buffer.from(keyInline, "base64").toString("utf8");
  if (!pem.includes("PRIVATE KEY")) {
    pem = keyInline; // already plain PEM passed as a single-line env var
  }
} else if (keyPath && fs.existsSync(keyPath)) {
  pem = fs.readFileSync(keyPath, "utf8");
}

if (!pem) {
  if (ci) {
    console.error("pack-crx: BLITZDL_CRX_KEY secret is missing — refusing to ship an unsigned release.");
    process.exit(1);
  }
  // Local dev build without a key: emit a placeholder so the resource
  // glob still resolves; the app falls back to the manual install guide.
  fs.mkdirSync(outDir, { recursive: true });
  fs.copyFileSync(path.join(extDir, "manifest.json"), crxPath);
  console.warn("pack-crx: no key available — wrote a PLACEHOLDER crx (manual install only).");
  process.exit(0);
}

fs.mkdirSync(outDir, { recursive: true });
const tmpKey = path.join(outDir, "key.tmp.pem");
fs.writeFileSync(tmpKey, pem);
try {
  const files = ["manifest.json", "background.js", "popup.html", "popup.js",
    "icons/16.png", "icons/48.png", "icons/128.png"];
  // Node ≥24 refuses to spawn .cmd shims directly — resolve the crx3 bin
  // under pnpm's virtual store and run it with node.
  const crx3Bin = path.join(repo, "apps", "desktop", "node_modules", "crx3", "bin", "crx3.js");
  if (!fs.existsSync(crx3Bin)) {
    console.error("pack-crx: crx3 bin not found — run `pnpm install` in apps/desktop first.");
    process.exit(1);
  }
  execFileSync(process.execPath, [crx3Bin, "-o", crxPath, "--keyPath", tmpKey, ...files], {
    cwd: extDir,
    stdio: "inherit",
  });
  console.log("pack-crx: wrote", crxPath);
} finally {
  fs.rmSync(tmpKey, { force: true });
}
