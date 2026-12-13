import { beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import App from "./App.vue";
import { createTestI18n } from "./i18n/testing";
import { DEFAULT_LOCALE, LOCALE_STORAGE_KEY } from "./i18n";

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
