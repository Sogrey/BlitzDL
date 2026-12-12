<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { exit, relaunch } from "@tauri-apps/plugin-process";
import AddTaskPanel from "./components/AddTaskPanel.vue";
import TaskCard from "./components/TaskCard.vue";
import { useTasks } from "./composables/useTasks";
import { fmtBytes } from "./lib/format";
import { isRunning } from "./types";
import type { ResumableEntry } from "./types";

const { list, init, rescan, pause, resume, remove, setGlobalLimit, getGlobalLimit } = useTasks();

const showAdd = ref(false);
/** Pending deep-link URLs: one "new task" dialog each, served in order.
 * Closing (confirm or cancel) pops it and the next one opens. */
const addQueue = ref<string[]>([]);
const defaultDir = ref("");
const globalLimitRaw = ref<number | null>(null);
const resumables = ref<ResumableEntry[]>([]);
const showResumables = ref(false);
const scanning = ref(false);
const showExtGuide = ref(false);
const extPath = ref("");
const extCopied = ref(false);
const extInstalling = ref(false);
const extRemoving = ref(false);
const extResult = ref<{ ok: boolean; text: string } | null>(null);

/** Self-update state: the app checks the latest.json published with each
 * Release, verifies the minisign signature, then hands the installer to
 * the OS. Works without a Windows Authenticode certificate. */
const appVersion = ref("");
const updState = ref<"idle" | "checking" | "latest" | "available" | "downloading" | "error">("idle");
const updMsg = ref("");
const updCountdown = ref(0);
const updPct = ref(0);
let pendingUpdate: Update | null = null;

const LIMIT_OPTIONS: { label: string; value: number | null }[] = [
  { label: "不限速", value: null },
  { label: "1 MB/s", value: 1_000_000 },
  { label: "2 MB/s", value: 2_000_000 },
  { label: "5 MB/s", value: 5_000_000 },
  { label: "10 MB/s", value: 10_000_000 },
];

const runningCount = computed(
  () => list.value.filter((t) => isRunning(t.status)).length,
);
const doneCount = computed(
  () => list.value.filter((t) => t.status === "completed").length,
);

async function onGlobalLimit(value: number | null): Promise<void> {
  await setGlobalLimit(value);
  globalLimitRaw.value = await getGlobalLimit();
}

async function scanForResumables(): Promise<void> {
  scanning.value = true;
  showResumables.value = true;
  try {
    resumables.value = await invoke<ResumableEntry[]>("scan_resumables", {
      dir: defaultDir.value,
    });
  } finally {
    scanning.value = false;
  }
}

async function resumeOne(entry: ResumableEntry): Promise<void> {
  try {
    await invoke("resume_from_meta", { metaPath: entry.metaPath });
    resumables.value = resumables.value.filter((r) => r.metaPath !== entry.metaPath);
  } catch (e) {
    console.error("resume failed", e);
  }
}

async function resumeAll(): Promise<void> {
  for (const entry of [...resumables.value]) {
    await resumeOne(entry);
  }
}

