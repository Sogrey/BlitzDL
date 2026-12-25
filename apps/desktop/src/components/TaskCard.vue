<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { ChunkProgress, TaskInfo } from "../types";
import { hasUnknownSize } from "../types";
import { fmtBytes, fmtEta, fmtSpeed, percent, statusKey } from "../lib/format";

const props = defineProps<{ task: TaskInfo; fileMissing?: boolean }>();
const emit = defineEmits<{
  (e: "pause", id: number): void;
  (e: "resume", id: number): void;
  (e: "remove", id: number, deleteFiles: boolean): void;
  (e: "openFile", id: number): void;
  (e: "showInFolder", id: number): void;
  (e: "saveAs", id: number): void;
  (e: "redownload", id: number): void;
  (e: "relink", id: number): void;
}>();

const { t } = useI18n();

/** Localized badge text; unknown statuses fall back to the raw backend value. */
function statusLabel(status: string): string {
  const key = statusKey(status);
  return key ? t(key) : status;
}

const confirmRemove = ref(false);
const confirmDeleteFiles = ref(false);
const showSegments = ref(false);
let resetTimer: number | undefined;

const completed = computed(() => props.task.status === "completed");

// ---- context / hover menu ---------------------------------------------
// One menu component, two entry points:
//  * right-click anywhere on the card → full state-aware action list;
//  * hovering (or clicking) the remove button on a *completed* card →
//    the two delete options only. "Delete with files" always needs a
//    second confirming click (armed state) so a stray hover-click cannot
//    destroy the downloaded file.
type MenuKind = "context" | "delete";
type MenuAction =
  | "pause"
  | "resume"
  | "openFile"
  | "showInFolder"
  | "saveAs"
  | "redownload"
  | "relink"
  | "remove"
  | "removeFiles";
interface MenuItem {
  label?: string;
  action?: MenuAction;
  danger?: boolean;
  armed?: boolean;
  disabled?: boolean;
  separator?: boolean;
}

const menu = ref<{ x: number; y: number; kind: MenuKind } | null>(null);
const armedFiles = ref(false);
let hoverTimer: number | undefined;

const MENU_W = 230;
const MENU_ROW_H = 34;

function openMenu(x: number, y: number, kind: MenuKind): void {
  armedFiles.value = false;
  const rows = menu.value?.kind === kind && kind === "delete" ? 2 : menuRows(kind);
  menu.value = {
    x: Math.max(4, Math.min(x, window.innerWidth - MENU_W - 8)),
    y: Math.max(4, Math.min(y, window.innerHeight - rows * MENU_ROW_H - 14)),
    kind,
  };
}

function menuRows(kind: MenuKind): number {
  if (kind === "delete") return completed.value && props.fileMissing ? 1 : 2;
  if (completed.value) return props.fileMissing ? 4 : 7; // 1 file action (redownload) + sep + 2 delete, or 4 file actions + sep + 2 delete
  return 4; // state action + sep + 2 delete
}

function closeMenu(): void {
  menu.value = null;
  armedFiles.value = false;
}

function onContextMenu(e: MouseEvent): void {
  e.preventDefault();
  openMenu(e.clientX, e.clientY, "context");
}

/** Hover over the remove button of a completed card → delete menu after a
 * short intent delay, so passing the pointer across the card does not
 * flicker menus open. */
function onRemoveEnter(e: Event): void {
  if (!completed.value) return;
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
  hoverTimer = window.setTimeout(() => {
    openMenu(rect.left, rect.bottom + 4, "delete");
  }, 150);
}

function onRemoveLeave(): void {
  if (hoverTimer !== undefined) {
    window.clearTimeout(hoverTimer);
    hoverTimer = undefined;
  }
}

