/**
 * Alt bypass detector (injected only when the user turns the bypass on).
 *
 * Background pages cannot read keyboard state, so the only way to honour
 * "hold Alt to keep this download in the browser" is to stamp the moment of
 * the click here and let background.js consume the stamp. Registered through
 * chrome.scripting at document_start, all frames, http(s) only.
 */

function stamp() {
  try {
    chrome.storage.local.set({ altAt: Date.now() });
  } catch {
    /* extension context gone (e.g. reloaded) — nothing to do */
  }
}

/** Alt+click on a link is Chrome's own "save link as" gesture; the modifier
 *  is on the pointer event, not on the download. */
function onPointer(e) {
  if (e.altKey) stamp();
}

window.addEventListener("pointerdown", onPointer, true);
window.addEventListener("mousedown", onPointer, true);
window.addEventListener("auxclick", onPointer, true);

/** Alt+Enter on a focused link also triggers a download. */
window.addEventListener(
  "keydown",
  (e) => {
    if (e.altKey && (e.key === "Enter" || e.key === "n")) stamp();
  },
  true,
);
