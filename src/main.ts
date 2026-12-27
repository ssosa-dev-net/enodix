import { mount } from "svelte";
// The interface typeface, bundled (no font is fetched at run time).
import "@fontsource-variable/inter/wght.css";
import "@xterm/xterm/css/xterm.css";
import "./themes.css";
import "./app.css";
import { noPageMenu } from "./lib/pageMenu";
import { showSmokeBanner } from "./lib/smokeRun";
import { detachedView, isSessionWindow } from "./lib/windows";
import { noWritingSuggestions } from "./lib/writingSuggestions";

// Before anything is drawn: Edge's writing suggestions off in every field.
noWritingSuggestions();
// Nor the engine's own menu, whose Reload ends every session (#543).
noPageMenu();

const target = document.getElementById("app")!;
// A detached window shows one run (#77) or one host's config history
// (#78) alone, a session window one session (#84); the main window, all.
// Each is its own chunk, loaded here: a window carries only what it shows
// (#81).
const view = detachedView();
// A run started with `--smoke` says so in every window, for the whole run
// (#98). Known before the view is there: a test run's has handles (#493).
const smokeKnown = showSmokeBanner(document.body);
async function start() {
  if (isSessionWindow()) {
    const { default: SessionWindow } = await import("./SessionWindow.svelte");
    await smokeKnown;
    return mount(SessionWindow, { target });
  }
  if (view !== null) {
    const { default: Detached } = await import("./Detached.svelte");
    await smokeKnown;
    return mount(Detached, { target, props: { view } });
  }
  const { default: App } = await import("./App.svelte");
  await smokeKnown;
  return mount(App, { target });
}

// A chunk that cannot be loaded leaves a plain message, not a blank window.
export default start().catch((error) => {
  console.error("The window could not be loaded:", error);
  target.textContent =
    "The window could not be loaded. Close it and open it again.";
});
