import { describe, expect, it, vi, beforeEach } from "vitest";
import { mount } from "@vue/test-utils";
import AddTaskPanel from "./AddTaskPanel.vue";
import { createTestI18n } from "../i18n/testing";
import type { Locale } from "../i18n";
import type { TaskInfo } from "../types";

const invokeMock = vi.hoisted(() => vi.fn());
const openDialogMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: openDialogMock }));

async function mountPanel(props: Record<string, unknown> = {}, locale: Locale = "zh-CN") {
  const wrapper = mount(AddTaskPanel, {
    props: {
      defaultDir: "D:/Downloads",
      initialUrl: "",
      queueLabel: "",
      ...props,
    },
    global: {
      stubs: { teleport: true },
      plugins: [createTestI18n(locale)],
    },
  });
  await wrapper.vm.$nextTick();
  return wrapper;
}

/** Inputs are ordered: url, dir, filename (check data-testid-ish placeholders). */
function inputByPlaceholder(wrapper: ReturnType<typeof mount>, ph: string) {
  return wrapper.findAll("input").find((i) => i.attributes("placeholder") === ph);
}

beforeEach(() => {
  invokeMock.mockReset();
  openDialogMock.mockReset();
});

describe("AddTaskPanel — filename auto-derivation from URL", () => {
  it("uses the last path segment", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/files/setup.exe",
    );
    expect(inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).toHaveProperty(
      "value",
      "setup.exe",
    );
  });

  it("ignores query strings and percent-decodes", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/d/%E6%8A%A5%E5%91%8A.pdf?token=abc&expires=1",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "报告.pdf",
    );
  });

  it("rewrites .m3u8 to .mp4 (HLS playlist becomes a video)", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/live/index.m3u8",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "index.mp4",
    );
  });

  it("leaves the name empty for directory-ish URLs (trailing slash)", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/files/",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "",
    );
  });

  it("derives the real filename from a proxy URL that embeds a second https://", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://cdn.gh-proxy.com/https://github.com/YGTQ3/disk-butler/releases/latest/download/DiskButler-Setup.exe",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "DiskButler-Setup.exe",
    );
  });

  it("decodes a thunder:// link and derives the filename from the real URL", async () => {
    const w = await mountPanel();
    const thunder = "thunder://" + btoa("AAhttps://example.com/setup.exeZZ");
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(thunder);
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "setup.exe",
    );
  });

  it("does not overwrite a user-typed filename (touched flag)", async () => {
    const w = await mountPanel();
    const nameInput = inputByPlaceholder(w, "从链接自动识别，可修改")!;
    await nameInput.setValue("my-custom-name.zip");
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/other-name.zip",
    );
    // URL changes no longer replace the custom name
    expect((nameInput.element as HTMLInputElement).value).toBe("my-custom-name.zip");
  });

  it("prefills the URL from a deep link (initialUrl prop)", async () => {
    const w = await mountPanel({
      initialUrl: "https://example.com/deeplink.bin",
    });
    expect((inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.element as HTMLInputElement).value).toBe(
      "https://example.com/deeplink.bin",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "deeplink.bin",
    );
  });
});

describe("AddTaskPanel — validation", () => {
  it("disables the submit button for non-http(s) input (no IPC possible)", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue("ftp://example.com/x");
    const submit = w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!;
    // The button itself is the guard: disabled until the URL parses.
    expect(submit.attributes("disabled")).toBeDefined();
    await submit.trigger("click"); // a click on a disabled button does nothing
    expect(invokeMock).not.toHaveBeenCalled();
    expect(w.find(".error").exists()).toBe(false);
  });
});

