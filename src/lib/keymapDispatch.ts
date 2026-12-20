// What the window does with a key press that the keymap or "send the next
// key as it is" (#101) may own. The decisions are here, apart from the
// window, so they can be tested with real key events; `App.svelte` carries
// them out.

import {
  isModifierKey,
  mappedKey,
  type KeyAction,
  type ResolvedKey,
} from "./keyBindings";

/** What a press means to the keymap. */
export type Dispatch =
  /** No mapping of its own: the app's bindings go on. */
  | { kind: "none" }
  /** A mapping, but not for now (no connected session, a text field has the
   * key): the key is left to whoever has it. */
  | { kind: "pass" }
  /** A held mapped key: taken, nothing sent again. */
  | { kind: "swallow" }
  /** Text left on the line (no line break), or one key's sequence alone:
   * typed into the session as a key, in one write. */
  | { kind: "type"; chunks: string[] }
  /** A line break and other text, even one command and its Enter (#341):
   * pasted, through the paste gates. `chord`: the key, for the core to
   * find the mapping in the user's keymap (#374, #375). */
  | { kind: "paste"; text: string; chord: string }
  | { kind: "snippet"; name: string }
  | { kind: "break" }
  /** One of the app's actions, run as its own key would. */
  | { kind: "action"; id: string };

/** A key pressed in a text field that is not a terminal's: the field's own,
 * so no mapped key (and no "send the next key") takes it. */
export function typingElsewhere(event: KeyboardEvent): boolean {
  const target = event.target;
  if (!(target instanceof HTMLElement)) return false;
  if (target.closest(".xterm")) return false;
  return (
    target.isContentEditable ||
    ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)
  );
}

export function dispatchMapped(
  event: KeyboardEvent,
  keymap: Record<string, KeyAction>,
  resolved: Record<string, ResolvedKey>,
  reserved: string[],
  connected: boolean,
): Dispatch {
  const mapped = mappedKey(event, keymap, resolved, reserved);
  if (!mapped) return { kind: "none" };
  const { action } = mapped;
  if (action.kind === "action") return { kind: "action", id: action.id };
  if (!connected || typingElsewhere(event)) return { kind: "pass" };
  if (event.repeat) return { kind: "swallow" };
  if (action.kind === "send") {
    const found = resolved[mapped.chord];
    return found.paste !== null
      ? { kind: "paste", text: found.paste, chord: mapped.chord }
      : { kind: "type", chunks: found.chunks };
  }
  if (action.kind === "snippet") return { kind: "snippet", name: action.name };
  return { kind: "break" };
}

/** What a key press does to an armed "send the next key as it is". */
export type ArmedStep =
  /** A modifier alone: still waiting for the key. */
  | "keep"
  /** The key goes to the session as it is. */
  | "raw"
  /** The arming key held down: neither cancels nor arms twice. */
  | "swallow"
  /** The arming key again: the app's own handling cancels it. */
  | "again"
  /** Anything else ends it unsent; the key goes on as usual. */
  | "cancel";

export function armedStep(
  event: KeyboardEvent,
  armedTab: number,
  activeTab: number | null,
  busy: boolean,
  isArmingKey: boolean,
): ArmedStep {
  if (isModifierKey(event)) return "keep";
  const again = !busy && isArmingKey;
  const inTerminal = !!(event.target as HTMLElement | null)?.closest?.(
    ".xterm",
  );
  if (!again && !busy && armedTab === activeTab && inTerminal) return "raw";
  if (again) return event.repeat ? "swallow" : "again";
  return "cancel";
}

/** Whether an armed "send the next key as it is" still has its session: the
 * tab is the one shown and connected. */
export function stillArmed(
  armedTab: number,
  activeTab: number | null | undefined,
  state: string | undefined,
): boolean {
  return activeTab === armedTab && state === "connected";
}