async function copyExtPath(): Promise<void> {
  if (!extPath.value) return;
  try {
    await navigator.clipboard.writeText(extPath.value);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = extPath.value;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
  extCopied.value = true;
  setTimeout(() => (extCopied.value = false), 1500);
}

async function openExtFolder(): Promise<void> {
  if (!extPath.value) return;
  try {
    await invoke("open_in_file_manager", { path: extPath.value });
  } catch (e) {
    console.error("open folder failed", e);
  }
}

/** Admin one-click: force-install via HKLM browser policy (IDM-style).
 * One UAC prompt; the browser auto-enables the extension after restart. */
async function installExtAdmin(): Promise<void> {
  extInstalling.value = true;
  extResult.value = null;
  try {
    const browsers = await invoke<string[]>("install_browser_extension_admin");
    extResult.value = {
      ok: true,
      text: `已为 ${browsers.join(" / ")} 设置强制安装。重启浏览器后扩展自动启用，无需手动开启。${
        browsers.includes("Microsoft Edge")
          ? ""
          : "（Microsoft Edge 非企业域环境下仅允许商店扩展，请用下方引导式安装）"
      }`,
    };
  } catch (e) {
    extResult.value = { ok: false, text: String(e) };
  } finally {
    extInstalling.value = false;
  }
}

/** Remove the force-install policy (also elevated). */
async function removeExtAdmin(): Promise<void> {
  extRemoving.value = true;
  try {
    await invoke("remove_browser_extension_admin");
    extResult.value = { ok: true, text: "已移除强制安装策略。浏览器重启后扩展不再自动加载。" };
  } catch (e) {
    extResult.value = { ok: false, text: String(e) };
  } finally {
    extRemoving.value = false;
  }
}

/** Guided install: open the browser's extensions page and put the
 * extension path on the clipboard — the user only has to enable
 * developer mode and paste. (Fallback when admin install is declined.) */
async function guideInstall(): Promise<void> {
  extResult.value = null;
  try {
    if (extPath.value) {
      try {
        await navigator.clipboard.writeText(extPath.value);
      } catch {
        /* clipboard best-effort; the path is also shown below */
      }
    }
    await invoke("open_extensions_page");
    extResult.value = {
      ok: true,
      text: extPath.value
        ? "已打开扩展管理页，扩展路径已复制到剪贴板。接下来：① 开启「开发人员模式」；② 点「加载解压缩的扩展」，在弹窗顶部的路径栏粘贴（Ctrl+V）并回车。"
        : "已打开扩展管理页。未找到随包扩展目录，请先从 GitHub Release 下载 blitzdl-extension 压缩包并解压。",
    };
  } catch (e) {
    extResult.value = { ok: false, text: String(e) };
  }
}

let unlistenDeepLink: UnlistenFn | null = null;

/** Check for updates. `silent` is used for the startup auto-check: no
 * "checking…" flash, and nothing is shown when already up to date or when
 * the endpoint is unreachable — the banner only appears when an update
 * actually exists. Manual clicks always show full feedback. */
async function checkForUpdate(silent = false): Promise<void> {
  if (updState.value === "checking" || updState.value === "downloading") return;
  // A new check supersedes whatever banner (and countdown) is showing.
  cancelBannerCountdown();
  updState.value = "checking";
  if (!silent) updMsg.value = "正在检查更新…";
  try {
    const update = await check();
    if (!update) {
      updState.value = "idle";
      if (!silent) {
        updState.value = "latest";
        updMsg.value = `已是最新版本 v${appVersion.value}`;
        startBannerCountdown();
      }
      return;
    }
    pendingUpdate = update;
    updState.value = "available";
    updMsg.value = `发现新版本 v${update.version}（当前 v${appVersion.value}）`;
  } catch (e) {
    updState.value = "idle";
    if (!silent) {
      updState.value = "error";
      updMsg.value = `检查更新失败：${String(e)}`;
      startBannerCountdown();
    }
  }
}

async function installUpdate(): Promise<void> {
  if (!pendingUpdate) return;
  updState.value = "downloading";
  updMsg.value = "正在下载更新…";
  updPct.value = 0;
  let total = 0;
  let got = 0;
  try {
    await pendingUpdate.downloadAndInstall((ev) => {
      if (ev.event === "Started") {
        total = ev.data.contentLength ?? 0;
      } else if (ev.event === "Progress") {
        got += ev.data.chunkLength;
        if (total > 0) updPct.value = Math.min(100, Math.round((got / total) * 100));
        updMsg.value = `正在下载更新… ${updPct.value}%`;
      } else if (ev.event === "Finished") {
        updMsg.value = "下载完成，正在安装…";
      }
    });
    // Windows: the passive NSIS installer must be able to replace
    // blitzdl-desktop.exe, so this process has to go. Quitting here (instead
    // of relaunching) is what stops the "Error opening file for writing"
    // dialog; the installer starts the app again when it finishes.
    // macOS/Linux: the updater replaces the bundle and needs a restart.
    if (navigator.userAgent.includes("Windows")) {
      updState.value = "downloading";
      updMsg.value = "安装中，应用即将退出…";
      setTimeout(() => {
        void exit(0);
      }, 900);
    } else {
      updMsg.value = "安装完成，正在重启…";
      setTimeout(() => {
        void relaunch();
      }, 900);
    }
  } catch (e) {
    updState.value = "error";
    updMsg.value = `更新失败：${String(e)}`;
  }
}

function dismissUpdate(): void {
  cancelBannerCountdown();
  updState.value = "idle";
  updMsg.value = "";
}

/** Open the OS log folder (`app_log_dir`) in Explorer/Finder. */
async function openLogsDir(): Promise<void> {
  try {
    await invoke("open_logs_dir");
  } catch (e) {
    console.error("open logs dir failed:", e);
  }
}

/** "Already latest" / "check failed" is pure FYI — nobody wants it parked
 * above the task list forever. Show a 5s countdown then close it ourselves.
 * An available update (or anything the user does meanwhile) cancels it. */
const LATEST_BANNER_SECONDS = 5;
let bannerTimer: ReturnType<typeof setInterval> | null = null;

function cancelBannerCountdown(): void {
  if (bannerTimer !== null) {
    clearInterval(bannerTimer);
    bannerTimer = null;
  }
  updCountdown.value = 0;
}

function startBannerCountdown(): void {
  cancelBannerCountdown();
  updCountdown.value = LATEST_BANNER_SECONDS;
  bannerTimer = setInterval(() => {
    updCountdown.value -= 1;
    if (updCountdown.value <= 0) {
      bannerTimer && clearInterval(bannerTimer);
      bannerTimer = null;
      // State may have moved on (e.g. user clicked the version button again
      // mid-countdown and a new banner took over) — only clear if still ours.
      if ((updState.value === "latest" || updState.value === "error") && updMsg.value) {
        dismissUpdate();
      }
    }
  }, 1000);
}

function openAddWith(url: string): void {
  if (!url) return;
  addQueue.value.push(url);
  showAdd.value = true;
}

/** Panel reported closed (submitted, cancelled or Esc): pop and serve
 * the next queued link, if any. */
function onAddClose(): void {
  addQueue.value.shift();
  showAdd.value = addQueue.value.length > 0;
}

onMounted(async () => {
  await init();
  try {
    appVersion.value = await getVersion();
  } catch {
    appVersion.value = "";
  }
  // Startup auto-check: silent — the banner only shows when an update exists.
  // Delayed a bit so it never competes with task-list restore on cold start.
  setTimeout(() => {
    void checkForUpdate(true);
  }, 1500);
  try {
    defaultDir.value = await invoke<string>("default_download_dir");
  } catch {
    defaultDir.value = ".";
  }
  globalLimitRaw.value = await getGlobalLimit();
  // Bundled browser extension path for the install guide (may be absent in dev).
  try {
    extPath.value = (await invoke<string | null>("browser_extension_path")) ?? "";
  } catch {
    extPath.value = "";
  }
  // Cold start via blitzdl:// link: the URL was parked by the Rust side.
  try {
    openAddWith(await invoke<string | null>("take_deep_link") ?? "");
  } catch {
    /* ignore */
  }
  // Warm path: app was already running when the link came in.
  unlistenDeepLink = await listen<string>("deep-link-add", (e) => openAddWith(e.payload));
});

onUnmounted(() => {
  cancelBannerCountdown();
  unlistenDeepLink?.();
  unlistenDeepLink = null;
});
</script>

<template>
  <div class="app">
    <header class="topbar">
      <div class="brand">
        <svg class="logo" viewBox="0 0 24 24" width="22" height="22" aria-hidden="true">
          <path
            d="M13 2 4.5 13.5H11l-1.5 8.5L19.5 10.5H13z"
            fill="var(--accent)"
          />
        </svg>
        <span class="title">BlitzDL</span>
        <button class="ver-link" type="button" title="点击检查更新" @click="checkForUpdate()">
          {{ appVersion ? `v${appVersion}` : "版本" }}
        </button>
        <span class="tagline">多线程下载器</span>
      </div>

      <div class="top-right">
        <label class="limit">
          <span class="limit-label">全局限速</span>
          <select
            :value="globalLimitRaw"
            @change="onGlobalLimit(($event.target as HTMLSelectElement).value === '' ? null : Number(($event.target as HTMLSelectElement).value))"
          >
            <option
              v-for="opt in LIMIT_OPTIONS"
              :key="String(opt.value)"
              :value="opt.value ?? ''"
              :selected="globalLimitRaw === opt.value"
            >
              {{ opt.label }}
            </option>
          </select>
        </label>
        <button class="btn ghost small" type="button" title="安装 Chrome/Edge 接管下载的浏览器扩展" @click="showExtGuide = !showExtGuide">
          扩展
        </button>
        <button class="btn ghost small" type="button" title="在默认下载目录中查找未完成任务" @click="scanForResumables">
          恢复任务
        </button>
        <button class="btn primary" type="button" @click="showAdd = true">
          ＋ 新建下载
        </button>
      </div>
    </header>

    <div v-if="updMsg" class="updbar" :class="`upd-${updState}`">
      <span class="upd-text">{{ updMsg
        }}<span v-if="updCountdown > 0" class="upd-count">（{{ updCountdown }} 秒后自动关闭）</span></span>
      <button v-if="updState === 'available'" class="btn primary small" type="button" @click="installUpdate">
        下载并安装
      </button>
      <button
        v-if="updState !== 'checking' && updState !== 'downloading'"
        class="btn ghost small"
        type="button"
        @click="dismissUpdate"
      >
        关闭
      </button>
    </div>

    <main class="content">
      <!-- AddTaskPanel renders as a modal (Teleport) when open.
           `key` remounts it per queued link, so each deep link gets a fresh
           pre-filled dialog after the previous one closed. -->
      <AddTaskPanel
        v-if="showAdd && addQueue.length"
        :key="addQueue[0]"
        :default-dir="defaultDir"
        :initial-url="addQueue[0]"
        :queue-label="addQueue.length > 1 ? `（还剩 ${addQueue.length - 1} 个待确认）` : ''"
        @close="onAddClose"
        @added="rescan"
      />

      <div v-if="showExtGuide" class="panel ext-panel">
        <div class="resumables-head">
          <span>浏览器接管 — 安装 Chrome / Edge 扩展</span>
          <button class="btn ghost small" @click="showExtGuide = false">关闭</button>
        </div>

        <!-- Admin one-click: force-install via HKLM policy -->
        <div class="ext-oneclick">
          <button class="btn primary" :disabled="extInstalling" @click="installExtAdmin">
            {{ extInstalling ? "正在安装（请确认 UAC）…" : "一键安装到浏览器" }}
          </button>
          <span class="ext-oneclick-hint">需一次管理员确认；Chrome 重启后自动启用；Edge 非域环境用引导式</span>
        </div>
        <p v-if="extResult" class="hint" :class="extResult.ok ? 'ext-ok' : 'ext-err'">{{ extResult.text }}</p>

        <div class="ext-alt-row">
          <button class="btn ghost small" :disabled="extInstalling" @click="guideInstall">引导式安装（无需管理员）</button>
          <button class="btn ghost small" :disabled="extRemoving" @click="removeExtAdmin">移除浏览器集成</button>
        </div>

        <details class="ext-manual">
          <summary>手动加载（开发者模式，备用方案）</summary>
          <ol class="ext-steps">
            <li>浏览器打开 <code>edge://extensions</code>（Chrome 为 <code>chrome://extensions</code>）</li>
            <li>开启「开发人员模式」</li>
            <li>点击「加载解压缩的扩展」，选择下面这个目录</li>
          </ol>
          <div class="ext-path">
            <code class="ext-path-text" :title="extPath">{{ extPath || "（未找到随包扩展：请从仓库 apps/extension 目录加载）" }}</code>
            <template v-if="extPath">
              <button class="btn ghost small" @click="copyExtPath">{{ extCopied ? "已复制" : "复制路径" }}</button>
              <button class="btn ghost small" @click="openExtFolder">打开文件夹</button>
            </template>
          </div>
        </details>

        <p class="hint">启用后，网页点击下载会自动唤起 BlitzDL 并预填任务（首次需在浏览器确认弹窗点「打开」）。按住 Alt 点击下载可临时留在浏览器。</p>
      </div>

      <div v-if="showResumables" class="resumables panel">
        <div class="resumables-head">
          <span>在 {{ defaultDir }} 发现 {{ resumables.length }} 个未完成任务</span>
          <div>
            <button v-if="resumables.length" class="btn ghost small" @click="resumeAll">全部恢复</button>
            <button class="btn ghost small" @click="showResumables = false">关闭</button>
          </div>
        </div>
        <div v-if="scanning" class="hint">扫描中…</div>
        <div v-else-if="!resumables.length" class="hint">没有发现可恢复的下载记录</div>
        <div v-for="r in resumables" :key="r.metaPath" class="resumable-row">
          <span class="r-name" :title="r.url">{{ r.filename }}</span>
          <span class="r-meta">{{ fmtBytes(r.downloaded) }} / {{ fmtBytes(r.total) }}</span>
          <button class="btn primary small" @click="resumeOne(r)">恢复</button>
        </div>
      </div>

      <div v-if="list.length" class="list">
        <TaskCard
          v-for="t in list"
          :key="t.id"
          :task="t"
          @pause="pause"
          @resume="resume"
          @remove="(id, del) => remove(id, del)"
        />
      </div>

      <div v-else class="empty">
        <svg viewBox="0 0 24 24" width="56" height="56" aria-hidden="true">
          <path
            d="M13 2 4.5 13.5H11l-1.5 8.5L19.5 10.5H13z"
            fill="none"
            stroke="var(--text-faint)"
            stroke-width="1.2"
          />
        </svg>
        <p class="empty-title">还没有下载任务</p>
        <p class="empty-hint">点击右上角「新建下载」，把链接粘进来就行</p>
        <p class="empty-hint dim">支持多线程分块 · 断点续传 · 限速 · SHA256/MD5 校验 · 代理</p>
      </div>
    </main>

    <footer class="statusbar">
      <span>共 {{ list.length }} 项</span>
      <span>下载中 {{ runningCount }}</span>
      <span>已完成 {{ doneCount }}</span>
      <span class="grow" />
      <button class="logs-btn" type="button" title="打开日志目录" @click="openLogsDir">
        <svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true">
          <path
            d="M6 2h8l4 4v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm8 0v4h4M8 12h8M8 16h5"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
        <span>日志</span>
      </button>
      <span class="dim">默认保存：{{ defaultDir || "…" }}</span>
    </footer>
  </div>
</template>

<style scoped>
.app {
  height: 100%;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border);
  border-radius: 12px;
  overflow: hidden;
  background: var(--bg);
}

