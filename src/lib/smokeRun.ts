// A run started with `--smoke` (#98) shows a banner in every window for
// the whole run: the shell says whether this run is one.

import { invoke } from "@tauri-apps/api/core";
import { mount } from "svelte";
import SmokeBanner from "./SmokeBanner.svelte";

/** Whether the app was started with `--smoke`. */
export function smokeRun(): Promise<boolean> {
  return invoke<boolean>("smoke_run");
}

/** Shows the banner in `target` when this run is a test run. Resolves to
 * whether it shows; a shell that cannot say shows none. */
export async function showSmokeBanner(target: HTMLElement): Promise<boolean> {
  let smoke = false;
  try {
    smoke = await smokeRun();
  } catch {
    smoke = false;
  }
  if (smoke) mount(SmokeBanner, { target });
  return smoke;
}
