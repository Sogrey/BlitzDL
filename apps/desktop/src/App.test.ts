import { beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import App from "./App.vue";
import AddTaskPanel from "./components/AddTaskPanel.vue";
import TaskCard from "./components/TaskCard.vue";
import { createTestI18n } from "./i18n/testing";
import { DEFAULT_LOCALE, LOCALE_STORAGE_KEY } from "./i18n";
import type { TaskInfo } from "./types";

const invokeMock = vi.hoisted(() => vi.fn());
const listenMock = vi.hoisted(() => vi.fn());
const getVersionMock = vi.hoisted(() => vi.fn());
const dialogOpenMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: listenMock.mockResolvedValue(() => undefined),
}));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: getVersionMock }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: dialogOpenMock }));

/** Default happy-path backend: empty task list, no limit, default dir. */
function mockBackend(): void {
  invokeMock.mockImplementation((cmd: string) => {
    switch (cmd) {
      case "list_tasks":
        return Promise.resolve([]);
      case "global_limit":
        return Promise.resolve(null);
      case "default_download_dir":
        return Promise.resolve("D:/Downloads");
      case "browser_extension_path":
        return Promise.resolve(null);
      case "take_deep_link":
        return Promise.resolve(null);
      default:
        return Promise.resolve(null);
    }
  });
}

async function mountApp() {
  const wrapper = mount(App, {
    global: { plugins: [createTestI18n(DEFAULT_LOCALE)] },
  });
  await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith("list_tasks"));
  await wrapper.vm.$nextTick();
  return wrapper;
}

beforeEach(() => {
  invokeMock.mockReset();
  listenMock.mockReset().mockResolvedValue(() => undefined);
  getVersionMock.mockReset().mockResolvedValue("0.3.11");
  mockBackend();
  localStorage.clear();
});

describe("App — i18n", () => {
  it("renders Chinese chrome by default", async () => {
    const w = await mountApp();
    expect(w.find(".tagline").text()).toBe("多线程下载器");
    expect(w.find(".empty-title").text()).toBe("还没有下载任务");
    // statusbar placeholders interpolate counts
    expect(w.find(".statusbar").text()).toContain("共 0 项");
  });

  it("the globe button toggles the whole UI to English and persists it", async () => {
    const w = await mountApp();
    await w.find(".lang-btn").trigger("click");
    await w.vm.$nextTick();

    expect(w.find(".tagline").text()).toBe("Multi-threaded downloader");
    expect(w.find(".empty-title").text()).toBe("No downloads yet");
    expect(w.find(".statusbar").text()).toContain("0 total");
    // the button shows the *current* language's short code (title explains the switch)
    expect(w.find(".lang-btn").text()).toContain("EN");

    // the choice survives a restart (what loadLocale reads)
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en-US");

    // and toggles back
    await w.find(".lang-btn").trigger("click");
    await w.vm.$nextTick();
    expect(w.find(".tagline").text()).toBe("多线程下载器");
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("zh-CN");
  });

  it("localizes the global limit options (re-)render correctly per language", async () => {
    const w = await mountApp();
    const optText = () =>
      w.findAll("select option").map((o) => o.text());
    expect(optText()).toContain("不限速");
    await w.find(".lang-btn").trigger("click");
    await w.vm.$nextTick();
    expect(optText()).toContain("No limit");
    expect(optText()).toContain("1 MB/s"); // speed units are locale-neutral
  });
});

