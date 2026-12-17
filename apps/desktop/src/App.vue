<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import AddTaskPanel from "./components/AddTaskPanel.vue";
import RelinkDialog from "./components/RelinkDialog.vue";
import TaskCard from "./components/TaskCard.vue";
import { useTasks } from "./composables/useTasks";
import { useUpdater } from "./composables/useUpdater";
import { otherLocale, persistLocale } from "./i18n";
import { fmtBytes } from "./lib/format";
import { isRunning } from "./types";
import type { ResumableEntry, TaskInfo } from "./types";

const { t, locale } = useI18n();

const {
  tasks,
  list,
  init,
  rescan,
  pause,
  resume,
  remove,
  redownload,
  defaultPreserveMtime,
  setDefaultPreserveMtime,
  setGlobalLimit,
  getGlobalLimit,
  openFile,
  showInFolder,
  moveTaskFile,
  taskFileExists,
} = useTasks();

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
/** 换源续传 target: the paused/failed task being switched to a mirror URL. */
const relinkTarget = ref<TaskInfo | null>(null);
/** Global default for "preserve server mtime" (per-task choice wins). */
const globalPreserveMtime = ref(false);

/** Self-update state: the app checks the latest.json published with each
 * Release, verifies the minisign signature, then hands the installer to the
 * OS. Works without a Windows Authenticode certificate. */
const appVersion = ref("");
const {
  updState,
  updMsg,
  updCountdown,
  checkForUpdate,
  installUpdate,
  retryUpdate,
  openReleasesPage,
  dismissUpdate,
  destroy: destroyUpdater,
} = useUpdater(appVersion, t);

/** "No limit" is localized, so the option list is rebuilt per render. */
const limitOptions = computed<{ label: string; value: number | null }[]>(() => [
  { label: t("app.noLimit"), value: null },
  { label: "1 MB/s", value: 1_000_000 },
  { label: "2 MB/s", value: 2_000_000 },
  { label: "5 MB/s", value: 5_000_000 },
  { label: "10 MB/s", value: 10_000_000 },
]);

/** One-click language toggle. Sets this component's own composer (which
 * IS the global one in the app — app.use(i18n)) and persists the choice,
 * so injected test instances switch just as independently. */
function toggleLanguage(): void {
  const next = otherLocale(locale.value);
  locale.value = next;
  persistLocale(next);
}

const runningCount = computed(
  () => list.value.filter((t) => isRunning(t.status)).length,
);
const doneCount = computed(
  () => list.value.filter((t) => t.status === "completed").length,
);

// ---- completed-task file actions ----------------------------------------

/** Tasks whose output file is gone (moved/deleted externally). Their
 * open / show-in-folder / save-as actions render disabled. */
const missingFiles = ref(new Set<number>());
/** ids probed as "file exists" — a stable answer, never re-probed. */
const fileProbed = new Set<number>();

async function probeMissingFiles(): Promise<void> {
  for (const task of list.value) {
    if (task.status !== "completed") continue;
    // Re-probe ids that are currently marked missing: a redownload (or an
    // external restore) may have brought the file back. Only a confirmed
    // "exists" is a stable answer worth caching for the session.
    if (fileProbed.has(task.id) && !missingFiles.value.has(task.id)) continue;
    try {
      const exists = await taskFileExists(task.id);
      fileProbed.add(task.id);
      if (exists === false && !missingFiles.value.has(task.id)) {
        missingFiles.value = new Set(missingFiles.value).add(task.id);
      } else if (exists === true && missingFiles.value.has(task.id)) {
        const next = new Set(missingFiles.value);
        next.delete(task.id);
        missingFiles.value = next;
      }
    } catch {
      // probe is best-effort; a failed check just leaves actions enabled
    }
  }
}

// Probe as soon as a task reaches "completed" (or when a completed list is
// restored on startup), and again on every status transition — keying on
// id:status pairs means a redownload's return to "completed" re-probes even
// if Vue coalesces intermediate renders. Re-keying keeps this cheap.
watch(
  () => list.value.map((t) => `${t.id}:${t.status}`).join(","),
  () => void probeMissingFiles(),
  { immediate: true },
);

/** Transient error banner for task-file actions (open / reveal / move). */
const opError = ref("");
let opErrorTimer: number | undefined;
function actionFailed(e: unknown): void {
  opError.value = String(e);
  window.clearTimeout(opErrorTimer);
  opErrorTimer = window.setTimeout(() => (opError.value = ""), 5000);
}

function findTask(id: number) {
  return tasks.value.get(id);
}

async function openTaskFile(id: number): Promise<void> {
  const task = findTask(id);
  if (!task) return;
  try {
    await openFile(task.output);
  } catch (e) {
    actionFailed(e);
  }
}

