<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { statusKey } from "../lib/format";
import { isTerminal } from "../types";
import type { TaskInfo } from "../types";


const props = withDefaults(
  defineProps<{
    defaultDir: string;
    initialUrl?: string;
    /** e.g. "（还剩 2 个待确认）" — shown in the title when multiple
     * deep-link links are queued behind this dialog. */
    queueLabel?: string;
    /** Global default for "preserve server mtime"; the per-task
     * tri-state below follows it when left on "global". */
    globalPreserveMtime?: boolean;
  }>(),
  { initialUrl: "", queueLabel: "", globalPreserveMtime: false },
);
const emit = defineEmits<{
  (e: "close"): void;
  (e: "added"): void;
  (e: "locate", id: number): void;
}>();

const { t } = useI18n();

const url = ref(props.initialUrl);
const dir = ref(props.defaultDir);
const filename = ref("");
const threads = ref(8);
const limitText = ref("");
const checksum = ref("");
const proxy = ref("");
const userAgent = ref("");
const headersText = ref("");
/** Video-page fallback: managed yt-dlp extraction (default on). */
const allowYtdlp = ref(true);
/** 保留服务器修改时间：三态——跟随全局 / 开 / 关（单任务优先于全局）。 */
const preserveMtime = ref<"global" | "on" | "off">("global");
const preserveMtimeValue = computed(() =>
  preserveMtime.value === "global" ? null : preserveMtime.value === "on",
);
const advanced = ref(false);
const submitting = ref(false);
const error = ref("");
/** Whether the user has manually edited the filename field. */
const filenameTouched = ref(false);
const picking = ref(false);

/** History duplicate hit (exact URL match), shown as a confirm bar before
 * a second task for the same download is created (user spec 2026-12-13). */
const duplicate = ref<{ task: TaskInfo; fileExists: boolean | null } | null>(null);
const dupBusy = ref(false);

function statusText(status: string): string {
  const key = statusKey(status);
  return key ? t(key) : status;
}

/** Primary action on the duplicate bar depends on what the old task is
 * doing now: completed → fresh redownload, paused/failed → resume,
 * anything else (already running) → just locate it. */
const dupPrimaryLabel = computed(() => {
  const st = duplicate.value?.task.status;
  if (st === "completed") return t("addTask.dupRedownload");
  if (st === "paused" || st === "failed") return t("addTask.dupResume");
  return t("addTask.dupLocate");
});

async function onDuplicatePrimary(): Promise<void> {
  const dup = duplicate.value;
  if (!dup || dupBusy.value) return;
  dupBusy.value = true;
  try {
    const st = dup.task.status;
    if (st === "completed") {
      await invoke("redownload_task", { id: dup.task.id });
    } else if (st === "paused" || st === "failed") {
      await invoke("resume_task", { id: dup.task.id });
    }
    emit("added");
    emit("locate", dup.task.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  } finally {
    dupBusy.value = false;
  }
}

const parsedHeaders = computed<[string, string][]>(() => {
  // multiple `Name: value` lines
  return headersText.value
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => {
      const idx = l.indexOf(":");
      return idx > 0
        ? ([l.slice(0, idx).trim(), l.slice(idx + 1).trim()] as [string, string])
        : null;
    })
    .filter((v): v is [string, string] => v !== null);
});

const urlOk = computed(() => /^https?:\/\/\S+$/i.test(url.value.trim()) || /^thunder:\/\/\S+$/i.test(url.value.trim()));
const dirOk = computed(() => dir.value.trim().length > 0);

/** Decode a thunder:// link (Base64("AA"+URL+"ZZ")) to the real http(s) URL.
 *  Returns the input unchanged if it isn't a thunder link. */
