/** Mirrors `blitzdl_core::manager::TaskInfo` (serde camelCase). */
export type TaskStatus =
  | "queued"
  | "resolving"
  | "downloading"
  | "paused"
  | "verifying"
  | "completed"
  | "failed";

export interface TaskInfo {
  id: number;
  url: string;
  filename: string;
  output: string;
  status: TaskStatus;
  downloaded: number;
  total: number;
  speedBps: number;
  threads: number;
  supportsRange: boolean;
  resumed: boolean;
  speedLimitBps: number | null;
  checksumAlgo: string | null;
  error: string | null;
  createdAt: number;
  updatedAt: number;
  finishedAt: number | null;
}

/** Resumable entry from `scan_resumables`. */
export interface ResumableEntry {
  metaPath: string;
  url: string;
  filename: string;
  downloaded: number;
  total: number;
}

/** Anything larger than this is the UNKNOWN_SIZE sentinel from Rust. */
export const hasUnknownSize = (t: Pick<TaskInfo, "total">): boolean => t.total > 1e15;

export const isTerminal = (s: TaskStatus): boolean =>
  s === "paused" || s === "completed" || s === "failed";

export const isRunning = (s: TaskStatus): boolean =>
  s === "queued" || s === "resolving" || s === "downloading" || s === "verifying";
