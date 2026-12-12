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

const mountCard = (taskDef: TaskInfo, locale: Locale = "zh-CN") =>
  mount(TaskCard, {
    props: { task: taskDef },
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

  it("emits pause / resume with the task id", async () => {
    const w = mountCard(task());
    await w.findAll("button").find((b) => b.attributes("title") === "暂停（保留进度）")!.trigger("click");
    expect(w.emitted("pause")).toEqual([[1]]);

    const w2 = mountCard(task({ status: "paused" }));
    await w2.findAll("button").find((b) => b.attributes("title") === "继续")!.trigger("click");
    expect(w2.emitted("resume")).toEqual([[1]]);
  });
});
