// A run started with `--smoke` (#98) shows a banner in every window for
// the whole run, and its pages have the handles the smoke test holds on to
// (#493): the shell says whether this run is one.

import { invoke } from "@tauri-apps/api/core";
import { mount } from "svelte";
import SmokeBanner from "./SmokeBanner.svelte";

/** Whether this run is a test run, once the shell said so
 * (`showSmokeBanner`, before the window's view is mounted). */
export const testRun = { smoke: false };

/** Shows the banner in `target` when this run is a test run. Resolves to
 * whether it shows; a shell that cannot say shows none. */
export async function showSmokeBanner(target: HTMLElement): Promise<boolean> {
  try {
    testRun.smoke = await invoke<boolean>("smoke_run");
  } catch {
    testRun.smoke = false;
  }
  if (testRun.smoke) mount(SmokeBanner, { target });
  return testRun.smoke;
}

/** Puts `handles` on `element` for the smoke test, in a test run only: a
 * script in any other page finds nothing there to hold on to. */
export function testHandles(element: HTMLElement, handles: object) {
  if (testRun.smoke) Object.assign(element, handles);
}
