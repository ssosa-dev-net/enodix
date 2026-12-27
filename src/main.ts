import { mount } from "svelte";
// The interface's typeface and the terminal's, bundled (no font is fetched
// from anywhere else at run time).
import "@fontsource-variable/atkinson-hyperlegible-next/wght.css";
import "@fontsource/cascadia-mono/400.css";
import "@fontsource/cascadia-mono/700.css";
import "@xterm/xterm/css/xterm.css";
import "./themes.css";
import "./app.css";
import { terminalFontReady } from "./lib/fonts";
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
const ready = Promise.all([
  showSmokeBanner(document.body),
  terminalFontReady(),
]);
async function start() {
  if (isSessionWindow()) {
    const { default: SessionWindow } = await import("./SessionWindow.svelte");
    await ready;
    return mount(SessionWindow, { target });
  }
  if (view !== null) {
    const { default: Detached } = await import("./Detached.svelte");
    await ready;
    return mount(Detached, { target, props: { view } });
  }
  const { default: App } = await import("./App.svelte");
  await ready;
  return mount(App, { target });
}

// A chunk that cannot be loaded leaves a plain message, not a blank window.
export default start().catch((error) => {
  console.error("The window could not be loaded:", error);
  target.textContent =
    "The window could not be loaded. Close it and open it again.";
});