describe("App — new-download dialog queue", () => {
  /** Grab the header "新建下载" button. */
  function newDownloadButton(w: ReturnType<typeof mount>) {
    const btn = w.findAll("button").find((b) => b.text().includes("新建下载"));
    expect(btn, "新建下载 button must exist in the header").toBeTruthy();
    return btn!;
  }

  /** Capture the deep-link listener so the test can fire it manually. */
  async function mountWithDeepLinkCapture() {
    type DeepLinkCb = (e: { payload: string }) => void;
    let fire: DeepLinkCb | null = null;
    listenMock.mockImplementation(
      async (event: string, cb: DeepLinkCb) => {
        if (event === "deep-link-add") fire = cb;
        return () => undefined;
      },
    );
    const w = await mountApp();
    await vi.waitFor(() => expect(fire).toBeTruthy());
    return { w, fireDeepLink: (payload: string) => fire!({ payload }) };
  }

  it("manual 新建下载 opens the panel even when the deep-link queue is empty", async () => {
    const w = await mountApp();
    // Regression: v-if required a non-empty deep-link queue, so the
    // manual button was a silent no-op since v0.3.0.
    expect(w.findComponent(AddTaskPanel).exists()).toBe(false);
    await newDownloadButton(w).trigger("click");
    await w.vm.$nextTick();

    const panel = w.findComponent(AddTaskPanel);
    expect(panel.exists()).toBe(true);
    expect(panel.props("initialUrl")).toBe(""); // no pre-filled URL
  });

  it("closing the manual panel pops its slot; a queued deep link is served next", async () => {
    const { w, fireDeepLink } = await mountWithDeepLinkCapture();
    await newDownloadButton(w).trigger("click");
    await w.vm.$nextTick();
    expect(w.findComponent(AddTaskPanel).props("initialUrl")).toBe("");

    // Deep link arrives while the manual dialog is open: it queues up
    // behind the sentinel and must not hijack the current dialog.
    fireDeepLink("https://example.com/v.mp4");
    await w.vm.$nextTick();
    expect(w.findComponent(AddTaskPanel).props("initialUrl")).toBe("");

    // Close → the queued deep link is served immediately.
    w.findComponent(AddTaskPanel).vm.$emit("close");
    await w.vm.$nextTick();
    const next = w.findComponent(AddTaskPanel);
    expect(next.exists()).toBe(true);
    expect(next.props("initialUrl")).toBe("https://example.com/v.mp4");

    // Close again → queue drained, panel gone.
    next.vm.$emit("close");
    await w.vm.$nextTick();
    expect(w.findComponent(AddTaskPanel).exists()).toBe(false);
  });
});

describe("App — completed-task file actions", () => {
  /** Minimal completed TaskInfo; only fields App/TaskCard read matter. */
  function completedTask(id = 1, status: TaskInfo["status"] = "completed"): TaskInfo {
    return {
      id,
      url: "https://example.com/a.zip",
      filename: "a.zip",
      output: `C:/Downloads/a.zip`,
      status,
      downloaded: 100,
      total: 100,
      speedBps: 0,
      threads: 0,
      supportsRange: true,
      resumed: false,
      speedLimitBps: null,
      checksumAlgo: null,
      error: null,
      createdAt: 0,
      updatedAt: 0,
      finishedAt: 0,
      chunks: [],
      segmentMode: false,
    };
  }

  it("re-probes a missing file after redownload and re-enables actions", async () => {
    // Capture listeners by event name so the test can drive transitions.
    const handlers: Record<string, (e: { payload: unknown }) => void> = {};
    listenMock.mockImplementation(
      (event: string, cb: (e: { payload: unknown }) => void) => {
        handlers[event] = cb;
        return Promise.resolve(() => undefined);
      },
    );
    // The probe answers "missing" first, "exists" after the redownload.
    const existence: Array<boolean | null> = [false, true];
    invokeMock.mockImplementation((cmd: string) => {
      switch (cmd) {
        case "list_tasks":
          return Promise.resolve([completedTask()]);
        case "task_file_exists":
          return Promise.resolve(existence.shift() ?? true);
        default:
          return Promise.resolve(null);
      }
    });

    const w = await mountApp();
    const card = () => w.findComponent(TaskCard);
    // First probe: file gone → file actions hidden, only 重新下载 remains.
    await vi.waitFor(() => expect(card().props("fileMissing")).toBe(true));
    const opTitles = card().findAll("button.op").map((b) => b.attributes("title"));
    expect(opTitles).not.toContain("打开");
    expect(opTitles).not.toContain("打开所在文件夹");
    expect(opTitles).not.toContain("另存为…");
    expect(opTitles).toContain("重新下载");

    // Redownload runs: status leaves completed, then returns — the probe
    // must run again and clear the stale "missing" mark.
    const base = completedTask();
    const updated = handlers["task-updated"];
    expect(updated).toBeTypeOf("function");
    updated({ payload: { ...base, status: "downloading" } });
    await w.vm.$nextTick();
    updated({ payload: base });
    await vi.waitFor(() => expect(card().props("fileMissing")).toBe(false));
    expect(card().findAll("button.op")[0]?.attributes("disabled")).toBeUndefined();
  });

  it("hides the empty-state placeholder as soon as any task exists", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      switch (cmd) {
        case "list_tasks":
          return Promise.resolve([completedTask()]);
        default:
          return Promise.resolve(null);
      }
    });

    const w = await mountApp();
    expect(w.findComponent(TaskCard).exists()).toBe(true);
    // Regression: this used to be `v-else`, bound to the opError banner
    // (`v-if="opError"`) right above it — so "还没有下载任务" showed even
    // with a full list (v0.3.13..v0.3.16, 踩坑 #21).
    expect(w.find(".empty").exists()).toBe(false);
  });
});
