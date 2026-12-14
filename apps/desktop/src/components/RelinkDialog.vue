<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { TaskInfo } from "../types";
import { useTasks } from "../composables/useTasks";
import { fmtBytes } from "../lib/format";

/** 换源续传 dialog: switch a paused/failed task to a mirror URL of the same
 * file. Two steps — check the new URL (size + Range must match), then
 * confirm; only an explicit user confirmation switches the task. */
const props = defineProps<{ task: TaskInfo }>();
const emit = defineEmits<{
  (e: "close"): void;
  (e: "done", id: number): void;
}>();

const { t } = useI18n();
const { probeRelink, relinkTask } = useTasks();

const newUrl = ref("");
const checking = ref(false);
const busy = ref(false);
const error = ref("");
type CheckResult = {
  ok: boolean;
  reason: string | null;
  total: number | null;
  supportsRange: boolean;
};
const result = ref<CheckResult | null>(null);

const urlOk = computed(() => /^https?:\/\/\S+$/i.test(newUrl.value.trim()));

async function check(): Promise<void> {
  if (!urlOk.value || checking.value) return;
  checking.value = true;
  error.value = "";
  result.value = null;
  try {
    result.value = await probeRelink(props.task.id, newUrl.value.trim());
  } catch (e) {
    error.value = String(e);
  } finally {
    checking.value = false;
  }
}

async function apply(): Promise<void> {
  if (!result.value?.ok || busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    await relinkTask(props.task.id, newUrl.value.trim());
    emit("done", props.task.id);
    emit("close");
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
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
        :aria-label="t('relink.title', { name: task.filename })"
        @keydown.esc="emit('close')"
      >
        <div class="modal-head">
          <span class="modal-title">{{ t("relink.title", { name: task.filename }) }}</span>
          <button class="modal-close" type="button" :title="t('relink.cancel')" @click="emit('close')">✕</button>
        </div>

        <div class="modal-body">
          <p class="relink-hint">{{ t("relink.hint") }}</p>
          <label class="field">
            <span class="label">{{ t("relink.urlLabel") }}</span>
            <input
              v-model="newUrl"
              :placeholder="t('relink.urlPlaceholder')"
              autofocus
              @keyup.enter="check()"
            />
          </label>

          <p v-if="checking" class="relink-note">{{ t("relink.checking") }}</p>
          <div v-if="result" class="relink-result" :class="result.ok ? 'ok' : 'bad'">
            <p v-if="result.ok">
              {{ t("relink.checkOk", { total: fmtBytes(result.total ?? 0) }) }}
            </p>
            <p v-else>{{ result.reason || t("relink.checkFail") }}</p>
          </div>
          <p v-if="result && !result.ok && task.checksumAlgo" class="relink-note">
            {{ t("relink.keepChecksum", { algo: task.checksumAlgo }) }}
          </p>
          <p v-if="result && !result.ok && !task.checksumAlgo" class="relink-note">
            {{ t("relink.warnChecksum") }}
          </p>
          <p class="relink-path" :title="task.output">{{ task.output }}</p>
          <p v-if="error" class="relink-error" role="alert">{{ error }}</p>
        </div>

        <div class="modal-foot">
          <button class="btn ghost" type="button" @click="emit('close')">
            {{ t("relink.cancel") }}
          </button>
          <button
            v-if="!result"
            class="btn primary"
            type="button"
            :disabled="!urlOk || checking"
            @click="check()"
          >
            {{ t("relink.check") }}
          </button>
          <button
            v-else
            class="btn primary"
            type="button"
            :disabled="busy || !result.ok"
            @click="apply()"
          >
            {{ t("relink.confirm") }}
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.45);
  display: grid;
  place-items: center;
  z-index: 60;
}
.modal {
  width: min(520px, calc(100vw - 32px));
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 16px 18px;
  display: grid;
  gap: 12px;
}
.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  border-bottom: 1px solid var(--border);
  padding-bottom: 8px;
}
.modal-title {
  font-weight: 600;
}
.modal-close {
  border: none;
  background: none;
  cursor: pointer;
  font-size: 14px;
  color: var(--text-dim);
}
.modal-body {
  display: grid;
  gap: 10px;
}
.field {
  display: grid;
  gap: 4px;
}
.label {
  font-size: 12px;
  opacity: 0.75;
}
input {
  padding: 6px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--panel-2);
  color: var(--text);
}
.relink-hint,
.relink-note {
  font-size: 12px;
  opacity: 0.7;
  margin: 0;
}
.relink-result {
  font-size: 13px;
  border-radius: 6px;
  padding: 8px 10px;
  margin: 0;
}
.relink-result.ok {
  border: 1px solid var(--accent);
}
.relink-result.bad {
  border: 1px solid rgba(200, 80, 80, 0.6);
}
.relink-result p {
  margin: 0;
}
.relink-path {
  font-size: 11px;
  opacity: 0.55;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  margin: 0;
}
.relink-error {
  font-size: 12px;
  color: #c05050;
  margin: 0;
}
.modal-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  border-top: 1px solid var(--border);
  padding-top: 10px;
}
.btn {
  padding: 6px 14px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--panel-2);
  color: var(--text);
  cursor: pointer;
}
.btn.primary {
  border-color: var(--accent);
  background: var(--accent);
  color: #fff;
}
.btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