const menuItems = computed<MenuItem[]>(() => {
  if (!menu.value) return [];
  const st = props.task.status;
  const delItems = (): MenuItem[] => {
    const items: MenuItem[] = [
      {
        label: canPause.value ? t("task.menu.cancel") : t("task.menu.remove"),
        action: "remove",
      },
    ];
    // File already gone — offering to delete it again is meaningless.
    if (!(completed.value && props.fileMissing)) {
      items.push({
        label: armedFiles.value
          ? t("task.menu.confirmFiles")
          : t("task.menu.removeWithFiles"),
        action: "removeFiles",
        danger: true,
        armed: armedFiles.value,
      });
    }
    return items;
  };
  if (menu.value.kind === "delete") return delItems();
  const items: MenuItem[] = [];
  if (completed.value) {
    // File actions are hidden when the file is gone (fileMissing) — the
    // buttons would all be disabled anyway, just noise. Only 重新下载
    // (the remedy for a missing file) stays.
    if (!props.fileMissing) {
      items.push(
        { label: t("task.open"), action: "openFile" },
        { label: t("task.openFolder"), action: "showInFolder" },
        { label: t("task.saveAs"), action: "saveAs" },
        // 重新下载 is exactly the remedy for a missing file — never disabled.
        { label: t("task.redownload"), action: "redownload" },
        { separator: true },
      );
    } else {
      items.push({ label: t("task.redownload"), action: "redownload" });
    }
  } else if (canPause.value) {
    items.push({ label: t("task.menu.pause"), action: "pause" });
  } else if (st === "paused") {
    items.push({ label: t("task.menu.resume"), action: "resume" });
  } else if (st === "failed") {
    items.push({ label: t("task.menu.retry"), action: "resume" });
  }
  // 换源续传：仅暂停/失败任务可切换到同一文件的镜像地址。
  if (st === "paused" || st === "failed") {
    items.push({ label: t("task.menu.relink"), action: "relink" });
  }
  if (items.length && !items[items.length - 1].separator) {
    items.push({ separator: true });
  }
  items.push(...delItems());
  return items;
});

function onMenuAction(action: MenuAction | undefined): void {
  switch (action) {
    case "pause":
      emit("pause", props.task.id);
      break;
    case "resume":
      emit("resume", props.task.id);
      break;
    case "openFile":
      emit("openFile", props.task.id);
      break;
    case "showInFolder":
      emit("showInFolder", props.task.id);
      break;
    case "saveAs":
      emit("saveAs", props.task.id);
      break;
    case "redownload":
      emit("redownload", props.task.id);
      break;
    case "relink":
      emit("relink", props.task.id);
      break;
    case "remove":
      emit("remove", props.task.id, false);
      break;
    case "removeFiles":
      if (!armedFiles.value) {
        armedFiles.value = true; // stay open, wait for the confirming click
        return;
      }
      emit("remove", props.task.id, true);
      break;
  }
  closeMenu();
}

const unknown = computed(() => hasUnknownSize(props.task));
const hasSegments = computed(() => props.task.chunks.length > 0);
/** HLS/segment mode: sticky flag from the engine (chunks are segments). */
const segMode = computed(() => props.task.segmentMode && hasSegments.value);
/** Number of finished segments (segment mode encodes 2 = done). */
const segDone = computed(() =>
  props.task.status === "completed"
    ? props.task.chunks.length
    : props.task.chunks.filter((c) => c.downloaded >= 2).length,
);
/** Segments currently being fetched (segment mode encodes 1 = fetching). */
const segFetching = computed<Set<number>>(() => {
  const set = new Set<number>();
  for (const c of props.task.chunks) {
    if (c.downloaded === 1) set.add(c.index);
  }
  return set;
});

const pct = computed(() => {
  if (segMode.value) {
    const n = props.task.chunks.length;
    return n > 0 ? (segDone.value / n) * 100 : 0;
  }
  return percent(props.task.downloaded, props.task.total);
});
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
/** Engine diagnostics line: retry budget, rescue activity, accel verdict.
 * Rendered only when something actually happened this run — all-zero
 * counters stay hidden so quiet tasks stay quiet. Snapshots written before
 * these fields existed restore without them (undefined → treated as 0). */
const diag = computed<string | null>(() => {
  const parts: string[] = [];
  const retries = props.task.retries ?? 0;
  const published = props.task.rescuePublished ?? 0;
  const hits = props.task.rescueHits ?? 0;
  if (retries > 0) parts.push(t("task.statRetries", { n: retries }));
  if (published > 0) parts.push(t("task.statRescue", { hits, published }));
  if (props.task.accelDisabled) parts.push(t("task.statAccelOff"));
  return parts.length > 0 ? parts.join(" · ") : null;
});
/** Tooltip explaining what the numbers mean, so the terse chips above
 * never read as gibberish to a first-time user. */
const diagTitle = computed<string | undefined>(() =>
  diag.value
    ? t("task.diagTitle", {
        retries: props.task.retries ?? 0,
        hits: props.task.rescueHits ?? 0,
        published: props.task.rescuePublished ?? 0,
        accel: props.task.accelDisabled ? t("task.diagAccelOff") : t("task.diagAccelOn"),
      })
    : undefined,
);
/** Per-segment state, display-independent (CSS classes + i18n keys). */
type SegState = "done" | "downloading" | "waiting" | "paused" | "verifying" | "queued";
function segState(c: ChunkProgress): SegState {
  if (props.task.status === "completed" || c.downloaded >= 2) return "done";
  if (props.task.status === "downloading") {
    return c.downloaded === 1 ? "downloading" : "waiting";
  }
  if (props.task.status === "paused") return "paused";
  if (props.task.status === "verifying") return "verifying";
  if (props.task.status === "queued" || props.task.status === "resolving") return "queued";
  return "waiting";
}
function segStateText(c: ChunkProgress): string {
  return t(`task.segState.${segState(c)}`);
}

