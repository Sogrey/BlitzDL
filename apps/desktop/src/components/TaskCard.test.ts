import { describe, expect, it, beforeEach, afterEach, vi } from "vitest";
import { mount } from "@vue/test-utils";
import TaskCard from "./TaskCard.vue";
import { createTestI18n } from "../i18n/testing";
import type { Locale } from "../i18n";
import type { TaskInfo } from "../types";

function task(partial: Partial<TaskInfo> = {}): TaskInfo {
  return {
    id: 1,
    url: "https://example.com/file.zip",
    filename: "file.zip",
    output: "out/file.zip",
    status: "downloading",
    downloaded: 40,
    total: 100,
    speedBps: 1024,
    threads: 4,
    supportsRange: true,
    resumed: false,
    speedLimitBps: null,
    checksumAlgo: null,
    error: null,
    createdAt: 0,
    updatedAt: 0,
    finishedAt: null,
    chunks: [],
    segmentMode: false,
    ...partial,
  };
}

const mountCard = (
  taskDef: TaskInfo,
  locale: Locale = "zh-CN",
  extraProps: Record<string, unknown> = {},
) =>
  mount(TaskCard, {
    props: { task: taskDef, ...extraProps },
    global: { plugins: [createTestI18n(locale)] },
  });

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

describe("TaskCard — status rendering", () => {
  it("shows the localized status badge", () => {
    const w = mountCard(task({ status: "paused" }));
    expect(w.find(".badge").text()).toBe("已暂停");
  });

  it("switches the badge and tooltips with the UI language", () => {
    const w = mountCard(task({ status: "paused" }), "en-US");
    expect(w.find(".badge").text()).toBe("Paused");
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).toContain("Resume");
  });

  it("shows the resumed/断点续传 chip only for restored tasks", () => {
    // paused (not active) so the threads/checksum chips don't interfere
    const r = mountCard(task({ resumed: true, status: "paused" }));
    expect(r.find(".chip").text()).toBe("断点续传");
    const plain = mountCard(task({ resumed: false, status: "paused" }));
    expect(plain.findAll(".chip")).toHaveLength(0);
  });

  it("shows the error message for failed tasks", () => {
    const w = mountCard(task({ status: "failed", error: "HTTP 404" }));
    expect(w.text()).toContain("HTTP 404");
  });
});

describe("TaskCard — action buttons per state", () => {
  it("downloading: pause visible, resume hidden", () => {
    const w = mountCard(task());
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).toContain("暂停（保留进度）");
    expect(titles).not.toContain("继续");
  });

  it("paused: resume visible (继续), pause hidden", () => {
    const w = mountCard(task({ status: "paused" }));
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).toContain("继续");
    expect(titles).not.toContain("暂停（保留进度）");
  });

  it("failed: resume acts as retry", () => {
    const w = mountCard(task({ status: "failed" }));
    expect(w.findAll("button").map((b) => b.attributes("title"))).toContain("重试");
  });
});

describe("TaskCard — remove confirmation (two-click)", () => {
  it("first click arms confirmation, second click emits remove with files kept", async () => {
    const w = mountCard(task());
    const btn = w.find("button.remove");

    expect(btn.text()).toBe("✕");
    await btn.trigger("click");
    expect(btn.text()).toBe("确认");

    await btn.trigger("click");
    expect(w.emitted("remove")).toEqual([[1, false]]);
    // armed state resets after the second click
    expect(w.find("button.remove").text()).toBe("✕");
  });

  it("shift+first click arms 'delete files too' mode", async () => {
    const w = mountCard(task());
    await w.find("button.remove").trigger("click", { shiftKey: true });
    expect(w.find("button.remove").attributes("title")).toContain("与文件");
    await w.find("button.remove").trigger("click");
    expect(w.emitted("remove")).toEqual([[1, true]]);
  });

  it("confirmation disarms itself after 3s", async () => {
    const w = mountCard(task());
    await w.find("button.remove").trigger("click");
    expect(w.find("button.remove").text()).toBe("确认");
    vi.advanceTimersByTime(3100);
    await w.vm.$nextTick();
    expect(w.find("button.remove").text()).toBe("✕");
  });
});

