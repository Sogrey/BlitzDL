import { describe, expect, it, vi, beforeEach } from "vitest";
import { mount } from "@vue/test-utils";
import AddTaskPanel from "./AddTaskPanel.vue";
import { createTestI18n } from "../i18n/testing";
import type { Locale } from "../i18n";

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
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "https://example.com/files/setup.exe",
    );
    expect(inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).toHaveProperty(
      "value",
      "setup.exe",
    );
  });

  it("ignores query strings and percent-decodes", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "https://example.com/d/%E6%8A%A5%E5%91%8A.pdf?token=abc&expires=1",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "报告.pdf",
    );
  });

  it("rewrites .m3u8 to .mp4 (HLS playlist becomes a video)", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "https://example.com/live/index.m3u8",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "index.mp4",
    );
  });

  it("leaves the name empty for directory-ish URLs (trailing slash)", async () => {
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "https://example.com/files/",
    );
    expect((inputByPlaceholder(w, "从链接自动识别，可修改")!.element as HTMLInputElement).value).toBe(
      "",
    );
  });

  it("does not overwrite a user-typed filename (touched flag)", async () => {
    const w = await mountPanel();
    const nameInput = inputByPlaceholder(w, "从链接自动识别，可修改")!;
    await nameInput.setValue("my-custom-name.zip");
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "https://example.com/other-name.zip",
    );
    // URL changes no longer replace the custom name
    expect((nameInput.element as HTMLInputElement).value).toBe("my-custom-name.zip");
  });

  it("prefills the URL from a deep link (initialUrl prop)", async () => {
    const w = await mountPanel({
      initialUrl: "https://example.com/deeplink.bin",
    });
    expect((inputByPlaceholder(w, "粘贴下载链接（http/https）")!.element as HTMLInputElement).value).toBe(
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
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue("ftp://example.com/x");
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
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
      "  https://example.com/file.zip  ",
    );
    await w
      .findAll("button")
      .find((b) => b.text().includes("开始下载"))!
      .trigger("click");
    await vi.waitFor(() => expect(w.emitted("added")).toBeTruthy());

    const call = invokeMock.mock.calls[0];
    expect(call[0]).toBe("add_task");
    const args = call[1].args;
    expect(args.url).toBe("https://example.com/file.zip");
    expect(args.outputDir).toBe("D:/Downloads");
    expect(args.filename).toBe("file.zip");
    expect(args.threads).toBe(8);
    expect(args.allowYtdlp).toBe(true);
    expect(w.emitted("close")).toBeTruthy();
  });

  it("surfaces backend errors without closing the dialog", async () => {
    invokeMock.mockRejectedValue("URL 不能为空");
    const w = await mountPanel();
    await inputByPlaceholder(w, "粘贴下载链接（http/https）")!.setValue(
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
    await inputByPlaceholder(w, "Paste a download link (http/https)")!.setValue(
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
    await inputByPlaceholder(w, "Paste a download link (http/https)")!.setValue(
      "https://example.com/file.zip",
    );
    await w.findAll("button").find((b) => b.text().includes("Start download"))!.trigger("click");
    // backend error is passed through verbatim (Rust side is not localized)
    await vi.waitFor(() => expect(w.text()).toContain("URL 不能为空"));
  });
});