function decodeThunderLink(raw: string): string {
  const trimmed = raw.trim();
  if (!/^thunder:\/\//i.test(trimmed)) return trimmed;
  try {
    const b64 = trimmed.slice("thunder://".length);
    // atob is available in the browser/WebView
    const decoded = atob(b64);
    // strip AA prefix and ZZ suffix
    if (decoded.startsWith("AA") && decoded.endsWith("ZZ")) {
      return decoded.slice(2, -2);
    }
    return decoded;
  } catch {
    return trimmed;
  }
}

/** Auto-derive a filename from the URL as soon as it is typed, unless the
 * user already typed a custom name. Takes the LAST path segment, applies
 * percent-decoding, ignores query strings. thunder:// links are decoded
 * first so the name comes from the real URL. */
watch(
  () => url.value,
  (nv) => {
    if (filenameTouched.value) return;
    const trimmed = decodeThunderLink(nv.trim());
    // Host + at least one path char after it; a bare host (no path) has no
    // usable name — leave empty until the server reports one.
    const m = trimmed.match(/^https?:\/\/[^/?#]+\/\S*/i);
    if (!m) {
      filename.value = "";
      return;
    }
    // Strip query/fragment, then take everything after the LAST slash.
    // This survives proxy URLs that embed a second "https://" after the
    // host (e.g. cdn.gh-proxy.com/https://github.com/.../file.exe).
    const noQuery = m[0].split(/[?#]/)[0];
    const lastSlash = noQuery.lastIndexOf("/");
    let name = lastSlash >= 0 ? noQuery.slice(lastSlash + 1) : "";
    try {
      name = decodeURIComponent(name);
    } catch {
      /* keep raw */
    }
    // HLS playlists become a video file: default the name to .mp4 (the
    // pipeline falls back to .ts when no usable ffmpeg is available).
    name = name.replace(/\.m3u8?$/i, ".mp4");
    filename.value = name;
  },
  { immediate: true },
);

function onFilenameInput(): void {
  filenameTouched.value = true;
}

async function pickDirectory(): Promise<void> {
  if (picking.value) return;
  picking.value = true;
  try {
    const selected = await open({
      directory: true,
      multiple: false,
      title: t("addTask.pickTitle"),
      defaultPath: dir.value || undefined,
    });
    if (typeof selected === "string" && selected) {
      dir.value = selected;
    }
  } catch {
    /* dialog cancelled */
  } finally {
    picking.value = false;
  }
}

async function submit(force = false): Promise<void> {
  error.value = "";
  if (!urlOk.value) {
    error.value = t("addTask.errUrl");
    return;
  }
  if (!dirOk.value) {
    error.value = t("addTask.errDir");
    return;
  }
  // History duplicate check (user spec 2026-12-13): an exact URL match in
  // the current task list asks first — offers redownload/resume/locate and
  // the file's existence, instead of silently creating a second task for
  // the same download. Fails open: a broken lookup never blocks adding.
  if (!force && !duplicate.value) {
    try {
      const all = await invoke<TaskInfo[]>("list_tasks");
      const hit = all.find((x) => x.url === url.value.trim());
      if (hit) {
        let fileExists: boolean | null = null;
        if (isTerminal(hit.status)) {
          fileExists = await invoke<boolean | null>("task_file_exists", { id: hit.id });
        }
        duplicate.value = { task: hit, fileExists };
        return;
      }
    } catch {
      /* fail open */
    }
  }
  duplicate.value = null;
  submitting.value = true;
  try {
    await invoke("add_task", {
      args: {
        url: decodeThunderLink(url.value.trim()),
        outputDir: dir.value || props.defaultDir,
        filename: filename.value.trim() || null,
        threads: threads.value > 0 ? threads.value : null,
        speedLimit: limitText.value.trim() || null,
        checksum: checksum.value.trim() || null,
        proxy: proxy.value.trim() || null,
        userAgent: userAgent.value.trim() || null,
        headers: parsedHeaders.value.length ? parsedHeaders.value.map(([k, v]) => `${k}: ${v}`) : null,
        allowYtdlp: allowYtdlp.value,
        preserveMtime: preserveMtimeValue.value,
      },
    });
    emit("added");
    emit("close");
    url.value = "";
    filename.value = "";
    filenameTouched.value = false;
    limitText.value = "";
    checksum.value = "";
    proxy.value = "";
    userAgent.value = "";
    headersText.value = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <Teleport to="body">
    <div class="modal-mask" @click.self="emit('close')">
      <div
        class="modal"
        role="dialog"
        aria-modal="true"
        :aria-label="t('addTask.title')"
        @keydown.esc="emit('close')"
      >
        <div class="modal-head">
          <span class="modal-title">{{ t("addTask.title") }}<template v-if="queueLabel"><span class="queue-label">{{ queueLabel }}</span></template></span>
          <button class="modal-close" type="button" :title="t('addTask.close')" @click="emit('close')">✕</button>
        </div>

        <div class="modal-body">
          <label class="field">
            <span class="label">{{ t("addTask.url") }}</span>
            <input
              v-model="url"
              :placeholder="t('addTask.urlPlaceholder')"
              autofocus
              @keyup.enter="submit()"
            />
          </label>

          <div class="row">
            <label class="field dir-field">
              <span class="label">{{ t("addTask.dir") }}</span>
              <div class="dir-control">
                <input v-model="dir" :placeholder="t('addTask.dirPlaceholder')" />
                <button
                  class="btn pick"
                  type="button"
                  :title="t('addTask.pick')"
                  :disabled="picking"
                  @click="pickDirectory"
                >
                  …
                </button>
              </div>
            </label>
            <label class="field name-field">
              <span class="label">{{ t("addTask.filename") }}</span>
              <input
                v-model="filename"
                :placeholder="t('addTask.filenamePlaceholder')"
                @input="onFilenameInput"
              />
            </label>
          </div>

          <div class="row">
            <label class="field">
              <span class="label">{{ t("addTask.threads") }}</span>
              <input v-model.number="threads" type="number" min="1" max="64" />
            </label>
            <label class="field">
              <span class="label">{{ t("addTask.limit") }}</span>
              <input v-model="limitText" :placeholder="t('addTask.limitPlaceholder')" />
            </label>
          </div>

          <button class="toggle" type="button" @click="advanced = !advanced">
            {{ advanced ? t("addTask.less") : t("addTask.more") }}
            <span class="chevron" :class="{ open: advanced }">▸</span>
          </button>

          <div v-if="advanced" class="advanced">
            <div class="row">
              <label class="field">
                <span class="label">{{ t("addTask.checksum") }}</span>
                <input v-model="checksum" :placeholder="t('addTask.checksumPlaceholder')" />
              </label>
              <label class="field">
                <span class="label">{{ t("addTask.userAgent") }}</span>
                <input v-model="userAgent" :placeholder="t('addTask.userAgentPlaceholder')" />
              </label>
            </div>
            <label class="field">
              <span class="label">{{ t("addTask.proxy") }}</span>
              <input v-model="proxy" :placeholder="t('addTask.proxyPlaceholder')" />
            </label>
            <label class="check-row" :title="t('addTask.ytdlpTitle')">
              <input v-model="allowYtdlp" type="checkbox" />
              <span>{{ t("addTask.ytdlp") }}</span>
            </label>
            <div class="check-row" :title="t('addTask.mtimeTitle')">
              <span>{{ t("addTask.mtime") }}</span>
              <label class="mtime-opt">
                <input v-model="preserveMtime" type="radio" value="global" />
                <span>{{
                  t("addTask.mtimeFollow", {
                    value: globalPreserveMtime ? t("addTask.mtimeOn") : t("addTask.mtimeOff"),
                  })
                }}</span>
              </label>
              <label class="mtime-opt">
                <input v-model="preserveMtime" type="radio" value="on" />
                <span>{{ t("addTask.mtimeOn") }}</span>
              </label>
              <label class="mtime-opt">
                <input v-model="preserveMtime" type="radio" value="off" />
                <span>{{ t("addTask.mtimeOff") }}</span>
              </label>
            </div>
            <label class="field">
              <span class="label">{{ t("addTask.headers") }}</span>
              <textarea
                v-model="headersText"
                rows="3"
                :placeholder="t('addTask.headersPlaceholder')"
              />
            </label>
          </div>
        </div>

        <!-- History duplicate: the same URL is already in the list (user
             spec 2026-12-13). Confirm bar instead of a silent second task. -->
        <div v-if="duplicate" class="dup-box">
          <p class="dup-title">
            {{ t("addTask.dupTitle", { name: duplicate.task.filename || duplicate.task.url }) }}
          </p>
          <p class="dup-status">
            {{ t("addTask.dupStatus", { status: statusText(duplicate.task.status) }) }}
            <template v-if="duplicate.fileExists === true"> · {{ t("addTask.dupFileExists") }}</template>
            <template v-else-if="duplicate.fileExists === false"> · {{ t("addTask.dupFileMissing") }}</template>
          </p>
          <p v-if="duplicate.fileExists !== null" class="dup-path">{{ duplicate.task.output }}</p>
          <div class="dup-actions">
            <button class="btn primary" type="button" :disabled="dupBusy" @click="onDuplicatePrimary">
              {{ dupPrimaryLabel }}
            </button>
            <button class="btn ghost" type="button" :disabled="dupBusy" @click="submit(true)">
              {{ t("addTask.dupAddAnyway") }}
            </button>
            <button class="btn ghost" type="button" @click="duplicate = null">
              {{ t("addTask.dupDismiss") }}
            </button>
          </div>
        </div>

        <div class="modal-foot">
          <span v-if="error" class="error">{{ error }}</span>
          <div class="actions">
            <button class="btn ghost" type="button" @click="emit('close')">{{ t("addTask.cancel") }}</button>
            <button
              class="btn primary"
              type="button"
              :disabled="!urlOk || !dirOk || submitting"
              @click="submit()"
            >
              {{ submitting ? t("addTask.submitting") : t("addTask.submit") }}
            </button>
          </div>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding: 6vh 16px 16px;
  /* Let tall dialogs scroll instead of being clipped at the viewport. */
  overflow-y: auto;
  z-index: 100;
}

.modal {
  width: min(560px, 92vw);
  /* Never taller than the viewport; body scrolls instead. */
  max-height: 88vh;
  display: flex;
  flex-direction: column;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
  overflow: hidden;
}

.modal-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 12px 16px;
  border-bottom: 1px solid var(--border);
  user-select: none;
  flex-shrink: 0;
}

.modal-title {
  font-weight: 700;
  font-size: 14px;
}

.queue-label {
  font-size: 11px;
  font-weight: 400;
  color: var(--text-faint);
  margin-left: 6px;
}

.modal-close {
  width: 26px;
  height: 26px;
  border-radius: 6px;
  color: var(--text-dim);
}

.modal-close:hover {
  background: var(--panel-2);
  color: var(--text);
}

.modal-body {
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  overflow-y: auto;
  min-height: 0;
  flex: 1;
}

.modal-foot {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 12px 16px;
  border-top: 1px solid var(--border);
  gap: 10px;
  flex-shrink: 0;
}

.row {
  display: flex;
  gap: 10px;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
  flex: 1;
}

.label {
  color: var(--text-dim);
  font-size: 12px;
}

.field input,
.field textarea {
  width: 100%;
}

.field textarea {
  font-family: inherit;
  font-size: inherit;
  color: var(--text);
  background: var(--panel-2);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 7px 10px;
  outline: none;
  resize: vertical;
  line-height: 1.5;
}

.field textarea:focus {
  border-color: var(--accent);
}

/* Directory path is long (60%); filename is short (40%). */
.dir-field {
  flex: 3;
}

.name-field {
  flex: 2;
}

.dir-control {
  display: flex;
  gap: 6px;
}

.dir-control input {
  flex: 1;
  min-width: 0;
}

.btn.pick {
  width: 36px;
  height: 34px;
  border: 1px solid var(--border);
  border-radius: 6px;
  color: var(--text-dim);
  font-size: 14px;
  font-weight: 700;
  line-height: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  flex-shrink: 0;
  /* Lift the ellipsis glyph to the visual center of the button. */
  padding-bottom: 0.1em;
}

.btn.pick:hover:not(:disabled) {
  color: var(--accent);
  border-color: var(--accent);
}

.toggle {
  align-self: flex-start;
  color: var(--text-dim);
  font-size: 12px;
  padding: 2px 6px;
  border-radius: 4px;
}

.toggle:hover {
  color: var(--accent);
  background: var(--accent-dim);
}

.chevron {
  display: inline-block;
  transition: transform 0.15s;
  margin-left: 2px;
}

.chevron.open {
  transform: rotate(90deg);
}

.advanced {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 10px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.012);
}

.check-row {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  color: var(--text-dim);
  cursor: pointer;
  user-select: none;
}

.check-row input {
  accent-color: var(--accent);
  width: 14px;
  height: 14px;
  cursor: pointer;
}

.mtime-opt {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.check-row:hover {
  color: var(--text);
}

.modal-foot {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 12px 16px;
  border-top: 1px solid var(--border);
  gap: 10px;
}

.error {
  color: var(--red);
  font-size: 12px;
  flex: 1;
  min-width: 0;
}

/* History-duplicate confirm bar (same URL already in the list). */
.dup-box {
  margin: 0 16px;
  padding: 10px 12px;
  border-left: 3px solid var(--accent);
  background: var(--panel-2);
  border-radius: 0 7px 7px 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.dup-title {
  font-size: 13px;
  color: var(--text);
  margin: 0;
  word-break: break-all;
}

.dup-status {
  font-size: 12px;
  color: var(--text-dim);
  margin: 0;
}

.dup-path {
  font-size: 11px;
  color: var(--text-faint);
  margin: 0;
  font-family: ui-monospace, Consolas, monospace;
  word-break: break-all;
}

.dup-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

.dup-actions .btn {
  padding: 5px 12px;
  font-size: 12px;
}

.actions {
  display: flex;
  gap: 8px;
}

.btn {
  padding: 7px 18px;
  border-radius: 7px;
  font-weight: 500;
  transition: filter 0.15s, background 0.15s;
}

.btn.primary {
  background: var(--accent);
  color: #1c1600;
}

.btn.primary:hover:not(:disabled) {
  filter: brightness(1.1);
}

.btn.ghost {
  border: 1px solid var(--border);
  color: var(--text-dim);
}

.btn.ghost:hover {
  color: var(--text);
  border-color: var(--text-dim);
}
</style>
