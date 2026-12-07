export function fmtBytes(bytes: number): string {
  if (!Number.isFinite(bytes)) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(2)} ${units[i]}`;
}

export const fmtSpeed = (bps: number): string =>
  bps > 0 ? `${fmtBytes(bps)}/s` : "—";

export function fmtEta(downloaded: number, total: number, speedBps: number): string {
  if (speedBps <= 0 || total <= 0 || total > 1e15 || downloaded >= total) return "—";
  const secs = (total - downloaded) / speedBps;
  if (secs < 60) return `${Math.ceil(secs)}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m${Math.round(secs % 60)}s`;
  return `${Math.floor(secs / 3600)}h${Math.floor((secs % 3600) / 60)}m`;
}

export const percent = (downloaded: number, total: number): number => {
  if (total <= 0 || total > 1e15) return 0;
  return Math.min(100, (downloaded / total) * 100);
};

export function statusText(status: string): string {
  const map: Record<string, string> = {
    queued: "排队中",
    resolving: "解析中",
    downloading: "下载中",
    paused: "已暂停",
    verifying: "校验中",
    completed: "已完成",
    failed: "失败",
  };
  return map[status] ?? status;
}
