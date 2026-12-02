import { mount } from "svelte";
// The interface typeface, bundled (no font is fetched at run time).
import "@fontsource-variable/inter/wght.css";
import "@xterm/xterm/css/xterm.css";
import "./app.css";
import { detachedView, isSessionWindow } from "./lib/windows";
import { noWritingSuggestions } from "./lib/writingSuggestions";

// Before anything is drawn: Edge's writing suggestions off in every field.
noWritingSuggestions();

const target = document.getElementById("app")!;
// A detached window shows one run (#77) or one host's config history
// (#78) alone, a session window one session (#84); the main window, all.
// Each is its own chunk, loaded here: a window carries only what it shows
// (#81).
const view = detachedView();
async function start() {
  if (isSessionWindow()) {
    const { default: SessionWindow } = await import("./SessionWindow.svelte");
    return mount(SessionWindow, { target });
  }
  if (view !== null) {
    const { default: Detached } = await import("./Detached.svelte");
    return mount(Detached, { target, props: { view } });
  }
  const { default: App } = await import("./App.svelte");
  return mount(App, { target });
}

export default start();