.topbar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 10px 14px;
  border-bottom: 1px solid var(--border);
  background: var(--panel);
  -webkit-user-select: none;
  user-select: none;
}

.brand {
  display: flex;
  align-items: center;
  gap: 9px;
}

.brand .title {
  font-size: 15px;
  font-weight: 700;
  letter-spacing: 0.2px;
}

.brand .tagline {
  color: var(--text-faint);
  font-size: 12px;
}

/* Version lives next to the product name; clicking it checks for updates. */
.ver-link {
  background: none;
  border: none;
  padding: 1px 3px;
  margin: 0 -6px 0 -4px;
  border-radius: 4px;
  color: var(--text-faint);
  font-size: 11.5px;
  font-variant-numeric: tabular-nums;
  line-height: 1;
  cursor: pointer;
}

.ver-link:hover {
  color: var(--text-dim);
  text-decoration: underline;
}

.top-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

.updbar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 7px 14px;
  font-size: 12.5px;
  color: var(--text-dim);
  background: var(--panel);
  border-bottom: 1px solid var(--border);
}

.upd-text {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.upd-count {
  color: var(--text-faint);
  margin-left: 4px;
}

.upd-available {
  color: var(--accent);
}

.upd-latest {
  color: var(--text-faint);
}

.upd-error {
  color: #f87171;
}

.limit {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--text-dim);
  font-size: 12px;
}

