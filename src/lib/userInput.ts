// Tells the core that the user is at the app (#96): the vault's idle lock
// counts minutes without input from here. Only that there was a key, a
// click or a wheel turn goes, never what it was, and at most once every
// `INPUT_REPORT_MS`.

import { invoke } from "@tauri-apps/api/core";

/** How often input is reported at most: the idle lock counts minutes. */
export const INPUT_REPORT_MS = 30_000;

let lastReport = Number.NEGATIVE_INFINITY;
let followed = false;

function report() {
  const now = Date.now();
  if (now - lastReport < INPUT_REPORT_MS) return;
  lastReport = now;
  invoke("vault_user_input").catch(() => {});
}

/** Reports the window's input to the core from now on; once per window. */
export function followUserInput() {
  if (followed) return;
  followed = true;
  for (const kind of ["keydown", "pointerdown", "wheel"] as const)
    window.addEventListener(kind, report, { capture: true, passive: true });
  // A window opening is not the user at the app: only input counts.
}
