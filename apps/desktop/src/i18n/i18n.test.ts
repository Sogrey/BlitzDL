import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import zhCN from "./zh-CN";
import enUS from "./en-US";
import {
  LOCALE_STORAGE_KEY,
  detectLocale,
  loadLocale,
  otherLocale,
  persistLocale,
} from "./index";
import { createTestI18n, testTranslator } from "./testing";

/** Flatten nested message objects into dotted key → value pairs. */
function flatten(obj: Record<string, unknown>, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object") Object.assign(out, flatten(v as Record<string, unknown>, key));
    else out[key] = String(v);
  }
  return out;
}

/** Placeholder names used by a message, e.g. "{count} total" → ["count"]. */
function placeholders(message: string): string[] {
  return [...message.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
}

const zh = flatten(zhCN as unknown as Record<string, unknown>);
const en = flatten(enUS as unknown as Record<string, unknown>);

describe("message catalogs", () => {
  it("zh-CN and en-US expose exactly the same key set", () => {
    expect(Object.keys(en).sort()).toEqual(Object.keys(zh).sort());
  });

  it("has no empty translations", () => {
    for (const catalog of [zh, en]) {
      for (const [key, value] of Object.entries(catalog)) {
        expect(value.trim(), `empty message for ${key}`).not.toBe("");
      }
    }
  });

  it("uses the same interpolation placeholders in both languages", () => {
    for (const key of Object.keys(zh)) {
      expect(placeholders(en[key]), `placeholder mismatch for ${key}`).toEqual(
        placeholders(zh[key]),
      );
    }
  });
});

describe("locale detection", () => {
  it("follows a Chinese OS language to zh-CN", () => {
    expect(detectLocale("zh-CN")).toBe("zh-CN");
    expect(detectLocale("zh-Hans-CN")).toBe("zh-CN");
    expect(detectLocale("zh-TW")).toBe("zh-CN");
  });

  it("falls back to en-US for anything else (unknown or missing)", () => {
    expect(detectLocale("en-US")).toBe("en-US");
    expect(detectLocale("de-DE")).toBe("en-US");
    expect(detectLocale("")).toBe("en-US");
  });
});

describe("persistence", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  afterEach(() => {
    localStorage.clear();
  });

  it("stored preference wins over OS detection", () => {
    localStorage.setItem(LOCALE_STORAGE_KEY, "en-US");
    expect(loadLocale()).toBe("en-US");
  });

  it("ignores a corrupt stored value and detects instead", () => {
    localStorage.setItem(LOCALE_STORAGE_KEY, "klingon");
    expect(loadLocale()).toBe(detectLocale());
  });

  it("persistLocale writes the choice and updates <html lang>", () => {
    persistLocale("en-US");
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");
  });

  it("persisting the app's toggle path: locale + storage move together", () => {
    // same operations App.vue's language button performs (see App.test.ts
    // for the end-to-end component path)
    const en = createTestI18n();
    en.global.locale.value = "en-US";
    persistLocale("en-US");
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en-US");
    expect(en.global.t("status.paused")).toBe("Paused");

    const zht = createTestI18n("en-US");
    zht.global.locale.value = "zh-CN";
    expect(zht.global.t("status.paused")).toBe("已暂停");
  });

  it("survives storage that throws (private mode)", () => {
    const spy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    try {
      expect(loadLocale()).toBe(detectLocale());
    } finally {
      spy.mockRestore();
    }
  });

  it("otherLocale toggles between the two supported locales", () => {
    expect(otherLocale("zh-CN")).toBe("en-US");
    expect(otherLocale("en-US")).toBe("zh-CN");
    expect(otherLocale("fr-FR")).toBe("zh-CN"); // anything not English → Chinese
  });
});

describe("translating", () => {
  it("renders Chinese and English for the same key", () => {
    const zhI18n = createTestI18n("zh-CN");
    const enI18n = createTestI18n("en-US");
    expect(zhI18n.global.t("app.statusbar.total", { count: 3 })).toBe("共 3 项");
    expect(enI18n.global.t("app.statusbar.total", { count: 3 })).toBe("3 total");
  });

  it("interpolates every documented param", () => {
    const enI18n = createTestI18n("en-US");
    expect(
      enI18n.global.t("app.update.available", { version: "2.0.0", current: "1.0.0" }),
    ).toBe("New version v2.0.0 available (current v1.0.0)");
    expect(enI18n.global.t("task.threadsChip", { count: 8 })).toBe("8 threads");
  });

  it("falls back to the raw key for unknown messages (defensive)", () => {
    const enI18n = createTestI18n("en-US");
    expect(enI18n.global.t("no.such.key")).toBe("no.such.key");
  });

  it("testTranslator can drive composables without a component context", () => {
    const t = testTranslator(createTestI18n("en-US"));
    expect(t("task.resume")).toBe("Resume");
    expect(t("task.threadsChip", { count: 2 })).toBe("2 threads");
  });
});
