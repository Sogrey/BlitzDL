import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import { ref } from "vue";

const checkMock = vi.hoisted(() => vi.fn());
const exitMock = vi.hoisted(() => vi.fn());
const relaunchMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-updater", () => ({ check: checkMock }));
vi.mock("@tauri-apps/plugin-process", () => ({
  exit: exitMock,
  relaunch: relaunchMock,
}));

import { useUpdater } from "./useUpdater";
import { createTestI18n, testTranslator } from "../i18n/testing";
import type { Locale } from "../i18n";

function makeUpdater(locale: Locale = "zh-CN") {
  const appVersion = ref("1.2.3");
  const t = testTranslator(createTestI18n(locale));
  const u = useUpdater(appVersion, t);
  return { appVersion, ...u };
}

/** Drive the fake timers one full second per tick. */
function tickSeconds(n: number) {
  vi.advanceTimersByTime(n * 1000);
}

beforeEach(() => {
  vi.useFakeTimers();
  checkMock.mockReset();
  exitMock.mockReset();
  relaunchMock.mockReset();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

describe("checkForUpdate — silent (startup auto-check)", () => {
  it("shows nothing when already up to date", async () => {
    checkMock.mockResolvedValue(null);
    const u = makeUpdater();
    await u.checkForUpdate(true);
    expect(u.updState.value).toBe("idle");
    expect(u.updMsg.value).toBe("");
  });

  it("shows nothing when the endpoint fails", async () => {
    checkMock.mockRejectedValue(new Error("offline"));
    const u = makeUpdater();
    await u.checkForUpdate(true);
    expect(u.updState.value).toBe("idle");
    expect(u.updMsg.value).toBe("");
    expect(u.updCountdown.value).toBe(0);
  });

  it("shows the banner when an update exists (the one silent case that surfaces)", async () => {
    checkMock.mockResolvedValue({ version: "2.0.0" });
    const u = makeUpdater();
    await u.checkForUpdate(true);
    expect(u.updState.value).toBe("available");
    expect(u.updMsg.value).toContain("发现新版本");
    expect(u.updMsg.value).toContain("2.0.0");
    // available never auto-closes
    tickSeconds(30);
    expect(u.updState.value).toBe("available");
    expect(u.updCountdown.value).toBe(0);
  });
  it("renders the banner in English when that is the UI language", async () => {
    checkMock.mockResolvedValue({ version: "2.0.0" });
    const u = makeUpdater("en-US");
    await u.checkForUpdate(true);
    expect(u.updState.value).toBe("available");
    expect(u.updMsg.value).toBe("New version v2.0.0 available (current v1.2.3)");
  });
});

describe("checkForUpdate — manual (version button click)", () => {
  it("flashes checking, then latest with a 5s countdown that closes it", async () => {
    checkMock.mockResolvedValue(null);
    const u = makeUpdater();
    const p = u.checkForUpdate(false);
    expect(u.updState.value).toBe("checking");
    expect(u.updMsg.value).toBe("正在检查更新…");
    await p;
    expect(u.updState.value).toBe("latest");
    expect(u.updMsg.value).toBe("已是最新版本 v1.2.3");
    expect(u.updCountdown.value).toBe(5);

    tickSeconds(1);
    expect(u.updCountdown.value).toBe(4);
    tickSeconds(4);
    expect(u.updState.value).toBe("idle");
    expect(u.updMsg.value).toBe("");
    expect(u.updCountdown.value).toBe(0);
  });

  it("shows an error with a countdown when the check fails", async () => {
    checkMock.mockRejectedValue(new Error("boom"));
    const u = makeUpdater();
    await u.checkForUpdate(false);
    expect(u.updState.value).toBe("error");
    expect(u.updMsg.value).toContain("检查更新失败");
    expect(u.updCountdown.value).toBe(5);
    tickSeconds(5);
    expect(u.updState.value).toBe("idle");
  });

  it("ignores a second concurrent check while one is in flight", async () => {
    let resolveCheck!: (v: unknown) => void;
    checkMock.mockReturnValue(new Promise((r) => (resolveCheck = r)));
    const u = makeUpdater();
    const first = u.checkForUpdate(false);
    await u.checkForUpdate(false); // must bail immediately
    expect(checkMock).toHaveBeenCalledTimes(1);
    resolveCheck(null);
    await first;
    expect(u.updState.value).toBe("latest");
  });

  it("a new check cancels a running countdown (no zombie auto-close)", async () => {
    checkMock.mockResolvedValueOnce(null); // → latest, countdown starts
    const u = makeUpdater();
    await u.checkForUpdate(false);
    expect(u.updCountdown.value).toBe(5);

    tickSeconds(2); // 3s left on the "latest" banner
    checkMock.mockResolvedValueOnce({ version: "9.9.9" }); // → available
    await u.checkForUpdate(false);
    tickSeconds(60); // old timer must NOT close the "available" banner
    expect(u.updState.value).toBe("available");
    expect(u.updMsg.value).toContain("9.9.9");
  });
});

describe("dismissUpdate", () => {
  it("clears banner + countdown immediately", async () => {
    checkMock.mockResolvedValue(null);
    const u = makeUpdater();
    await u.checkForUpdate(false);
    expect(u.updCountdown.value).toBe(5);
    u.dismissUpdate();
    expect(u.updState.value).toBe("idle");
    expect(u.updMsg.value).toBe("");
    tickSeconds(10); // cancel must have removed the timer for real
    expect(u.updState.value).toBe("idle");
  });
});

describe("installUpdate", () => {
  it("does nothing without a pending update", async () => {
    const u = makeUpdater();
    await u.installUpdate();
    expect(u.updState.value).toBe("idle");
    expect(exitMock).not.toHaveBeenCalled();
  });

  it("happy path on Windows: exit(0) after the install (NSIS must own the exe)", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 Windows NT 10.0" });
    try {
      const downloader = vi.fn(
        (cb: (ev: { event: string; data?: { contentLength?: number; chunkLength?: number } }) => void) => {
          cb({ event: "Started", data: { contentLength: 100 } } as never);
          cb({ event: "Progress", data: { chunkLength: 40 } } as never);
          cb({ event: "Progress", data: { chunkLength: 60 } } as never);
          cb({ event: "Finished", data: {} } as never);
        },
      );
      checkMock.mockResolvedValue({
        version: "2.0.0",
        downloadAndInstall: downloader,
      });
      const u = makeUpdater();
      await u.checkForUpdate(false);
      await u.installUpdate();
      // downloader was synchronous: Started+40+60+Finished already applied
      expect(u.updPct.value).toBe(100);
      expect(u.updMsg.value).toContain("安装中");
      expect(exitMock).not.toHaveBeenCalled(); // 900ms grace not elapsed yet
      vi.advanceTimersByTime(900);
      expect(exitMock).toHaveBeenCalledWith(0);
      expect(relaunchMock).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("non-Windows: relaunch instead of exit", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 Macintosh" });
    try {
      checkMock.mockResolvedValue({
        version: "2.0.0",
        downloadAndInstall: vi.fn(),
      });
      const u = makeUpdater();
      await u.checkForUpdate(false);
      await u.installUpdate();
      expect(u.updMsg.value).toContain("正在重启");
      vi.advanceTimersByTime(900);
      expect(relaunchMock).toHaveBeenCalled();
      expect(exitMock).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("download failure lands in error state (no exit/relaunch)", async () => {
    vi.stubGlobal("navigator", { userAgent: "Windows" });
    try {
      checkMock.mockResolvedValue({
        version: "2.0.0",
        downloadAndInstall: vi.fn(() => Promise.reject(new Error("net down"))),
      });
      const u = makeUpdater();
      await u.checkForUpdate(false);
      await u.installUpdate();
      expect(u.updState.value).toBe("error");
      expect(u.updMsg.value).toContain("更新失败");
      vi.advanceTimersByTime(5000);
      expect(exitMock).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("destroy", () => {
  it("stops the countdown timer (unmount path)", async () => {
    checkMock.mockResolvedValue(null);
    const u = makeUpdater();
    await u.checkForUpdate(false);
    u.destroy();
    expect(u.updCountdown.value).toBe(0);
    tickSeconds(60);
    expect(u.updState.value).toBe("latest"); // banner kept, timer gone
    // (App.vue unmounts with it anyway — the point is no dangling interval.)
  });
});