async function showTaskInFolder(id: number): Promise<void> {
  const task = findTask(id);
  if (!task) return;
  try {
    await showInFolder(task.output);
  } catch (e) {
    actionFailed(e);
  }
}

/** "Save as": pick a directory, MOVE the file there (not a copy) and let the
 * backend rewrite the task's persisted path so open/reveal keep working. */
async function saveTaskAs(id: number): Promise<void> {
  const task = findTask(id);
  if (!task) return;
  let destDir: string | null = null;
  try {
    destDir = await openDialog({ directory: true, title: t("app.saveAsTitle") });
  } catch {
    return; // dialog unavailable (tests / headless) — treat as cancel
  }
  if (!destDir) return;
  try {
    await moveTaskFile(id, destDir);
  } catch (e) {
    actionFailed(e);
  }
}

async function onGlobalLimit(value: number | null): Promise<void> {
  await setGlobalLimit(value);
  globalLimitRaw.value = await getGlobalLimit();
}

/** Global default for "preserve server mtime"; per-task choices override. */
async function onGlobalPreserveMtime(on: boolean): Promise<void> {
  globalPreserveMtime.value = on;
  try {
    await setDefaultPreserveMtime(on);
  } catch (e) {
    opError.value = String(e);
  }
}

function openRelink(id: number): void {
  const task = findTask(id);
  if (task) relinkTarget.value = task;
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
      text:
        t("app.extensionPanel.adminOk", { browsers: browsers.join(" / ") }) +
        (browsers.includes("Microsoft Edge")
          ? ""
          : t("app.extensionPanel.adminEdgeNote")),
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
    extResult.value = { ok: true, text: t("app.extensionPanel.removed") };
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
        ? t("app.extensionPanel.guidedOkWithPath")
        : t("app.extensionPanel.guidedOkNoPath"),
    };
  } catch (e) {
    extResult.value = { ok: false, text: String(e) };
  }
}

let unlistenDeepLink: UnlistenFn | null = null;

/** Open the OS log folder (`app_log_dir`) in Explorer/Finder. */
async function openLogsDir(): Promise<void> {
  try {
    await invoke("open_logs_dir");
  } catch (e) {
    console.error("open logs dir failed:", e);
  }
}

function openAddWith(url: string): void {
  if (!url) return;
  addQueue.value.push(url);
  showAdd.value = true;
}

/** Manual "new download": push an empty-string sentinel into the queue so
 * the same dialog machinery serves it. Deep-link URLs are never empty
 * (openAddWith guards `!url`), so the two entry points cannot collide.
 * Regression: the panel used to render only when the queue was non-empty,
 * which made this button a no-op since v0.3.0 (踩坑 #20). */
function openAdd(): void {
  addQueue.value.push("");
  showAdd.value = true;
}

/** Scroll the task list to one card and flash it — used after the
 * duplicate-URL confirm bar sends the user to an existing task. */
