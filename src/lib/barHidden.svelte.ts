// Whether this window hides the button bar (#107). Per window: a module is
// loaded once per window, and the choice is kept under the window's label so
// the main window finds it as it was at the next launch. Never an error when
// the browser keeps nothing.
import { getCurrentWindow } from "@tauri-apps/api/window";

function key(): string {
  let label = "main";
  try {
    label = getCurrentWindow().label;
  } catch {
    // No window to ask (a test): the one key.
  }
  return `buttonBarHidden:${label}`;
}

function read(): boolean {
  try {
    return localStorage.getItem(key()) === "1";
  } catch {
    return false;
  }
}

class ButtonBar {
  /** The bar shows folded (a strip to bring it back) while it is hidden. */
  hidden = $state(read());

  set(hidden: boolean) {
    this.hidden = hidden;
    try {
      if (hidden) localStorage.setItem(key(), "1");
      else localStorage.removeItem(key());
    } catch {
      // Kept for this run only.
    }
  }
}

export const buttonBar = new ButtonBar();
