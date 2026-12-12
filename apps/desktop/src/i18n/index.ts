import { createI18n } from "vue-i18n";
import zhCN from "./zh-CN";
import enUS from "./en-US";

/** Supported UI locales. Rust-side logs stay Chinese regardless of the UI. */
export const LOCALES = ["zh-CN", "en-US"] as const;
export type Locale = (typeof LOCALES)[number];

export const DEFAULT_LOCALE: Locale = "zh-CN";
export const LOCALE_STORAGE_KEY = "blitzdl.locale";

/** `(key, params) => string` — the same signature useUpdater accepts. */
export type Translate = (key: string, named?: Record<string, unknown>) => string;

const messages = {
  "zh-CN": zhCN,
  "en-US": enUS,
};

export function isLocale(value: unknown): value is Locale {
  return typeof value === "string" && (LOCALES as readonly string[]).includes(value);
}

function getStorage(): Storage | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

/** First run: follow the OS language (Chinese → zh-CN, anything else → en-US). */
export function detectLocale(language?: string): Locale {
  const lang = language ?? (typeof navigator !== "undefined" ? navigator.language : "");
  return lang.toLowerCase().startsWith("zh") ? "zh-CN" : "en-US";
}

/** Stored preference wins; otherwise fall back to OS detection. */
export function loadLocale(): Locale {
  try {
    const stored = getStorage()?.getItem(LOCALE_STORAGE_KEY);
    if (isLocale(stored)) return stored;
  } catch {
    /* private mode / disabled storage: ignore */
  }
  return detectLocale();
}

/** Create an isolated i18n instance (the app uses the singleton below;
 * tests create their own so locale state never leaks between specs).
 * The `any` cast: our catalogs are plain nested string maps, but vue-i18n's
 * narrow LocaleMessage typing rejects a generic Record at compile time while
 * working perfectly at runtime (dynamic keys are also expected here). */
export function createAppI18n(locale: Locale = loadLocale()) {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const instance = createI18n({
    legacy: false,
    locale,
    fallbackLocale: DEFAULT_LOCALE,
    messages: messages as any,
    // Dynamic/unknown keys are expected (task statuses); stay quiet about them.
    missingWarn: false,
    fallbackWarn: false,
  });
  applyDocumentLang(locale);
  return instance;
}

export const i18n = createAppI18n();

/** `<html lang>` drives font/line-break hints in the webview. */
export function applyDocumentLang(locale: Locale): void {
  if (typeof document !== "undefined") document.documentElement.lang = locale;
}

/** Persist the choice so the next launch starts in the same language. */
export function persistLocale(locale: Locale): void {
  try {
    getStorage()?.setItem(LOCALE_STORAGE_KEY, locale);
  } catch {
    /* storage unavailable: language still applies for this session */
  }
  applyDocumentLang(locale);
}

/** The other supported locale — used by the one-click language toggle. */
export function otherLocale(current: string): Locale {
  return current === "zh-CN" ? "en-US" : "zh-CN";
}