.limit select {
  padding: 5px 8px;
  font-size: 12px;
}

.content {
  flex: 1;
  overflow-y: auto;
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.panel {
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 12px 14px;
}

.resumables-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-bottom: 8px;
  color: var(--text-dim);
  font-size: 12.5px;
}

.ext-oneclick {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 8px;
}

.ext-oneclick-hint {
  color: var(--text-faint);
  font-size: 12px;
}

.ext-alt-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}

.ext-ok {
  color: var(--accent, #4ade80);
}

.ext-err {
  color: #f87171;
}

.ext-manual {
  margin: 4px 0 8px;
  color: var(--text-dim);
  font-size: 12.5px;
}

.ext-manual summary {
  cursor: pointer;
  color: var(--text-faint);
  margin-bottom: 6px;
}

.ext-steps {
  margin: 0 0 10px;
  padding-left: 20px;
  color: var(--text-dim);
  font-size: 12.5px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.ext-steps code,
.ext-path code {
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 4px;
  padding: 1px 5px;
  font-size: 12px;
}

.ext-path {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}

.ext-path-text {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.resumables-head > div {
  display: flex;
  gap: 6px;
}

.resumable-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 6px 0;
  font-size: 12.5px;
  border-top: 1px solid var(--border);
}

.resumable-row:first-of-type {
  border-top: none;
}

.r-name {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.r-meta {
  color: var(--text-dim);
  font-variant-numeric: tabular-nums;
}

.hint {
  color: var(--text-faint);
  font-size: 12.5px;
  padding: 4px 0;
}

.empty {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  color: var(--text-faint);
}

.empty-title {
  color: var(--text-dim);
  font-size: 14px;
  margin-top: 8px;
}

.empty-hint {
  font-size: 12px;
}

.empty-hint.dim {
  opacity: 0.7;
}

.statusbar {
  display: flex;
  gap: 16px;
  align-items: center;
  padding: 6px 14px;
  border-top: 1px solid var(--border);
  background: var(--panel);
  font-size: 11.5px;
  color: var(--text-dim);
  font-variant-numeric: tabular-nums;
  -webkit-user-select: none;
  user-select: none;
}

/* Discreet "open logs" entry: icon + label, inherits the dim footer look. */
.logs-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-right: -8px;
  padding: 1px 5px;
  border: none;
  border-radius: 4px;
  background: none;
  color: var(--text-faint);
  font-size: 11.5px;
  font-variant-numeric: tabular-nums;
  cursor: pointer;
}

.logs-btn:hover {
  color: var(--text-dim);
  background: var(--border);
}

.grow {
  flex: 1;
}

.dim {
  color: var(--text-faint);
}
</style>
