/** Popup: toggle + Alt bypass + recent captured downloads. */

const $enabled = document.getElementById("enabled");
const $alt = document.getElementById("alt");
const $altNote = document.getElementById("alt-note");
const $log = document.getElementById("log");
const $clear = document.getElementById("clear");

/** Keep in sync with background.js. */
const ALT_SCRIPT_ID = "blitzdl-alt";
const ALT_ORIGINS = ["http://*/*", "https://*/*"];

function fmtTime(t) {
  const d = new Date(t);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

function fileNameOf(entry) {
  if (entry.file) {
    // e.g. "C:\Users\...\file.zip" — keep the basename.
    return entry.file.split(/[\\/]/).pop();
  }
  try {
    const u = new URL(entry.url);
    const last = u.pathname.split("/").filter(Boolean).pop();
    return decodeURIComponent(last || u.hostname);
  } catch {
    return entry.url;
  }
}

/** One line per outcome — the point of the log is showing whether the browser
 *  kept the download. */
function stateOf(entry) {
  switch (entry.mode) {
    case "handed":
      return { text: "已交给 BlitzDL", fail: false };
    case "browser":
      return { text: "BlitzDL 未运行，浏览器下载", fail: false };
    case "alt":
      return { text: "Alt 旁路，浏览器下载", fail: false };
    case "late":
      return { text: "文件已下完，未接管", fail: false };
    default:
      // Entries written by <=0.3.18 only had `handed`.
      return entry.handed
        ? { text: "已发送到 BlitzDL", fail: false }
        : { text: "唤起失败（未安装？）", fail: true };
  }
}

function render(entries) {
  $log.innerHTML = "";
  if (!entries || entries.length === 0) {
    $log.innerHTML = '<div class="empty">还没有接管记录</div>';
    return;
  }
  for (const e of entries) {
    const row = document.createElement("div");
    row.className = "row";
    const name = document.createElement("div");
    name.className = "name";
    name.title = e.url;
    name.textContent = fileNameOf(e);
    const meta = document.createElement("div");
    meta.className = "meta";
    const time = document.createElement("span");
    time.textContent = fmtTime(e.t);
    const state = stateOf(e);
    const badge = document.createElement("span");
    badge.className = "state" + (state.fail ? " fail" : "");
    badge.textContent = state.text;
    meta.append(time, badge);
    row.append(name, meta);
    $log.append(row);
  }
}

function setAltNote(text) {
  $altNote.textContent = text || "";
}

async function syncAltState() {
  const { altBypass } = await chrome.storage.local.get("altBypass");
  $alt.checked = !!altBypass;
  if (!altBypass) {
    setAltNote("需授权「读取网页」才能识别 Alt（可选）");
    return;
  }
  const granted = await chrome.permissions.contains({ origins: ALT_ORIGINS });
  if (!granted) {
    // Permission revoked in the browser's settings — reflect reality.
    $alt.checked = false;
    await chrome.storage.local.set({ altBypass: false });
    setAltNote("浏览器已收回「读取网页」权限，Alt 旁路已关闭");
    return;
  }
  setAltNote("已开启：按住 Alt 点击的下载不进 BlitzDL");
}

async function enableAlt(on) {
  if (!on) {
    await chrome.scripting
      .unregisterContentScripts({ ids: [ALT_SCRIPT_ID] })
      .catch(() => {});
    await chrome.storage.local.set({ altBypass: false });
    setAltNote("需授权「读取网页」才能识别 Alt（可选）");
    return;
  }

  const granted = await chrome.permissions.contains({ origins: ALT_ORIGINS });
  if (!granted) {
    // Must run inside the checkbox `change` gesture.
    const ok = await chrome.permissions.request({ origins: ALT_ORIGINS });
    if (!ok) {
      $alt.checked = false;
      setAltNote("未授权，Alt 旁路保持关闭");
      return;
    }
  }
  try {
    await chrome.scripting.registerContentScripts([
      {
        id: ALT_SCRIPT_ID,
        matches: ALT_ORIGINS,
        js: ["alt.js"],
        runAt: "document_start",
        allFrames: true,
      },
    ]);
  } catch (e) {
    // Already registered (id conflict) is fine; anything else: just report.
    console.warn("BlitzDL: register alt script failed:", e);
  }
  await chrome.storage.local.set({ altBypass: true });
  setAltNote("已开启：按住 Alt 点击的下载不进 BlitzDL");
}

async function init() {
  const { enabled } = await chrome.storage.local.get("enabled");
  $enabled.checked = enabled !== false;
  const { log = [] } = await chrome.storage.local.get("log");
  render(log);
  await syncAltState();
}

$enabled.addEventListener("change", async () => {
  await chrome.storage.local.set({ enabled: $enabled.checked });
});

$alt.addEventListener("change", async () => {
  await enableAlt($alt.checked);
});

$clear.addEventListener("click", async () => {
  await chrome.storage.local.set({ log: [] });
  render([]);
});

init();
