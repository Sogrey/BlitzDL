<script setup lang="ts">
import { computed, ref } from "vue";
import type { TaskInfo } from "../types";
import { hasUnknownSize } from "../types";
import { fmtBytes, fmtEta, fmtSpeed, percent, statusText } from "../lib/format";

const props = defineProps<{ task: TaskInfo }>();
const emit = defineEmits<{
  (e: "pause", id: number): void;
  (e: "resume", id: number): void;
  (e: "remove", id: number, deleteFiles: boolean): void;
}>();

const confirmRemove = ref(false);
const confirmDeleteFiles = ref(false);
let resetTimer: number | undefined;

const pct = computed(() => percent(props.task.downloaded, props.task.total));
const unknown = computed(() => hasUnknownSize(props.task));
const canPause = computed(
  () =>
    props.task.status === "downloading" ||
    props.task.status === "queued" ||
    props.task.status === "resolving" ||
    props.task.status === "verifying",
);
const canResume = computed(
  () => props.task.status === "paused" || props.task.status === "failed",
);
const active = computed(
  () =>
    props.task.status === "downloading" ||
    props.task.status === "queued" ||
    props.task.status === "resolving" ||
    props.task.status === "verifying",
);

function onRemoveClick(e: MouseEvent): void {
  if (!confirmRemove.value) {
    confirmRemove.value = true;
    confirmDeleteFiles.value = e.shiftKey;
    resetTimer = window.setTimeout(() => {
      confirmRemove.value = false;
      confirmDeleteFiles.value = false;
    }, 3000);
    return;
  }
  window.clearTimeout(resetTimer);
  emit("remove", props.task.id, confirmDeleteFiles.value);
  confirmRemove.value = false;
  confirmDeleteFiles.value = false;
}
</script>

<template>
  <div class="card" :class="task.status">
    <div class="head">
      <div class="title">
        <span class="name" :title="task.output">{{ task.filename }}</span>
        <span class="badge" :class="task.status">{{ statusText(task.status) }}</span>
        <span v-if="task.resumed" class="chip">断点续传</span>
        <span v-if="task.threads > 0 && active" class="chip">{{ task.threads }} 线程</span>
        <span v-if="task.checksumAlgo && active" class="chip">{{ task.checksumAlgo }}</span>
      </div>
      <div class="ops">
        <button
          v-if="canPause"
          class="op"
          title="暂停（保留进度）"
          @click="emit('pause', task.id)"
        >
          ⏸
        </button>
        <button
          v-if="canResume"
          class="op"
          :title="task.status === 'failed' ? '重试' : '继续'"
          @click="emit('resume', task.id)"
        >
          ▶
        </button>
        <button
          class="op remove"
          :class="{ confirm: confirmRemove }"
          :title="confirmRemove ? (confirmDeleteFiles ? '再次点击：删除任务与文件' : '再次点击：删除任务（Shift+点击同时删除文件）') : '删除任务'"
          @click="onRemoveClick"
        >
          {{ confirmRemove ? "确认?" : "✕" }}
        </button>
      </div>
    </div>

    <div class="progress">
      <div class="bar">
        <div
          class="fill"
          :class="{ indeterminate: unknown && active }"
          :style="{ width: unknown ? undefined : pct + '%' }"
        />
      </div>
      <div class="stats">
        <span class="mono">
          <template v-if="unknown">{{ fmtBytes(task.downloaded) }}（大小未知）</template>
          <template v-else>{{ fmtBytes(task.downloaded) }} / {{ fmtBytes(task.total) }}</template>
        </span>
        <span v-if="active" class="mono speed">{{ fmtSpeed(task.speedBps) }}</span>
        <span v-if="task.status === 'downloading' && !unknown" class="mono dim">
          剩余 {{ fmtEta(task.downloaded, task.total, task.speedBps) }}
        </span>
        <span v-if="task.url" class="url ellipsis" :title="task.url">{{ task.url }}</span>
      </div>
    </div>

    <div v-if="task.error" class="error-line" :title="task.error">⚠ {{ task.error }}</div>
  </div>
</template>

<style scoped>
.card {
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 9px;
  transition: border-color 0.2s;
}

.card.completed {
  border-color: rgba(74, 222, 128, 0.25);
}

.card.failed {
  border-color: rgba(248, 113, 113, 0.35);
}

.head {
  display: flex;
  justify-content: space-between;
  gap: 10px;
}

.title {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.name {
  font-weight: 600;
  font-size: 13.5px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 46ch;
}

.badge {
  font-size: 11px;
  padding: 1px 8px;
  border-radius: 20px;
  flex-shrink: 0;
  background: var(--panel-2);
  color: var(--text-dim);
}

.badge.downloading {
  background: var(--accent-dim);
  color: var(--accent);
}

.badge.verifying {
  background: rgba(96, 165, 250, 0.15);
  color: var(--blue);
}

.badge.completed {
  background: rgba(74, 222, 128, 0.15);
  color: var(--green);
}

.badge.failed {
  background: rgba(248, 113, 113, 0.15);
  color: var(--red);
}

.chip {
  font-size: 11px;
  color: var(--text-faint);
  flex-shrink: 0;
}

.ops {
  display: flex;
  gap: 4px;
  flex-shrink: 0;
}

.op {
  width: 30px;
  height: 26px;
  border-radius: 6px;
  color: var(--text-dim);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  transition: background 0.15s, color 0.15s;
}

.op:hover {
  background: var(--panel-2);
  color: var(--text);
}

.op.remove:hover,
.op.remove.confirm {
  background: rgba(248, 113, 113, 0.15);
  color: var(--red);
}

.bar {
  height: 6px;
  border-radius: 3px;
  background: var(--panel-2);
  overflow: hidden;
  position: relative;
}

.fill {
  height: 100%;
  border-radius: 3px;
  background: linear-gradient(90deg, #fbbf24, var(--accent));
  transition: width 0.25s ease;
}

.card.completed .fill {
  background: var(--green);
}

.card.failed .fill {
  background: var(--red);
}

.fill.indeterminate {
  width: 34% !important;
  animation: slide 1.2s ease-in-out infinite;
}

@keyframes slide {
  0% {
    transform: translateX(-100%);
  }
  100% {
    transform: translateX(340%);
  }
}

.stats {
  display: flex;
  align-items: center;
  gap: 14px;
  font-size: 12px;
  color: var(--text-dim);
}

.mono {
  font-variant-numeric: tabular-nums;
}

.speed {
  color: var(--accent);
}

.dim {
  color: var(--text-faint);
}

.url {
  flex: 1;
  min-width: 0;
  color: var(--text-faint);
  font-size: 11.5px;
  text-align: right;
}

.ellipsis {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.error-line {
  color: var(--red);
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
