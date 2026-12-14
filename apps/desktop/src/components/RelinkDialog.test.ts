import { describe, expect, it, beforeEach, vi } from "vitest";
import { mount } from "@vue/test-utils";
import RelinkDialog from "./RelinkDialog.vue";
import { createTestI18n } from "../i18n/testing";
import type { TaskInfo } from "../types";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

function task(partial: Partial<TaskInfo> = {}): TaskInfo {
  return {
    id: 7,
    url: "https://origin.example/file.zip",
    filename: "file.zip",
    output: "D:/Downloads/file.zip",
    status: "paused",
    downloaded: 512,
    total: 1024,
    speedBps: 0,
    threads: 0,
    supportsRange: true,
    resumed: true,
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

function mountDialog(t: TaskInfo = task()) {
  return mount(RelinkDialog, {
    props: { task: t },
    global: { plugins: [createTestI18n("zh-CN")], stubs: { teleport: true } },
  });
}

function primary(w: ReturnType<typeof mount>) {
  return w.findAll("button").find((b) => b.classes().includes("primary"))!;
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe("RelinkDialog — 换源续传", () => {
  it("check-first flow: probe ok enables the confirm, which calls relink_task", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "probe_relink") {
        return Promise.resolve({ ok: true, reason: null, total: 1024, supportsRange: true });
      }
      return Promise.resolve(undefined); // relink_task
    });
    const w = mountDialog();
    await w.find("input").setValue("https://mirror.example/file.zip");

    // Step 1: probe (no relink_task yet).
    await primary(w).trigger("click");
    await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith("probe_relink", {
      id: 7,
      newUrl: "https://mirror.example/file.zip",
    }));
    expect(w.text()).toContain("检查通过：大小一致（1.00 KB）");

    // Step 2: explicit confirmation performs the switch.
    expect(primary(w).text()).toBe("确认换源");
    await primary(w).trigger("click");
    await vi.waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("relink_task", {
        id: 7,
        newUrl: "https://mirror.example/file.zip",
      }),
    );
    expect(w.emitted("done")).toEqual([[7]]);
    expect(w.emitted("close")).toBeTruthy();
  });

  it("a failed probe (size mismatch / no ranges) keeps the confirm disabled", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "probe_relink") {
        return Promise.resolve({
          ok: false,
          reason: "新源大小与原任务不一致（新 2048 / 原 1024），已拒绝",
          total: 2048,
          supportsRange: true,
        });
      }
      return Promise.resolve(undefined);
    });
    const w = mountDialog();
    await w.find("input").setValue("https://mirror.example/file.zip");
    await primary(w).trigger("click");
    await vi.waitFor(() => expect(w.text()).toContain("新源大小与原任务不一致"));
    expect(primary(w).attributes("disabled")).toBeDefined();
    expect(invokeMock.mock.calls.some((c) => c[0] === "relink_task")).toBe(false);
    expect(w.emitted("done")).toBeUndefined();
  });

  it("a missing checksum reminds the user; an existing one reassures", async () => {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "probe_relink"
        ? Promise.resolve({ ok: false, reason: "新源不支持断点续传（Range）", total: null, supportsRange: false })
        : Promise.resolve(undefined),
    );
    const w = mountDialog();
    await w.find("input").setValue("https://mirror.example/file.zip");
    await primary(w).trigger("click");
    await vi.waitFor(() => expect(w.text()).toContain("建议填写校验和"));

    const withSum = mountDialog(task({ checksumAlgo: "sha256" }));
    await withSum.find("input").setValue("https://mirror.example/file.zip");
    await primary(withSum).trigger("click");
    await vi.waitFor(() => expect(withSum.text()).toContain("已带 sha256 校验"));
  });
});
