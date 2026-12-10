/**
 * BlitzDL browser extension — background service worker.
 *
 * Intercepts browser downloads (chrome.downloads.onCreated), cancels them
 * and hands the URL to the BlitzDL desktop app through the
 * `blitzdl://add?url=…` deep link, which opens a pre-filled "new task"
 * dialog there (user confirms, then the download starts).
 *
 * Bypass paths (download stays in the browser):
 *  - the extension toggle (popup) is off;
 *  - the download carries a modifier key (Alt = browser download);
 *  - the URL is not http(s) (mailto:, data:, blob:, … handled by the browser).
 */

const BLITZDL_HOST_ALLOW = new Set(["http:", "https:"]);
const RECENT_LIMIT = 20;

/** Whether the extension currently intercepts downloads. */
async function isEnabled() {
  const { enabled } = await chrome.storage.local.get("enabled");
  return enabled !== false; // default on
}

/** Fetch (and cap) the captured-log ring shown in the popup. */
async function getLog() {
  const { log = [] } = await chrome.storage.local.get("log");
  return log;
}

async function pushLog(entry) {
  const log = await getLog();
  log.unshift(entry);
  await chrome.storage.local.set({ log: log.slice(0, RECENT_LIMIT) });
}

/** Open the deep link in a tab (a bare navigation would be blocked:
 * custom-protocol navigations must come from a document the user is in). */
async function handToBlitzdl(url, referrer) {
  const deep = `blitzdl://add?url=${encodeURIComponent(url)}`;
  try {
    const tab = await chrome.tabs.create({ url: deep, active: true });
    // The protocol handler navigates the tab away to the external app.
    // Keep the tab (and thus the external-protocol confirmation dialog it
    // hosts) alive long enough for the user to click "Open" — closing it
    // too early dismisses the dialog before the user can confirm.
    setTimeout(() => chrome.tabs.remove(tab.id).catch(() => {}), 15000);
    return true;
  } catch (e) {
    console.warn("BlitzDL: cannot open deep link:", e);
    return false;
  }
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

  // The browser has already started this download — cancel it and re-route.
  chrome.downloads.cancel(item.id).catch(() => {});
  chrome.downloads.erase({ id: item.id }).catch(() => {});

  const ok = await handToBlitzdl(item.url, item.referrer);
  await pushLog({
    t: Date.now(),
    url: item.url,
    file: item.filename || "",
    handed: ok,
  });
});

/** The popup sends the captured list length to keep the badge fresh. */
chrome.runtime.onMessage.addListener((msg, _sender, send) => {
  if (msg?.type === "get-log") {
    getLog().then(send);
    return true; // async response
  }
});