describe("TaskCard — progress display", () => {
  it("shows downloaded/total and percentage for a byte-range task", () => {
    const w = mountCard(
      task({
        downloaded: 40,
        total: 100,
        chunks: [
          { index: 0, start: 0, end: 50, downloaded: 40 },
          { index: 1, start: 50, end: 100, downloaded: 0 },
        ],
      }),
    );
    expect(w.text()).toContain("40 B / 100 B");
    expect(w.find(".seg-pct").text()).toBe("40.0%");
  });

  it("unknown size: no percentage, placeholder instead", () => {
    const w = mountCard(
      task({ total: 1.8446744073709552e19, downloaded: 5 * 1024 * 1024 }),
    );
    expect(w.text()).toContain("大小未知");
    // no chunks were ever reported → no percentage readout at all
    expect(w.find(".seg-pct").exists()).toBe(false);
  });

  it("completed tasks hide the progress bar, percentage and segment strip (zero-info at 100%)", () => {
    const w = mountCard(
      task({
        status: "completed",
        downloaded: 100,
        total: 100,
        chunks: [
          { index: 0, start: 0, end: 50, downloaded: 50 },
          { index: 1, start: 50, end: 100, downloaded: 50 },
        ],
      }),
    );
    // bar / seg strip / seg toggle / percentage are all dropped for completed
    expect(w.find(".bar").exists()).toBe(false);
    expect(w.find(".seg-strip").exists()).toBe(false);
    expect(w.find(".seg-pct").exists()).toBe(false);
    expect(w.find(".seg-toggle").exists()).toBe(false);
    // size info line stays
    expect(w.text()).toContain("100 B / 100 B");
  });

  it("non-completed tasks still render the progress bar and percentage", () => {
    const w = mountCard(
      task({
        downloaded: 40,
        total: 100,
        chunks: [
          { index: 0, start: 0, end: 50, downloaded: 40 },
          { index: 1, start: 50, end: 100, downloaded: 0 },
        ],
      }),
    );
    expect(w.find(".bar").exists()).toBe(true);
    expect(w.find(".seg-strip").exists()).toBe(true);
    expect(w.find(".seg-pct").text()).toBe("40.0%");
  });

  it("emits pause / resume with the task id", async () => {
    const w = mountCard(task());
    await w.findAll("button").find((b) => b.attributes("title") === "暂停（保留进度）")!.trigger("click");
    expect(w.emitted("pause")).toEqual([[1]]);

    const w2 = mountCard(task({ status: "paused" }));
    await w2.findAll("button").find((b) => b.attributes("title") === "继续")!.trigger("click");
    expect(w2.emitted("resume")).toEqual([[1]]);
  });
});

describe("TaskCard — engine diagnostics line", () => {
  it("stays hidden when nothing happened (counters zero or absent)", () => {
    // The default task() helper omits the fields entirely — snapshots
    // written before the diagnostics existed restore exactly like this.
    const w = mountCard(task());
    expect(w.find(".diag").exists()).toBe(false);
    const zeroed = mountCard(
      task({ retries: 0, rescuePublished: 0, rescueHits: 0, accelDisabled: false }),
    );
    expect(zeroed.find(".diag").exists()).toBe(false);
  });

  it("renders retries / rescue / accel-off chips when counters are non-zero", () => {
    const w = mountCard(
      task({ retries: 3, rescuePublished: 5, rescueHits: 2, accelDisabled: true }),
    );
    expect(w.find(".diag").text()).toBe("重试 3 · 救援 2/5 · 加速已停");
    expect(w.find(".diag").attributes("title")).toContain("重试 3 次");
    expect(w.find(".diag").attributes("title")).toContain("命中 2 个");
  });

  it("failed tasks keep the diagnostics (explains why it failed)", () => {
    const w = mountCard(task({ status: "failed", retries: 4, error: "HTTP 500" }));
    expect(w.find(".diag").text()).toBe("重试 4");
  });

  it("accelDisabled alone still shows its chip", () => {
    const w = mountCard(task({ accelDisabled: true }));
    expect(w.find(".diag").text()).toBe("加速已停");
  });

  it("switches the diagnostics with the UI language", () => {
    const w = mountCard(
      task({ retries: 1, rescuePublished: 2, rescueHits: 1 }),
      "en-US",
    );
    expect(w.find(".diag").text()).toBe("Retries 1 · Rescue 1/2");
  });
});

