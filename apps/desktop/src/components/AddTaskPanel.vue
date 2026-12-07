<script setup lang="ts">
import { computed, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

const props = defineProps<{ defaultDir: string }>();
const emit = defineEmits<{ (e: "close"): void; (e: "added"): void }>();

const url = ref("");
const dir = ref(props.defaultDir);
const filename = ref("");
const threads = ref(8);
const limitText = ref("");
const checksum = ref("");
const proxy = ref("");
const advanced = ref(false);
const submitting = ref(false);
const error = ref("");

const urlOk = computed(() => /^https?:\/\/\S+$/i.test(url.value.trim()));

async function submit(): Promise<void> {
  error.value = "";
  if (!urlOk.value) {
    error.value = "请输入合法的 http(s) 链接";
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
        headers: null,
      },
    });
    emit("added");
    emit("close");
    url.value = "";
    filename.value = "";
    limitText.value = "";
    checksum.value = "";
    proxy.value = "";
  } catch (e) {
    error.value = String(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <div class="panel" @keydown.esc="emit('close')">
    <div class="row main-row">
      <input
        ref="urlInput"
        v-model="url"
        class="url"
        placeholder="粘贴下载链接（http/https）"
        autofocus
        @keyup.enter="submit"
      />
    </div>

    <div class="row">
      <label class="field">
        <span>保存到</span>
        <input v-model="dir" placeholder="下载目录" />
      </label>
      <label class="field grow">
        <span>文件名</span>
        <input v-model="filename" placeholder="自动从链接识别" />
      </label>
    </div>

    <button class="toggle" type="button" @click="advanced = !advanced">
      {{ advanced ? "收起高级选项" : "高级选项" }}
      <span class="chevron" :class="{ open: advanced }">▸</span>
    </button>

    <div v-if="advanced" class="row advanced">
      <label class="field">
        <span>并发线程</span>
        <input v-model.number="threads" type="number" min="1" max="64" />
      </label>
      <label class="field">
        <span>限速</span>
        <input v-model="limitText" placeholder="如 2MB（留空不限）" />
      </label>
      <label class="field grow">
        <span>SHA256 / MD5 校验</span>
        <input v-model="checksum" placeholder="如 sha256:<hex>（可选）" />
      </label>
      <label class="field grow">
        <span>代理</span>
        <input v-model="proxy" placeholder="如 http://127.0.0.1:7897（可选）" />
      </label>
    </div>

    <div class="footer">
      <span v-if="error" class="error">{{ error }}</span>
      <div class="actions">
        <button class="btn ghost" type="button" @click="emit('close')">取消</button>
        <button class="btn primary" type="button" :disabled="!urlOk || submitting" @click="submit">
          {{ submitting ? "添加中…" : "开始下载" }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.panel {
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin-bottom: 12px;
}

.row {
  display: flex;
  gap: 10px;
}

.main-row .url {
  flex: 1;
  font-size: 14px;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.field > span {
  color: var(--text-dim);
  font-size: 12px;
}

.field input {
  width: 100%;
}

.grow {
  flex: 1;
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
  flex-wrap: wrap;
}

.footer {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-top: 2px;
}

.error {
  color: var(--red);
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
