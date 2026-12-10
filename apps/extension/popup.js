/** Popup: toggle + recent captured downloads. */

const $enabled = document.getElementById("enabled");
const $log = document.getElementById("log");
const $clear = document.getElementById("clear");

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
    const state = document.createElement("span");
    state.className = "state" + (e.handed ? "" : " fail");
    state.textContent = e.handed ? "已发送到 BlitzDL" : "唤起失败（未安装？）";
    meta.append(time, state);
    row.append(name, meta);
    $log.append(row);
  }
}

async function init() {
  const { enabled } = await chrome.storage.local.get("enabled");
  $enabled.checked = enabled !== false;
  const { log = [] } = await chrome.storage.local.get("log");
  render(log);
}

$enabled.addEventListener("change", async () => {
  await chrome.storage.local.set({ enabled: $enabled.checked });
});

$clear.addEventListener("click", async () => {
  await chrome.storage.local.set({ log: [] });
  render([]);
});

init();
