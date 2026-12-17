import { ref, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { exit, relaunch } from "@tauri-apps/plugin-process";
import type { Translate } from "../i18n";

/** Self-update UX state machine, extracted from App.vue for testability.
 *
 * States:
 *  idle        — nothing showing
 *  checking    — a check is in flight (banner only for manual clicks)
 *  latest      — up to date (manual clicks only; auto-closes after 5s)
 *  available   — an update exists, stays until the user acts
 *  downloading — download/install in flight
 *  error       — check or install failed (manual clicks only; auto-closes)
 *
 * The startup auto-check is `silent`: no "checking…" flash, and `latest` or
 * an unreachable endpoint shows NOTHING — the banner only appears when an
 * update actually exists. Manual clicks always show full feedback.
 *
 * Failures remember which half broke (`updErrorStage`): a failed check is a
 * 5s FYI that closes itself, while a failed download is actionable — the
 * user needs time to hit "retry" or "manual download", so that banner stays
 * put until they act on it. This matters: on 2026-12-17 the release manifest
 * pointed at a mirror domain that had gone NXDOMAIN, and a self-closing
 * "更新失败" banner left the user with nothing but a dead end.
 */

/** "Already latest" / "check failed" is pure FYI — nobody wants it parked
 * above the task list forever. Show a countdown then close it ourselves. */
const LATEST_BANNER_SECONDS = 5;

/** Delay before handing control to the OS installer / relaunching, so the
 * "installing…" banner has time to paint. */
const POST_INSTALL_DELAY_MS = 900;

/** Translation function injected by the caller (components pass `useI18n().t`,
 * tests pass a plain translator) — keeps this state machine UI-free and
 * switchable per language. The type lives in ../i18n. */

export function useUpdater(appVersion: Ref<string>, t: Translate) {
  const updState = ref<
    "idle" | "checking" | "latest" | "available" | "downloading" | "error"
  >("idle");
  const updMsg = ref("");
  const updCountdown = ref(0);
  const updPct = ref(0);
  /** Which half of the flow produced the current error banner. Drives what
   * "retry" re-runs and whether the banner auto-closes. */
  const updErrorStage = ref<"check" | "install" | null>(null);
  let pendingUpdate: Update | null = null;
  let bannerTimer: ReturnType<typeof setInterval> | null = null;

  function cancelBannerCountdown(): void {
    if (bannerTimer !== null) {
      clearInterval(bannerTimer);
      bannerTimer = null;
    }
    updCountdown.value = 0;
  }

  function startBannerCountdown(): void {
    cancelBannerCountdown();
    updCountdown.value = LATEST_BANNER_SECONDS;
    bannerTimer = setInterval(() => {
      updCountdown.value -= 1;
      if (updCountdown.value <= 0) {
        bannerTimer && clearInterval(bannerTimer);
        bannerTimer = null;
        // State may have moved on (e.g. user clicked the version button
        // again mid-countdown and a new banner took over) — only clear if
        // still ours.
        if (
          (updState.value === "latest" || updState.value === "error") &&
          updMsg.value
        ) {
          dismissUpdate();
        }
      }
    }, 1000);
  }

  function dismissUpdate(): void {
    cancelBannerCountdown();
    updState.value = "idle";
    updMsg.value = "";
    updErrorStage.value = null;
  }

  async function checkForUpdate(silent = false): Promise<void> {
    if (updState.value === "checking" || updState.value === "downloading")
      return;
    // A new check supersedes whatever banner (and countdown) is showing.
    cancelBannerCountdown();
    updErrorStage.value = null;
    updState.value = "checking";
    if (!silent) updMsg.value = t("app.update.checking");
    try {
      const update = await check();
      if (!update) {
        updState.value = "idle";
        if (!silent) {
          updState.value = "latest";
          updMsg.value = t("app.update.latest", { version: appVersion.value });
          startBannerCountdown();
        }
        return;
      }
      pendingUpdate = update;
      updState.value = "available";
      updMsg.value = t("app.update.available", {
        version: update.version,
        current: appVersion.value,
      });
    } catch (e) {
      updState.value = "idle";
      if (!silent) {
        updState.value = "error";
        updErrorStage.value = "check";
        updMsg.value = t("app.update.checkFailed", { error: String(e) });
        startBannerCountdown();
      }
    }
  }

  async function installUpdate(): Promise<void> {
    if (!pendingUpdate) return;
    // Retrying after a failed download: this banner is ours to clear.
    cancelBannerCountdown();
    updErrorStage.value = null;
    updState.value = "downloading";
    updMsg.value = t("app.update.downloading");
    updPct.value = 0;
    let total = 0;
    let got = 0;
    try {
      await pendingUpdate.downloadAndInstall((ev) => {
        if (ev.event === "Started") {
          total = ev.data.contentLength ?? 0;
        } else if (ev.event === "Progress") {
          got += ev.data.chunkLength;
          if (total > 0)
            updPct.value = Math.min(100, Math.round((got / total) * 100));
          updMsg.value = t("app.update.downloadingPct", { percent: updPct.value });
        } else if (ev.event === "Finished") {
          updMsg.value = t("app.update.downloaded");
        }
      });
      // Windows: the passive NSIS installer must be able to replace
      // blitzdl-desktop.exe, so this process has to go. Quitting here
      // (instead of relaunching) is what stops the "Error opening file for
      // writing" dialog; the installer starts the app again when done.
      // macOS/Linux: the updater replaces the bundle and needs a restart.
      if (isWindows()) {
        updState.value = "downloading";
        updMsg.value = t("app.update.installing");
        setTimeout(() => {
          void exit(0);
        }, POST_INSTALL_DELAY_MS);
      } else {
        updMsg.value = t("app.update.restarting");
        setTimeout(() => {
          void relaunch();
        }, POST_INSTALL_DELAY_MS);
      }
    } catch (e) {
      updState.value = "error";
      // No countdown: a failed download needs a user decision (retry or
      // fetch it manually), not a banner that vanishes mid-read.
      updErrorStage.value = "install";
      updMsg.value = t("app.update.failed", { error: String(e) });
    }
  }

  /** Re-run whatever failed: a failed check repeats the check, a failed
   * download repeats the download (same update object, fresh connection). */
  async function retryUpdate(): Promise<void> {
    if (updErrorStage.value === "install" && pendingUpdate) {
      await installUpdate();
      return;
    }
    await checkForUpdate(false);
  }

  /** Manual escape hatch — opens the release page in the default browser. */
  async function openReleasesPage(): Promise<void> {
    try {
      await invoke("open_releases_page");
    } catch (e) {
      updState.value = "error";
      updErrorStage.value = "install";
      updMsg.value = t("app.update.openFailed", { error: String(e) });
    }
  }

  /** Release timers (component unmount). */
  function destroy(): void {
    cancelBannerCountdown();
  }

  return {
    updState,
    updMsg,
    updPct,
    updCountdown,
    updErrorStage,
    checkForUpdate,
    installUpdate,
    retryUpdate,
    openReleasesPage,
    dismissUpdate,
    destroy,
  };
}

/** Platform check kept in one place so tests can stub it. */
export function isWindows(): boolean {
  return typeof navigator !== "undefined" && navigator.userAgent.includes("Windows");
}
