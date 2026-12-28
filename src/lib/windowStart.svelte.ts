// What the app's windows (main, session, detached) each start with.

import { listen } from "@tauri-apps/api/event";
import {
  fontStack,
  loadPreferences,
  preferences,
  showTheme,
  type Preferences,
} from "./preferences.svelte";

/** The whole window follows the theme (themes.css), the system's by default.
 * Called as the window's component is set up. */
export function followTheme() {
  $effect(() => {
    showTheme();
    // Text shown in monospace (outputs, configs) in the terminal font.
    document.documentElement.style.setProperty(
      "--font-mono",
      fontStack(preferences.current.fontFamily),
    );
  });
}

/** Loads the preferences and shows what another window changes in them
 * (zoom, theme) here too. */
export function followPreferences() {
  void loadPreferences();
  void listen<Preferences>("preferences-changed", (event) => {
    preferences.current = event.payload;
  });
}

/** Ctrl+scroll sizes the terminal font (TerminalSession), never the page.
 * (Svelte's own wheel listeners are passive, so this one is added here.) */
export function noPageZoom() {
  window.addEventListener(
    "wheel",
    (event) => {
      if (event.ctrlKey) event.preventDefault();
    },
    { passive: false },
  );
}