/** Segment strip: a fine-grained bar (byte-continuous fill) where every
 * chunk paints its own completed slice. Boundaries between chunks are
 * drawn as thin vertical lines, so progress grows gradually within a
 * chunk while chunk edges stay visible — BitComet style. */
const segStrip = computed<
  { cells: { done: boolean; active: boolean }[]; cols: number }
>(() => {
  // Fine granularity: progress advances smoothly as bytes arrive.
  const cols = 120;
  const cells = Array.from({ length: cols }, () => ({ done: false, active: false }));
  if (!hasSegments.value) return { cells, cols };
  if (segMode.value) {
    // One bucket per segment: a cell lights up only when every segment
    // mapped onto it has finished. Cells holding a *live* segment get the
    // "active" tint so concurrent fetching is visible on the strip.
    const n = Math.max(1, props.task.chunks.length);
    const covered = new Array<number>(cols).fill(0);
    const finished = new Array<number>(cols).fill(0);
    const live = new Array<number>(cols).fill(0);
    for (const c of props.task.chunks) {
      const s = Math.floor((c.index / n) * cols);
      const e = Math.min(cols, Math.ceil(((c.index + 1) / n) * cols));
      const done = c.downloaded >= 2;
      const isLive = c.downloaded === 1;
      for (let i = s; i < e; i++) {
        covered[i] += 1;
        if (done) finished[i] += 1;
        if (isLive) live[i] += 1;
      }
    }
    for (let i = 0; i < cols; i++) {
      cells[i].active = live[i] > 0 && finished[i] < covered[i];
      // A completed task is fully done even if the last progress sample
      // predates the final segments.
      cells[i].done =
        props.task.status === "completed" ||
        (covered[i] > 0 && finished[i] === covered[i]);
    }
    return { cells, cols };
  }
  const total = props.task.total;
  if (total <= 0 || total > 1e15) return { cells, cols };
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
  if (segMode.value) return []; // per-segment cells are boundaries themselves
  if (props.task.total <= 0 || props.task.total > 1e15 || !hasSegments.value) return [];
  return props.task.chunks
    .slice(1)
    .map((c) => (c.start / props.task.total) * 100);
});

function chunkLen(c: ChunkProgress): number {
  return Math.max(0, c.end - c.start);
}
/** Per-chunk (byte-range/thread) state, display-independent. */
type ChunkState = "done" | "receiving" | "waiting" | "paused" | "verifying" | "queued";
function chunkState(c: ChunkProgress): ChunkState {
  const len = chunkLen(c);
  // Task status wins over stale chunk snapshots: a completed task means
  // every chunk is done even if the last sample predates the final flush.
  if (props.task.status === "completed") return "done";
  if (c.downloaded >= len) return "done";
  if (props.task.status === "downloading") return "receiving";
  if (props.task.status === "paused") return "paused";
  if (props.task.status === "verifying") return "verifying";
  if (props.task.status === "queued" || props.task.status === "resolving") return "queued";
  return "waiting";
}
function chunkStateText(c: ChunkProgress): string {
  return t(`task.chunkState.${chunkState(c)}`);
}
function chunkStartPct(c: ChunkProgress): string {
  if (props.task.total <= 0 || props.task.total > 1e15) return "0%";
  return ((c.start / props.task.total) * 100).toFixed(2) + "%";
}