describe("TaskCard — completed file actions", () => {
  const done = () => task({ status: "completed", chunks: [] });

  it("shows open / show-in-folder / save-as / redownload buttons on completed cards", () => {
    const w = mountCard(done());
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).toContain("打开");
    expect(titles).toContain("打开所在文件夹");
    expect(titles).toContain("另存为…");
    expect(titles).toContain("重新下载");
  });

  it("hides the file actions on non-completed cards", () => {
    const w = mountCard(task()); // downloading
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).not.toContain("打开");
    expect(titles).not.toContain("另存为…");
    expect(titles).not.toContain("重新下载");
  });

  it("hides the three file actions and shows a red tag when the file is missing, but keeps 重新下载", () => {
    const w = mountCard(done(), "zh-CN", { fileMissing: true });
    // three file actions are gone entirely (they would all be disabled anyway)
    const titles = w.findAll("button").map((b) => b.attributes("title"));
    expect(titles).not.toContain("打开");
    expect(titles).not.toContain("打开所在文件夹");
    expect(titles).not.toContain("另存为…");
    // red tag next to the filename
    expect(w.find(".missing-tag").text()).toBe("文件已删除");
    // 重新下载 still present and enabled
    const redl = w.findAll("button").find((b) => b.attributes("title") === "重新下载")!;
    expect(redl.exists()).toBe(true);
    expect(redl.attributes("disabled")).toBeUndefined();
  });

  it("emits openFile / showInFolder / saveAs / redownload with the task id", async () => {
    const w = mountCard(done());
    const byTitle = (title: string) =>
      w.findAll("button").find((b) => b.attributes("title") === title)!;
    await byTitle("打开").trigger("click");
    await byTitle("打开所在文件夹").trigger("click");
    await byTitle("另存为…").trigger("click");
    await byTitle("重新下载").trigger("click");
    expect(w.emitted("openFile")).toEqual([[1]]);
    expect(w.emitted("showInFolder")).toEqual([[1]]);
    expect(w.emitted("saveAs")).toEqual([[1]]);
    expect(w.emitted("redownload")).toEqual([[1]]);
  });
});