function locateTask(id: number): void {
  // Wait one frame so the closing modal cannot clip the scroll.
  requestAnimationFrame(() => {
    const el = document.querySelector<HTMLElement>(`[data-task-id="${id}"]`);
    if (!el) return;
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    el.classList.add("flash");
    window.setTimeout(() => el.classList.remove("flash"), 1900);
  });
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
  try {
    globalPreserveMtime.value = await defaultPreserveMtime();
  } catch {
    globalPreserveMtime.value = false;
  }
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
  destroyUpdater();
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
        <button
          class="ver-link"
          type="button"
          :title="t('app.checkUpdateTitle')"
          @click="checkForUpdate()"
        >
          {{ appVersion ? `v${appVersion}` : t("app.versionFallback") }}
        </button>
        <span class="tagline">{{ t("app.tagline") }}</span>
      </div>

      <div class="top-right">
        <label class="limit">
          <span class="limit-label">{{ t("app.globalLimit") }}</span>
          <select
            :value="globalLimitRaw"
            @change="onGlobalLimit(($event.target as HTMLSelectElement).value === '' ? null : Number(($event.target as HTMLSelectElement).value))"
          >
            <option
              v-for="opt in limitOptions"
              :key="String(opt.value)"
              :value="opt.value ?? ''"
              :selected="globalLimitRaw === opt.value"
            >
              {{ opt.label }}
            </option>
          </select>
        </label>
        <label class="limit" :title="t('app.preserveMtimeTitle')">
          <span class="limit-label">{{ t("app.preserveMtime") }}</span>
          <select
            :value="globalPreserveMtime"
            @change="onGlobalPreserveMtime(($event.target as HTMLSelectElement).value === 'true')"
          >
            <option :value="false" :selected="!globalPreserveMtime">
              {{ t("app.preserveMtimeOff") }}
            </option>
            <option :value="true" :selected="globalPreserveMtime">
              {{ t("app.preserveMtimeOn") }}
            </option>
          </select>
        </label>
        <button class="btn ghost small lang-btn" type="button" :title="t('app.language.switch')" @click="toggleLanguage">
          <svg viewBox="0 0 24 24" width="13" height="13" aria-hidden="true">
            <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="2" />
            <path
              d="M3 12h18M12 3c2.4 2.6 2.4 15.4 0 18-2.4-2.6-2.4-15.4 0-18z"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
            />
          </svg>
          {{ t("app.language.short") }}
        </button>
        <button class="btn ghost small" type="button" :title="t('app.extensionTitle')" @click="showExtGuide = !showExtGuide">
          {{ t("app.extension") }}
        </button>
        <button class="btn ghost small" type="button" :title="t('app.resumablesTitle')" @click="scanForResumables">
          {{ t("app.resumables") }}
        </button>
        <button class="btn primary" type="button" @click="openAdd()">
          {{ t("app.newDownload") }}
        </button>
      </div>
    </header>

    <div v-if="updMsg" class="updbar" :class="`upd-${updState}`">
      <span class="upd-text">{{ updMsg
        }}<span v-if="updCountdown > 0" class="upd-count">{{ t("app.update.countdown", { seconds: updCountdown }) }}</span></span>
      <button v-if="updState === 'available'" class="btn primary small" type="button" @click="installUpdate">
        {{ t("app.update.install") }}
      </button>
      <!-- Failure is actionable, not a notification: retry the same step, or
           fall back to the release page when no download URL is reachable. -->
      <button v-if="updState === 'error'" class="btn primary small" type="button" @click="retryUpdate">
        {{ t("app.update.retry") }}
      </button>
      <button v-if="updState === 'error'" class="btn ghost small" type="button" @click="openReleasesPage">
        {{ t("app.update.manual") }}
      </button>
      <button
        v-if="updState !== 'checking' && updState !== 'downloading'"
        class="btn ghost small"
        type="button"
        @click="dismissUpdate"
      >
        {{ t("app.update.close") }}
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
        :queue-label="addQueue.length > 1 ? t('addTask.queue', { count: addQueue.length - 1 }) : ''"
        @close="onAddClose"
        @added="rescan"
        @locate="locateTask"
        :global-preserve-mtime="globalPreserveMtime"
      />

      <!-- 换源续传：paused/failed 任务切换到同一文件的镜像地址 -->
      <RelinkDialog
        v-if="relinkTarget"
        :key="relinkTarget.id"
        :task="relinkTarget"
        @close="relinkTarget = null"
        @done="() => (relinkTarget = null)"
      />

      <div v-if="showExtGuide" class="panel ext-panel">
        <div class="resumables-head">
          <span>{{ t("app.extensionPanel.title") }}</span>
          <button class="btn ghost small" @click="showExtGuide = false">{{ t("app.extensionPanel.close") }}</button>
        </div>

        <!-- Admin one-click: force-install via HKLM policy -->
        <div class="ext-oneclick">
          <button class="btn primary" :disabled="extInstalling" @click="installExtAdmin">
            {{ extInstalling ? t("app.extensionPanel.oneClickBusy") : t("app.extensionPanel.oneClick") }}
          </button>
          <span class="ext-oneclick-hint">{{ t("app.extensionPanel.oneClickHint") }}</span>
        </div>
        <p v-if="extResult" class="hint" :class="extResult.ok ? 'ext-ok' : 'ext-err'">{{ extResult.text }}</p>

        <div class="ext-alt-row">
          <button class="btn ghost small" :disabled="extInstalling" @click="guideInstall">{{ t("app.extensionPanel.guided") }}</button>
          <button class="btn ghost small" :disabled="extRemoving" @click="removeExtAdmin">{{ t("app.extensionPanel.remove") }}</button>
        </div>

        <details class="ext-manual">
          <summary>{{ t("app.extensionPanel.manualSummary") }}</summary>
          <ol class="ext-steps">
            <li>
              {{ t("app.extensionPanel.step1a") }}<code>edge://extensions</code>{{ t("app.extensionPanel.step1b") }}<code>chrome://extensions</code>{{ t("app.extensionPanel.step1c") }}
            </li>
            <li>{{ t("app.extensionPanel.step2") }}</li>
            <li>{{ t("app.extensionPanel.step3") }}</li>
          </ol>
          <div class="ext-path">
            <code class="ext-path-text" :title="extPath">{{ extPath || t("app.extensionPanel.pathMissing") }}</code>
            <template v-if="extPath">
              <button class="btn ghost small" @click="copyExtPath">{{ extCopied ? t("app.extensionPanel.copied") : t("app.extensionPanel.copyPath") }}</button>
              <button class="btn ghost small" @click="openExtFolder">{{ t("app.extensionPanel.openFolder") }}</button>
            </template>
          </div>
        </details>

        <p class="hint">{{ t("app.extensionPanel.hint") }}</p>
      </div>

      <div v-if="showResumables" class="resumables panel">
        <div class="resumables-head">
          <span>{{ t("app.resumablePanel.found", { dir: defaultDir, count: resumables.length }) }}</span>
          <div>
            <button v-if="resumables.length" class="btn ghost small" @click="resumeAll">{{ t("app.resumablePanel.all") }}</button>
            <button class="btn ghost small" @click="showResumables = false">{{ t("app.resumablePanel.close") }}</button>
          </div>
        </div>
        <div v-if="scanning" class="hint">{{ t("app.resumablePanel.scanning") }}</div>
        <div v-else-if="!resumables.length" class="hint">{{ t("app.resumablePanel.none") }}</div>
        <div v-for="r in resumables" :key="r.metaPath" class="resumable-row">
          <span class="r-name" :title="r.url">{{ r.filename }}</span>
          <span class="r-meta">{{ fmtBytes(r.downloaded) }} / {{ fmtBytes(r.total) }}</span>
          <button class="btn primary small" @click="resumeOne(r)">{{ t("app.resumablePanel.one") }}</button>
        </div>
      </div>

      <div v-if="list.length" class="list">
        <TaskCard
          v-for="t in list"
          :key="t.id"
          :task="t"
          :file-missing="missingFiles.has(t.id)"
          @pause="pause"
          @resume="resume"
          @remove="(id, del) => remove(id, del)"
          @redownload="redownload"
        @relink="openRelink"
          @open-file="openTaskFile"
          @show-in-folder="showTaskInFolder"
          @save-as="saveTaskAs"
        />
      </div>

      <!-- transient banner for failed file actions (open/reveal/move) -->
      <div v-if="opError" class="op-error" role="alert">
        ⚠ {{ t("app.opFailed", { error: opError }) }}
      </div>

      <!-- Empty state. NOT `v-else`: the preceding sibling is the opError
           banner (v-if="opError"), so `v-else` would have meant "no error"
           and shown the placeholder even when tasks exist (踩坑 #21). -->
      <div v-if="!list.length" class="empty">
        <svg viewBox="0 0 24 24" width="56" height="56" aria-hidden="true">
          <path
            d="M13 2 4.5 13.5H11l-1.5 8.5L19.5 10.5H13z"
            fill="none"
            stroke="var(--text-faint)"
            stroke-width="1.2"
          />
        </svg>
        <p class="empty-title">{{ t("app.empty.title") }}</p>
        <p class="empty-hint">{{ t("app.empty.hint") }}</p>
        <p class="empty-hint dim">{{ t("app.empty.features") }}</p>
      </div>
    </main>

    <footer class="statusbar">
      <span>{{ t("app.statusbar.total", { count: list.length }) }}</span>
      <span>{{ t("app.statusbar.running", { count: runningCount }) }}</span>
      <span>{{ t("app.statusbar.done", { count: doneCount }) }}</span>
      <span class="grow" />
      <button class="logs-btn" type="button" :title="t('app.statusbar.logsTitle')" @click="openLogsDir">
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
        <span>{{ t("app.statusbar.logs") }}</span>
      </button>
      <span class="dim">{{ t("app.statusbar.defaultDir", { dir: defaultDir || "…" }) }}</span>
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

/* Globe + locale short code, sized like the other top-bar text buttons. */
.lang-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.lang-btn svg {
  flex-shrink: 0;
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

.op-error {
  position: fixed;
  left: 50%;
  bottom: 54px;
  transform: translateX(-50%);
  max-width: 70vw;
  padding: 8px 14px;
  border-radius: 8px;
  background: rgba(20, 22, 28, 0.92);
  border: 1px solid rgba(248, 113, 113, 0.4);
  color: #f87171;
  font-size: 12.5px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  z-index: 60;
  animation: op-error-in 0.15s ease;
}

@keyframes op-error-in {
  from {
    opacity: 0;
    transform: translate(-50%, 6px);
  }
  to {
    opacity: 1;
    transform: translate(-50%, 0);
  }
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

/* Flash highlight when locating a task card (duplicate-URL flow). The
 * class is toggled from raw DOM in `locateTask`, so `:deep()` reaches
 * the TaskCard root even though it carries TaskCard's scope id. */
.list :deep(.card.flash) {
  animation: locate-flash 0.9s ease-in-out 2;
}

@keyframes locate-flash {
  0%,
  100% {
    box-shadow: 0 0 0 0 transparent;
  }
  50% {
    box-shadow: 0 0 0 2px var(--accent);
  }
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