function onRemoveClick(e: MouseEvent): void {
  if (completed.value) {
    // Completed cards replace the two-click confirm with the delete menu;
    // a click also serves as the keyboard/IME-friendly fallback for hover.
    if (menu.value) {
      closeMenu();
    } else {
      const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
      openMenu(rect.left, rect.bottom + 4, "delete");
    }
    return;
  }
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

function onRemoveMenuLeave(): void {
  // A hover-opened menu closes when the pointer leaves it; a right-click
  // menu stays until dismissed (click outside / Esc / action).
  if (menu.value?.kind === "delete") closeMenu();
}
</script>

<template>
  <div class="card" :class="task.status" :data-task-id="task.id" @contextmenu="onContextMenu">
    <div class="head">
      <div class="title">
        <span class="name" :title="task.output">{{ task.filename }}</span>
        <span v-if="fileMissing" class="missing-tag">{{ t("task.fileGone") }}</span>
        <span class="badge" :class="task.status">{{ statusLabel(task.status) }}</span>
        <span v-if="task.resumed" class="chip">{{ t("task.resumedChip") }}</span>
        <span v-if="task.threads > 0 && active" class="chip">{{ t("task.threadsChip", { count: task.threads }) }}</span>
        <span v-if="task.checksumAlgo && active" class="chip">{{ task.checksumAlgo }}</span>
      </div>
      <div class="ops">
        <button
          v-if="completed && !fileMissing"
          class="op"
          :disabled="fileMissing"
          :title="fileMissing ? t('task.fileMissing') : t('task.open')"
          @click="emit('openFile', task.id)"
        >
          ↗
        </button>
        <button
          v-if="completed && !fileMissing"
          class="op"
          :disabled="fileMissing"
          :title="fileMissing ? t('task.fileMissing') : t('task.openFolder')"
          @click="emit('showInFolder', task.id)"
        >
          ⌂
        </button>
        <button
          v-if="completed && !fileMissing"
          class="op"
          :disabled="fileMissing"
          :title="fileMissing ? t('task.fileMissing') : t('task.saveAs')"
          @click="emit('saveAs', task.id)"
        >
          ⇩
        </button>
        <button
          v-if="completed"
          class="op"
          :title="t('task.redownload')"
          @click="emit('redownload', task.id)"
        >
          ⟳
        </button>
        <button
          v-if="hasSegments && !completed"
          class="op seg-toggle"
          :class="{ on: showSegments }"
          :title="showSegments ? t('task.segCollapse') : t('task.segExpand')"
          @click="showSegments = !showSegments"
        >
          ▤
        </button>
        <button
          v-if="canPause"
          class="op"
          :title="t('task.pause')"
          @click="emit('pause', task.id)"
        >
          ⏸
        </button>
        <button
          v-if="canResume"
          class="op"
          :title="task.status === 'failed' ? t('task.retry') : t('task.resume')"
          @click="emit('resume', task.id)"
        >
          ▶
        </button>
        <div class="remove-wrap">
          <button
            class="op remove"
            :class="{ confirm: confirmRemove }"
            :title="
              confirmRemove
                ? confirmDeleteFiles
                  ? t('task.removeConfirmFiles')
                  : t('task.removeConfirmKeep')
                : t('task.remove')
            "
            @mouseenter="onRemoveEnter"
            @mouseleave="onRemoveLeave"
            @click="onRemoveClick"
          >
            {{ confirmRemove ? t("task.confirm") : "✕" }}
          </button>
        </div>
      </div>
    </div>

    <div class="progress">
      <!-- 已完成任务不画进度条：恒 100% 零信息，只留大小信息行 -->
      <div v-if="!completed" class="bar">
        <div
          class="fill"
          :class="{ indeterminate: unknown && active && !segMode }"
          :style="{ width: unknown && !segMode ? undefined : pct + '%' }"
        />
      </div>
      <div class="stats">
        <span class="mono">
          <template v-if="segMode && unknown">{{ t("task.statSegUnknown", { bytes: fmtBytes(task.downloaded), done: segDone, total: task.chunks.length }) }}</template>
          <template v-else-if="segMode">{{ t("task.statSegKnown", { bytes: fmtBytes(task.downloaded), total: fmtBytes(task.total), count: task.chunks.length }) }}</template>
          <template v-else-if="unknown">{{ t("task.statUnknown", { bytes: fmtBytes(task.downloaded) }) }}</template>
          <template v-else>{{ t("task.statKnown", { bytes: fmtBytes(task.downloaded), total: fmtBytes(task.total) }) }}</template>
        </span>
        <span v-if="active" class="mono speed">{{ fmtSpeed(task.speedBps) }}</span>
        <span v-if="task.status === 'downloading' && !unknown" class="mono dim">
          {{ t("task.eta", { eta: fmtEta(task.downloaded, task.total, task.speedBps) }) }}
        </span>
        <span v-if="diag" class="mono dim diag" :title="diagTitle">{{ diag }}</span>
        <span class="grow" />
        <span v-if="hasSegments && !completed" class="seg-pct mono">{{ unknown && !segMode ? "" : pct.toFixed(1) + "%" }}</span>
      </div>
    </div>

    <!-- BitComet/迅雷 style segment strip: byte-continuous fill with thin
         chunk boundary markers -->
      <div
        v-if="hasSegments && !completed"
        class="seg-strip"
        :title="segMode ? t('task.stripSeg', { count: task.chunks.length, live: segFetching.size }) : t('task.stripBytes', { count: task.chunks.length })"
      >
      <div
        v-for="(cell, i) in segStrip.cells"
        :key="i"
        class="seg-cell"
        :class="{ done: cell.done, active: cell.active, live: segMode && cell.active && !cell.done }"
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
      <template v-if="segMode">
        <div class="seg-table-head seg-head-3">
          <span>{{ t("task.segHeadIndex") }}</span><span>{{ t("task.segHeadState") }}</span><span>{{ t("task.segHeadProgress") }}</span>
        </div>
        <div v-for="c in task.chunks" :key="c.index" class="seg-row seg-row-3">
          <span class="idx">#{{ c.index + 1 }}</span>
          <span :class="{ running: segState(c) === 'downloading', done: segState(c) === 'done' }">
            {{ segStateText(c) }}
          </span>
          <span class="mini-bar">
            <span class="mini-fill" :style="{ width: (c.downloaded >= 2 ? 100 : c.downloaded === 1 ? 50 : 0) + '%' }" />
          </span>
        </div>
      </template>
      <template v-else>
        <div class="seg-table-head">
          <span>{{ t("task.chunkHeadIndex") }}</span><span>{{ t("task.chunkHeadStart") }}</span><span>{{ t("task.chunkHeadSize") }}</span><span>{{ t("task.segHeadState") }}</span><span>{{ t("task.segHeadProgress") }}</span>
        </div>
        <div v-for="c in task.chunks" :key="c.index" class="seg-row">
          <span class="idx">#{{ c.index + 1 }}</span>
          <span class="mono">{{ chunkStartPct(c) }}</span>
          <span class="mono">{{ fmtBytes(c.downloaded) }} / {{ fmtBytes(chunkLen(c)) }}</span>
          <span :class="{ running: chunkState(c) === 'receiving', done: chunkState(c) === 'done' }">
            {{ chunkStateText(c) }}
          </span>
          <span class="mini-bar"><span class="mini-fill" :style="{ width: (Math.min(1, chunkLen(c) ? c.downloaded / chunkLen(c) : 1) * 100) + '%' }" /></span>
        </div>
      </template>
    </div>

    <div v-if="task.error" class="error-line" :title="task.error">⚠ {{ task.error }}</div>

    <!-- shared popup menu: right-click context menu (state-aware) and the
         completed-card delete hover menu -->
    <div v-if="menu" class="menu-backdrop" @mousedown="closeMenu" @contextmenu.prevent="closeMenu" />
    <div
      v-if="menu"
      class="menu"
      :style="{ left: menu.x + 'px', top: menu.y + 'px' }"
      tabindex="-1"
      role="menu"
      @keydown.esc="closeMenu"
      @mouseleave="onRemoveMenuLeave"
    >
      <template v-for="(item, i) in menuItems" :key="i">
        <div v-if="item.separator" class="menu-sep" />
        <button
          v-else
          class="menu-item"
          :class="{ danger: item.danger, armed: item.armed }"
          :disabled="item.disabled"
          role="menuitem"
          @click="onMenuAction(item.action)"
        >
          {{ item.label }}
        </button>
      </template>
    </div>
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

.missing-tag {
  font-size: 11px;
  padding: 1px 7px;
  border-radius: 20px;
  flex-shrink: 0;
  background: rgba(248, 113, 113, 0.15);
  color: var(--red);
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

.seg-cell.live {
  /* Segment mode: segments being fetched right now. */
  background: rgba(251, 191, 36, 0.55);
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

.seg-head-3,
.seg-row-3 {
  grid-template-columns: 4em 5em 1fr;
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

/* ---- popup menu (context menu + delete hover dropdown) ---- */
.remove-wrap {
  display: inline-flex;
}

.menu-backdrop {
  position: fixed;
  inset: 0;
  z-index: 40;
}

.menu {
  position: fixed;
  z-index: 41;
  min-width: 200px;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 5px;
  display: flex;
  flex-direction: column;
  gap: 1px;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
  outline: none;
}

.menu-sep {
  height: 1px;
  background: var(--border);
  margin: 4px 2px;
}

.menu-item {
  border: 0;
  background: transparent;
  text-align: left;
  padding: 6px 10px;
  border-radius: 5px;
  font-size: 12.5px;
  color: var(--text-dim);
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.12s, color 0.12s;
}

.menu-item:hover:not(:disabled) {
  background: var(--panel-2);
  color: var(--text);
}

.menu-item.danger {
  color: var(--red);
}

.menu-item.danger.armed {
  background: rgba(248, 113, 113, 0.15);
  font-weight: 600;
}

.menu-item:disabled {
  opacity: 0.45;
  cursor: default;
}
</style>
