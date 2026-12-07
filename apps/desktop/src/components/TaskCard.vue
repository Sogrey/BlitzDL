<script setup lang="ts">
import { computed, ref } from "vue";
import type { ChunkProgress, TaskInfo } from "../types";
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
const showSegments = ref(false);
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
const hasSegments = computed(() => props.task.chunks.length > 0);

/** Segment strip: a fine-grained bar (byte-continuous fill) where every
 * chunk paints its own completed slice. Boundaries between chunks are
 * drawn as thin vertical lines, so progress grows gradually within a
 * chunk while chunk edges stay visible — BitComet style. */
const segStrip = computed<
  { cells: { done: boolean; active: boolean }[]; cols: number }
>(() => {
  // Fine granularity: progress advances smoothly as bytes arrive.
  const cols = 120;
  const total = props.task.total;
  const cells = Array.from({ length: cols }, () => ({ done: false, active: false }));
  if (total <= 0 || total > 1e15 || !hasSegments.value) return { cells, cols };
  for (const c of props.task.chunks) {
    const len = Math.max(1, c.end - c.start);
    const fracDone = Math.min(c.downloaded, len) / total;
    const fracRange = len / total;
    const start = Math.floor((c.start / total) * cols);
    const end = Math.min(cols, Math.ceil(start + fracRange * cols));
    const doneEnd = Math.min(cols, Math.ceil(start + fracDone * cols));
    for (let i = start; i < end; i++) {
      cells[i].active = true;
      cells[i].done = i < doneEnd;
    }
  }
  return { cells, cols };
});

/** Chunk boundary positions (in % of the strip width) for thin markers. */
const segBoundaries = computed<number[]>(() => {
  if (props.task.total <= 0 || props.task.total > 1e15 || !hasSegments.value) return [];
  return props.task.chunks
    .slice(1)
    .map((c) => (c.start / props.task.total) * 100);
});

function chunkLen(c: ChunkProgress): number {
  return Math.max(0, c.end - c.start);
}
function chunkState(c: ChunkProgress): string {
  const len = chunkLen(c);
  // Task status wins over stale chunk snapshots: a completed task means
  // every chunk is done even if the last sample predates the final flush.
  if (props.task.status === "completed") return "已完成";
  if (c.downloaded >= len) return "已完成";
  if (props.task.status === "downloading") return "接收数据";
  if (props.task.status === "paused") return "已暂停";
  if (props.task.status === "verifying") return "等待校验";
  if (props.task.status === "queued" || props.task.status === "resolving") return "排队中";
  return "等待";
}
function chunkStartPct(c: ChunkProgress): string {
  if (props.task.total <= 0 || props.task.total > 1e15) return "0%";
  return ((c.start / props.task.total) * 100).toFixed(2) + "%";
}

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
          v-if="hasSegments"
          class="op seg-toggle"
          :class="{ on: showSegments }"
          :title="showSegments ? '收起分段明细' : '展开分段明细'"
          @click="showSegments = !showSegments"
        >
          ▤
        </button>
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
          :title="
            confirmRemove
              ? confirmDeleteFiles
                ? '再次点击：删除任务与文件'
                : '再次点击：删除任务（Shift+点击同时删除文件）'
              : '删除任务'
          "
          @click="onRemoveClick"
        >
          {{ confirmRemove ? "确认" : "✕" }}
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
        <span class="grow" />
        <span v-if="hasSegments" class="seg-pct mono">{{ unknown ? "" : pct.toFixed(1) + "%" }}</span>
      </div>
    </div>

    <!-- BitComet/迅雷 style segment strip: byte-continuous fill with thin
         chunk boundary markers -->
    <div
      v-if="hasSegments"
      class="seg-strip"
      :title="`文件分段视图（共 ${task.chunks.length} 段）`"
    >
      <div
        v-for="(cell, i) in segStrip.cells"
        :key="i"
        class="seg-cell"
        :class="{ done: cell.done, active: cell.active }"
      />
      <span
        v-for="(pos, i) in segBoundaries"
        :key="`b${i}`"
        class="seg-boundary"
        :style="{ left: pos + '%' }"
      />
    </div>

    <!-- per-thread detail table -->
    <div v-if="showSegments && hasSegments" class="seg-table">
      <div class="seg-table-head">
        <span>线程</span><span>起始位置</span><span>已下载 / 段大小</span><span>状态</span><span>进度</span>
      </div>
      <div v-for="c in task.chunks" :key="c.index" class="seg-row">
        <span class="idx">#{{ c.index + 1 }}</span>
        <span class="mono">{{ chunkStartPct(c) }}</span>
        <span class="mono">{{ fmtBytes(c.downloaded) }} / {{ fmtBytes(chunkLen(c)) }}</span>
        <span :class="{ running: chunkState(c) === '接收数据', done: chunkState(c) === '已完成' }">
          {{ chunkState(c) }}
        </span>
        <span class="mini-bar"><span class="mini-fill" :style="{ width: (Math.min(1, chunkLen(c) ? c.downloaded / chunkLen(c) : 1) * 100) + '%' }" /></span>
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
  min-width: 30px;
  height: 26px;
  padding: 0 7px;
  border-radius: 6px;
  color: var(--text-dim);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  white-space: nowrap;
  transition: background 0.15s, color 0.15s;
}

.op:hover {
  background: var(--panel-2);
  color: var(--text);
}

.seg-toggle.on {
  background: var(--accent-dim);
  color: var(--accent);
}

.op.remove:hover,
.op.remove.confirm {
  background: rgba(248, 113, 113, 0.15);
  color: var(--red);
}

.progress {
  display: flex;
  flex-direction: column;
  gap: 7px;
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

.grow {
  flex: 1;
}

.seg-pct {
  color: var(--text-dim);
  min-width: 4.5ch;
  text-align: right;
}

/* ---- segment strip (BitComet style) ---- */
.seg-strip {
  position: relative;
  display: flex;
  height: 10px;
  border-radius: 3px;
  overflow: hidden;
}

.seg-cell {
  /* No gap: cells tile continuously so the fill grows byte by byte. */
  flex: 1;
  background: #232a35; /* empty region */
  min-width: 1px;
}

.seg-cell.active {
  background: #3b4a63; /* assigned but incomplete */
}

.seg-cell.done {
  background: var(--accent); /* completed slice */
}

.card.completed .seg-cell.done {
  background: var(--green);
}

/* Thin chunk boundary markers (drawn over the continuous strip). */
.seg-boundary {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 1px;
  background: rgba(14, 16, 20, 0.75);
  pointer-events: none;
}

/* ---- per-thread detail table ---- */
.seg-table {
  border: 1px solid var(--border);
  border-radius: 7px;
  overflow: hidden;
  font-size: 11.5px;
}

.seg-table-head,
.seg-row {
  display: grid;
  grid-template-columns: 3.2em 5.5em 1fr 4.5em 6em;
  gap: 8px;
  align-items: center;
  padding: 4px 10px;
}

.seg-table-head {
  background: var(--panel-2);
  color: var(--text-faint);
}

.seg-row {
  border-top: 1px solid var(--border);
  color: var(--text-dim);
}

.seg-row:nth-child(even) {
  background: rgba(255, 255, 255, 0.015);
}

.idx {
  color: var(--text);
}

.running {
  color: var(--accent);
}

.done {
  color: var(--green);
}

.mini-bar {
  height: 4px;
  border-radius: 2px;
  background: var(--panel-2);
  overflow: hidden;
}

.mini-fill {
  display: block;
  height: 100%;
  background: var(--accent);
}

.error-line {
  color: var(--red);
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
