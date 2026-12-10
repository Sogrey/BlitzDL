<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

const props = withDefaults(
  defineProps<{
    defaultDir: string;
    initialUrl?: string;
    /** e.g. "（还剩 2 个待确认）" — shown in the title when multiple
     * deep-link links are queued behind this dialog. */
    queueLabel?: string;
  }>(),
  { initialUrl: "", queueLabel: "" },
);
const emit = defineEmits<{ (e: "close"): void; (e: "added"): void }>();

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
const advanced = ref(false);
const submitting = ref(false);
const error = ref("");
/** Whether the user has manually edited the filename field. */
const filenameTouched = ref(false);
const picking = ref(false);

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

const urlOk = computed(() => /^https?:\/\/\S+$/i.test(url.value.trim()));
const dirOk = computed(() => dir.value.trim().length > 0);

/** Auto-derive a filename from the URL as soon as it is typed, unless the
 * user already typed a custom name. Takes the LAST path segment, applies
 * percent-decoding, ignores query strings. */
watch(
  () => url.value,
  (nv) => {
    if (filenameTouched.value) return;
    const trimmed = nv.trim();
    // Trailing slash (a directory-ish URL): no usable name — leave empty
    // until the server reports one via Content-Disposition.
    const m = trimmed.endsWith("/")
      ? null
      : trimmed.match(/^https?:\/\/[^/?#]+\/(?:[^\s/?#]+\/)*([^\s/?#]+)/i);
    if (!m) {
      filename.value = "";
      return;
    }
    let name = m[1];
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
      title: "选择保存目录",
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

async function submit(): Promise<void> {
  error.value = "";
  if (!urlOk.value) {
    error.value = "请输入合法的 http(s) 链接";
    return;
  }
  if (!dirOk.value) {
    error.value = "请填写保存目录";
    return;
  }
  submitting.value = true;
  try {
    await invoke("add_task", {
      args: {
        url: url.value.trim(),
        outputDir: dir.value || props.defaultDir,
        filename: filename.value.trim() || null,
        threads: threads.value > 0 ? threads.value : null,
        speedLimit: limitText.value.trim() || null,
        checksum: checksum.value.trim() || null,
        proxy: proxy.value.trim() || null,
        userAgent: userAgent.value.trim() || null,
        headers: parsedHeaders.value.length ? parsedHeaders.value.map(([k, v]) => `${k}: ${v}`) : null,
        allowYtdlp: allowYtdlp.value,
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
        aria-label="新建下载"
        @keydown.esc="emit('close')"
      >
        <div class="modal-head">
          <span class="modal-title">新建下载<template v-if="queueLabel"><span class="queue-label">{{ queueLabel }}</span></template></span>
          <button class="modal-close" type="button" title="关闭" @click="emit('close')">✕</button>
        </div>

        <div class="modal-body">
          <label class="field">
            <span class="label">下载链接</span>
            <input
              v-model="url"
              placeholder="粘贴下载链接（http/https）"
              autofocus
              @keyup.enter="submit"
            />
          </label>

          <div class="row">
            <label class="field dir-field">
              <span class="label">保存到</span>
              <div class="dir-control">
                <input v-model="dir" placeholder="下载目录" />
                <button
                  class="btn pick"
                  type="button"
                  title="浏览目录"
                  :disabled="picking"
                  @click="pickDirectory"
                >
                  …
                </button>
              </div>
            </label>
            <label class="field name-field">
              <span class="label">文件名</span>
              <input
                v-model="filename"
                placeholder="从链接自动识别，可修改"
                @input="onFilenameInput"
              />
            </label>
          </div>

          <div class="row">
            <label class="field">
              <span class="label">并发线程</span>
              <input v-model.number="threads" type="number" min="1" max="64" />
            </label>
            <label class="field">
              <span class="label">限速</span>
              <input v-model="limitText" placeholder="如 2MB（留空不限）" />
            </label>
          </div>

          <button class="toggle" type="button" @click="advanced = !advanced">
            {{ advanced ? "收起更多选项" : "更多选项" }}
            <span class="chevron" :class="{ open: advanced }">▸</span>
          </button>

          <div v-if="advanced" class="advanced">
            <div class="row">
              <label class="field">
                <span class="label">SHA256 / MD5 校验</span>
                <input v-model="checksum" placeholder="如 sha256:<hex>（可选）" />
              </label>
              <label class="field">
                <span class="label">User-Agent</span>
                <input v-model="userAgent" placeholder="默认 blitzdl/<version>" />
              </label>
            </div>
            <label class="field">
              <span class="label">代理</span>
              <input v-model="proxy" placeholder="如 http://127.0.0.1:7897（可选）" />
            </label>
            <label class="check-row" title="视频页在 HTML 中找不到直链时，调用内置托管的 yt-dlp 提取（首次使用会自动下载官方二进制）">
              <input v-model="allowYtdlp" type="checkbox" />
              <span>视频页自动解析（内置 yt-dlp 兑底）</span>
            </label>
            <label class="field">
              <span class="label">自定义请求头（每行一个 `Name: value`）</span>
              <textarea
                v-model="headersText"
                rows="3"
                placeholder="Authorization: Bearer xxx&#10;Referer: https://example.com"
              />
            </label>
          </div>
        </div>

        <div class="modal-foot">
          <span v-if="error" class="error">{{ error }}</span>
          <div class="actions">
            <button class="btn ghost" type="button" @click="emit('close')">取消</button>
            <button
              class="btn primary"
              type="button"
              :disabled="!urlOk || !dirOk || submitting"
              @click="submit"
            >
              {{ submitting ? "添加中…" : "开始下载" }}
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