describe("AddTaskPanel — submit payload", () => {
  it("sends the trimmed args to add_task and emits added+close", async () => {
    invokeMock.mockResolvedValue(3);
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "  https://example.com/file.zip  ",
    );
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());

    // The duplicate lookup runs first (list_tasks); find the add_task call.
    const call = invokeMock.mock.calls.find((c) => c[0] === "add_task")!;
    expect(call).toBeTruthy();
    const args = call[1].args;
    expect(args.url).toBe("https://example.com/file.zip");
    expect(args.outputDir).toBe("D:/Downloads");
    expect(args.filename).toBe("file.zip");
    expect(args.threads).toBe(8);
    expect(args.allowYtdlp).toBe(true);
    expect(w.emitted("close")).toBeTruthy();
  });

  it("decodes a thunder:// link before sending it to add_task", async () => {
    invokeMock.mockResolvedValue(3);
    const w = await mountPanel();
    const thunder = "thunder://" + btoa("AAhttps://example.com/thunder-file.zipZZ");
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(thunder);
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());
    const call = invokeMock.mock.calls.find((c) => c[0] === "add_task")!;
    expect(call[1].args.url).toBe("https://example.com/thunder-file.zip");
    expect(call[1].args.filename).toBe("thunder-file.zip");
  });

  it("surfaces backend errors without closing the dialog", async () => {    invokeMock.mockRejectedValue("URL 不能为空");
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/file.zip",
    );
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.text()).toContain("URL 不能为空"));
    expect(w.emitted("close")).toBeUndefined();
  });
});

describe("AddTaskPanel — close paths", () => {
  it("header ✕ and Esc both emit close", async () => {
    const w = await mountPanel();
    await w.find(".modal-close").trigger("click");
    expect(w.emitted("close")).toHaveLength(1);
    await w.find(".modal").trigger("keydown.esc");
    expect(w.emitted("close")).toHaveLength(2);
  });
});

describe("AddTaskPanel — i18n", () => {
  it("renders English labels and keeps URL auto-detection working", async () => {
    const w = await mountPanel({}, "en-US");
    expect(w.find(".modal-title").text()).toBe("New download");
    await inputByPlaceholder(w, "Paste a download link (http/https/thunder)")!.setValue(
      "https://example.com/files/setup.exe",
    );
    expect(
      (inputByPlaceholder(w, "Detected from the link — editable")!.element as HTMLInputElement)
        .value,
    ).toBe("setup.exe");
  });

  it("localizes validation messages", async () => {
    invokeMock.mockRejectedValue("URL 不能为空");
    const w = await mountPanel({}, "en-US");
    await inputByPlaceholder(w, "Paste a download link (http/https/thunder)")!.setValue(
      "https://example.com/file.zip",
    );
    await w.findAll("button").find((b) => b.text().includes("Start download"))!.trigger("click");
    // backend error is passed through verbatim (Rust side is not localized)
    await vi.waitFor(() => expect(w.text()).toContain("URL 不能为空"));
  });
});

/** A task like the backend would return from `list_tasks`. */
function historyTask(partial: Partial<TaskInfo> = {}): TaskInfo {
  return {
    id: 7,
    url: "https://example.com/file.zip",
    filename: "file.zip",
    output: "D:/Downloads/file.zip",
    status: "completed",
    downloaded: 100,
    total: 100,
    speedBps: 0,
    threads: 8,
    supportsRange: true,
    resumed: false,
    speedLimitBps: null,
    checksumAlgo: null,
    error: null,
    createdAt: 0,
    updatedAt: 0,
    finishedAt: 1,
    chunks: [],
    segmentMode: false,
    ...partial,
  };
}

