/** Test helpers for i18n: isolated instances so locale state never leaks
 * between specs, plus a plain translator for composables. */
import { createAppI18n, type Locale, type Translate } from "./index";

export type TestI18n = ReturnType<typeof createAppI18n>;

export function createTestI18n(locale: Locale = "zh-CN"): TestI18n {
  return createAppI18n(locale);
}

/** `(key, params) => string`, matching the Translate type useUpdater takes. */
export function testTranslator(instance: TestI18n): Translate {
  return (key, named) => instance.global.t(key, (named ?? {}) as never);
}

export type { Locale, Translate };

