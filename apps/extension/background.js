/**
 * BlitzDL browser extension — background service worker.
 *
 * Intercepts browser downloads (chrome.downloads.onCreated) and asks the
 * desktop app over loopback whether it wants them (`POST /add`). Only a 200
 * answer cancels the browser download; anything else leaves the browser
 * download untouched.
 *
 * Why "ask first": up to v0.3.18 the hand-off used a `blitzdl://` deep link,
 * which forces Chrome to show "此站点正在尝试打开 BlitzDL". The extension
 * cannot see the user's answer and had already cancelled the download, so
 * clicking "取消" lost the file. Now there is no prompt at all: app running
 * → silent hand-off; app absent → normal browser download.
 *
 * Bypass paths (download stays in the browser):
 *  - the extension toggle (popup) is off;
 *  - Alt was held when the download was triggered (opt-in "Alt 旁路" in the
 *    popup — needs the "read websites" permission, hence optional);
 *  - the URL is not http(s) (mailto:, data:, blob:, … handled by the browser);
 *  - the app does not answer (not installed / not running / port blocked).
 */

/** Must match `PORT_RANGE` in apps/desktop/src-tauri/src/handoff.rs. */
const BLITZDL_PORTS = Array.from({ length: 10 }, (_, i) => 39100 + i);
/** Alt must have been pressed within this window before the download. */
const ALT_WINDOW_MS = 2500;
const RECENT_LIMIT = 20;

const BLITZDL_HOST_ALLOW = new Set(["http:", "https:"]);

/** Whether the extension currently intercepts downloads. */
async function isEnabled() {
  const { enabled } = await chrome.storage.local.get("enabled");
  return enabled !== false; // default on
}

async function getLog() {
  const { log = [] } = await chrome.storage.local.get("log");
  return log;
}

async function pushLog(entry) {
  const log = await getLog();
  log.unshift(entry);
  await chrome.storage.local.set({ log: log.slice(0, RECENT_LIMIT) });
}

/**
 * Was Alt held for the click that started this download? The content script
 * (alt.js) stamps `altAt` on an Alt+click / Alt+Enter; we consume the stamp so
 * it cannot leak into the next download.
 */
async function altBypassActive() {
  const { altAt = 0 } = await chrome.storage.local.get("altAt");
  if (!altAt) return false;
  await chrome.storage.local.set({ altAt: 0 });
  return Date.now() - altAt <= ALT_WINDOW_MS;
}

/** One hand-off attempt against one port. 200 = the app took the URL. */
async function postAdd(port, url) {
  const ctrl = new AbortController();
  // Loopback connects or refuses immediately; this only guards a hung port.
  const timer = setTimeout(() => ctrl.abort(), 800);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/add`, {
      method: "POST",
      // text/plain keeps this a CORS "simple request" (no preflight).
      headers: { "Content-Type": "text/plain;charset=UTF-8" },
      body: JSON.stringify({ url }),
      signal: ctrl.signal,
      cache: "no-store",
    });
    return res.ok;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

/** Walk the port range; true as soon as the app accepts. */
async function askApp(url) {
  for (const port of BLITZDL_PORTS) {
    if (await postAdd(port, url)) return true;
  }
  return false;
}

chrome.downloads.onCreated.addListener(async (item) => {
  if (!(await isEnabled())) return;

  let url;
  try {
    url = new URL(item.url);
  } catch {
    return; // not a parsable URL — leave it to the browser
  }
  if (!BLITZDL_HOST_ALLOW.has(url.protocol)) return; // blob:/data:/chrome:…

  if (await altBypassActive()) {
    await pushLog({
      t: Date.now(),
      url: item.url,
      file: item.filename || "",
      mode: "alt",
    });
    return; // Alt means "this time, use the browser" — never touch it
  }

  const accepted = await askApp(item.url);
  if (!accepted) {
    // App not running (or not answering): the browser download was never
    // touched, so it simply proceeds. This is the fallback users asked for.
    await pushLog({
      t: Date.now(),
      url: item.url,
      file: item.filename || "",
      mode: "browser",
    });
    return;
  }

  // Re-check before cancelling: tiny files may already be done by now, and
  // cancelling/erasing a finished download would just lose the local copy.
  let live = null;
  try {
    [live] = await chrome.downloads.search({ id: item.id });
  } catch {
    /* treat as gone */
  }
  if (!live || live.state !== "in_progress") {
    await pushLog({
      t: Date.now(),
      url: item.url,
      file: item.filename || "",
      mode: "late",
    });
    return;
  }
  chrome.downloads.cancel(item.id).catch(() => {});
  chrome.downloads.erase({ id: item.id }).catch(() => {});
  await pushLog({
    t: Date.now(),
    url: item.url,
    file: item.filename || "",
    mode: "handed",
  });
});

/** Content script for the Alt bypass; registered on demand by the popup. */
const ALT_SCRIPT_ID = "blitzdl-alt";

async function ensureAltScript() {
  const { altBypass } = await chrome.storage.local.get("altBypass");
  if (!altBypass) return;
  try {
    const registered = await chrome.scripting.getRegisteredContentScripts({
      ids: [ALT_SCRIPT_ID],
    });
    if (registered.length > 0) return;
    const granted = await chrome.permissions.contains({
      origins: ["http://*/*", "https://*/*"],
    });
    if (!granted) return; // user revoked the permission in the browser
    await chrome.scripting.registerContentScripts([
      {
        id: ALT_SCRIPT_ID,
        matches: ["http://*/*", "https://*/*"],
        js: ["alt.js"],
        runAt: "document_start",
        allFrames: true,
      },
    ]);
  } catch (e) {
    console.warn("BlitzDL: alt bypass registration failed:", e);
  }
}

ensureAltScript().catch(() => {});

/** The popup asks for the log; the popup also drives the Alt toggle. */
chrome.runtime.onMessage.addListener((msg, _sender, send) => {
  if (msg?.type === "get-log") {
    getLog().then(send);
    return true; // async response
  }
});