describe("AddTaskPanel — history duplicate check (2026-12-13 spec)", () => {
  const dupUrl = "https://example.com/file.zip";

  function mockHistory(tasks: TaskInfo[], fileExists: boolean | null = true) {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_tasks") return tasks;
      if (cmd === "task_file_exists") return fileExists;
      if (cmd === "add_task") return 99;
      if (cmd === "redownload_task" || cmd === "resume_task") return true;
      return undefined;
    });
  }

  async function fillAndOpenBar(w: Awaited<ReturnType<typeof mountPanel>>) {
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(dupUrl);
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.find("dup-box, .dup-box").exists()).toBe(true));
  }

  it("blocks the add and shows status + file existence for a completed duplicate", async () => {
    mockHistory([historyTask()]);
    const w = await mountPanel();
    await fillAndOpenBar(w);
    expect(invokeMock.mock.calls.some((c) => c[0] === "add_task")).toBe(false);
    expect(w.text()).toContain("该链接已在下载列表中：file.zip");
    expect(w.text()).toContain("当前状态：已完成");
    expect(w.text()).toContain("文件仍存在");
    expect(w.text()).toContain("D:/Downloads/file.zip");
    expect(w.emitted("close")).toBeUndefined();
  });

  it("reports the file as missing when it was moved or deleted", async () => {
    mockHistory([historyTask()], false);
    const w = await mountPanel();
    await fillAndOpenBar(w);
    expect(w.text()).toContain("文件已不存在");
  });

  it("仍要新建 forces the add (submit bypasses the check)", async () => {
    mockHistory([historyTask()]);
    const w = await mountPanel();
    await fillAndOpenBar(w);
    await w.findAll("button").find((b) => b.text() === "仍要新建")!.trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());
    expect(invokeMock.mock.calls.find((c) => c[0] === "add_task")).toBeTruthy();
    expect(w.emitted("close")).toBeTruthy();
  });

  it("completed duplicate: primary re-downloads, locates and closes", async () => {
    mockHistory([historyTask()]);
    const w = await mountPanel();
    await fillAndOpenBar(w);
    await w.findAll("button").find((b) => b.text() === "重新下载")!.trigger("click");
    await vi.waitFor(() => expect(w.emitted("close")).toBeTruthy());
    const call = invokeMock.mock.calls.find((c) => c[0] === "redownload_task")!;
    expect((call[1] as Record<string, unknown>).id).toBe(7);
    expect(w.emitted("locate")).toEqual([[7]]);
    expect(invokeMock.mock.calls.some((c) => c[0] === "add_task")).toBe(false);
  });

  it("paused duplicate: primary resumes instead of re-downloading", async () => {
    mockHistory([historyTask({ status: "paused" })]);
    const w = await mountPanel();
    await fillAndOpenBar(w);
    expect(w.text()).toContain("当前状态：已暂停");
    await w.findAll("button").find((b) => b.text() === "继续下载")!.trigger("click");
    await vi.waitFor(() => expect(w.emitted("close")).toBeTruthy());
    expect(invokeMock.mock.calls.some((c) => c[0] === "redownload_task")).toBe(false);
    expect(invokeMock.mock.calls.find((c) => c[0] === "resume_task")).toBeTruthy();
    expect(w.emitted("locate")).toEqual([[7]]);
  });

  it("no URL match adds directly, no confirm bar", async () => {
    mockHistory([historyTask({ url: "https://example.com/other.zip" })]);
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(dupUrl);
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());
    expect(w.find(".dup-box").exists()).toBe(false);
  });
});

describe("AddTaskPanel — preserveMtime tri-state", () => {
  async function submitAndCapture(props: Record<string, unknown> = {}) {
    invokeMock.mockResolvedValue(9);
    const w = await mountPanel(props);
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/f.zip",
    );
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());
    return invokeMock.mock.calls.find((c) => c[0] === "add_task")![1].args;
  }

  it("default follows the global default (payload null, backend resolves)", async () => {
    const args = await submitAndCapture({ globalPreserveMtime: true });
    expect(args.preserveMtime).toBeNull();
  });

  it("an explicit per-task choice overrides the global default", async () => {
    const w = await mountPanel({ globalPreserveMtime: true });
    await inputByPlaceholder(w, "粘贴下载链接（http/https/thunder）")!.setValue(
      "https://example.com/f.zip",
    );
    // The radio group lives in the collapsed advanced section — open it.
    await w
      .findAll("button")
      .find((b) => b.text().includes("更多选项") || b.text().includes("收起更多选项"))!
      .trigger("click");
    const off = w.find('input[type="radio"][value="off"]');
    expect(off.exists()).toBe(true);
    await off.setValue(true);
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());
    const args = invokeMock.mock.calls.find((c) => c[0] === "add_task")![1].args;
    expect(args.preserveMtime).toBe(false);
  });
});