describe("TaskCard — delete hover menu (completed cards)", () => {
  const done = () => task({ status: "completed", chunks: [] });

  async function openHoverMenu() {
    const w = mountCard(done());
    await w.find("button.remove").trigger("mouseenter");
    vi.advanceTimersByTime(160);
    await w.vm.$nextTick();
    return w;
  }

  it("opens the delete menu after hovering the remove button for 150ms", async () => {
    const w = await openHoverMenu();
    expect(w.find(".menu").exists()).toBe(true);
    expect(w.findAll(".menu-item").map((b) => b.text())).toEqual([
      "仅删除任务",
      "删除任务和已下载文件",
    ]);
  });

  it("does not open before the intent delay elapses", async () => {
    const w = mountCard(done());
    await w.find("button.remove").trigger("mouseenter");
    vi.advanceTimersByTime(100);
    await w.vm.$nextTick();
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("completed with a missing file: hover delete menu offers only 仅删除任务 (file already gone)", async () => {
    const w = mountCard(done(), "zh-CN", { fileMissing: true });
    await w.find("button.remove").trigger("mouseenter");
    vi.advanceTimersByTime(160);
    await w.vm.$nextTick();
    expect(w.find(".menu").exists()).toBe(true);
    expect(w.findAll(".menu-item").map((b) => b.text())).toEqual(["仅删除任务"]);
  });

  it("点击「仅删除任务」直接执行并关闭菜单", async () => {
    const w = await openHoverMenu();
    await w.findAll(".menu-item")[0].trigger("click");
    expect(w.emitted("remove")).toEqual([[1, false]]);
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("删除文件项需要二次确认：第一次进入确认态，第二次才执行", async () => {
    const w = await openHoverMenu();
    const danger = w.findAll(".menu-item")[1];
    expect(danger.text()).toBe("删除任务和已下载文件");
    await danger.trigger("click");
    // armed: no emit yet, label switched, menu still open
    expect(w.emitted("remove")).toBeUndefined();
    expect(w.findAll(".menu-item")[1].text()).toBe("确认：同时删除文件");
    await w.findAll(".menu-item")[1].trigger("click");
    expect(w.emitted("remove")).toEqual([[1, true]]);
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("pointer leaving the hover menu closes it", async () => {
    const w = await openHoverMenu();
    await w.find(".menu").trigger("mouseleave");
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("clicking the remove button also toggles the menu (keyboard fallback)", async () => {
    const w = mountCard(done());
    await w.find("button.remove").trigger("click");
    expect(w.find(".menu").exists()).toBe(true);
    await w.find("button.remove").trigger("click");
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("non-completed cards keep the two-click confirm; no hover menu", async () => {
    const w = mountCard(task()); // downloading
    await w.find("button.remove").trigger("mouseenter");
    vi.advanceTimersByTime(160);
    await w.vm.$nextTick();
    expect(w.find(".menu").exists()).toBe(false);
    const btn = w.find("button.remove");
    await btn.trigger("click");
    expect(btn.text()).toBe("确认");
  });
});

describe("TaskCard — right-click context menu", () => {
  it("downloading: 暂停下载 / 取消下载（删除任务）/ 删除任务和已下载文件", async () => {
    const w = mountCard(task());
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    expect(w.findAll(".menu-item").map((b) => b.text())).toEqual([
      "暂停下载",
      "取消下载（删除任务）",
      "删除任务和已下载文件",
    ]);
    await w.findAll(".menu-item")[0].trigger("click");
    expect(w.emitted("pause")).toEqual([[1]]);
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("paused: 继续下载 replaces 暂停下载", async () => {
    const w = mountCard(task({ status: "paused" }));
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    const labels = w.findAll(".menu-item").map((b) => b.text());
    expect(labels).toContain("继续下载");
    expect(labels).not.toContain("暂停下载");
    await w.findAll(".menu-item")[0].trigger("click");
    expect(w.emitted("resume")).toEqual([[1]]);
  });

  it("failed: the state action is 重新下载（重试）", async () => {
    const w = mountCard(task({ status: "failed" }));
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    expect(w.findAll(".menu-item")[0].text()).toBe("重新下载（重试）");
  });

  it("paused/failed: 换源续传 item emits relink; other states never show it", async () => {
    const w = mountCard(task({ status: "paused" }));
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    const labels = w.findAll(".menu-item").map((b) => b.text());
    expect(labels).toContain("换源续传…");
    // relink sits right after the resume action, before the delete group.
    await w.findAll(".menu-item")[1].trigger("click");
    expect(w.emitted("relink")).toEqual([[1]]);

    const f = mountCard(task({ status: "failed" }));
    await f.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    expect(f.findAll(".menu-item").map((b) => b.text())).toContain("换源续传…");

    const d = mountCard(task()); // downloading
    await d.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    expect(d.findAll(".menu-item").map((b) => b.text())).not.toContain("换源续传…");
  });

  it("completed: file actions + redownload + delete options; save-as emits with the id", async () => {
    const w = mountCard(task({ status: "completed", chunks: [] }));
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    expect(w.findAll(".menu-item").map((b) => b.text())).toEqual([
      "打开",
      "打开所在文件夹",
      "另存为…",
      "重新下载",
      "仅删除任务",
      "删除任务和已下载文件",
    ]);
    expect(w.findAll(".menu-sep")).toHaveLength(1);
    await w.findAll(".menu-item")[3].trigger("click");
    expect(w.emitted("redownload")).toEqual([[1]]);
  });

  it("completed with a missing file: file actions hidden, only 重新下载 + 仅删除任务 in the menu", async () => {
    const w = mountCard(task({ status: "completed", chunks: [] }), "zh-CN", {
      fileMissing: true,
    });
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    // no "删除任务和已下载文件" — the file is already gone
    expect(w.findAll(".menu-item").map((b) => b.text())).toEqual([
      "重新下载",
      "仅删除任务",
    ]);
    const redl = w.findAll(".menu-item").find((b) => b.text() === "重新下载")!;
    expect(redl.attributes("disabled")).toBeUndefined();
  });

  it("Esc and clicking the backdrop close the menu", async () => {
    const w = mountCard(task());
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    await w.find(".menu").trigger("keydown", { key: "Escape" });
    expect(w.find(".menu").exists()).toBe(false);

    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    await w.find(".menu-backdrop").trigger("mousedown");
    expect(w.find(".menu").exists()).toBe(false);
  });

  it("a right-click context menu does not close on menu mouseleave", async () => {
    const w = mountCard(task());
    await w.find(".card").trigger("contextmenu", { clientX: 100, clientY: 100 });
    await w.find(".menu").trigger("mouseleave");
    expect(w.find(".menu").exists()).toBe(true);
  });
});
