// What the palette offers besides hosts, snippets and the window's own
// commands (#705): the actions of the session in front and the themes.
import CircleDot from "@lucide/svelte/icons/circle-dot";
import Copy from "@lucide/svelte/icons/copy";
import FileText from "@lucide/svelte/icons/file-text";
import FolderOpen from "@lucide/svelte/icons/folder-open";
import Palette from "@lucide/svelte/icons/palette";
import RotateCcw from "@lucide/svelte/icons/rotate-ccw";
import Search from "@lucide/svelte/icons/search";
import SquareTerminal from "@lucide/svelte/icons/square-terminal";
import Unplug from "@lucide/svelte/icons/unplug";
import Users from "@lucide/svelte/icons/users";
import type { PaletteAction } from "./CommandPalette.svelte";
import { DARK_THEMES, LIGHT_THEMES } from "./palettes";
import { changePreferences, preferences } from "./preferences.svelte";
import type { SessionAction } from "./SessionMenu.svelte";

/** Those worth seeing before anything is typed, the likeliest first. */
const FIRST = [
  "reconnect",
  "files",
  "search",
  "duplicate",
  "multi-send",
  "save-scrollback",
  "record",
  "disconnect",
];

const ICONS: Record<string, PaletteAction["icon"]> = {
  reconnect: RotateCcw,
  files: FolderOpen,
  search: Search,
  duplicate: Copy,
  "multi-send": Users,
  "save-scrollback": FileText,
  record: CircleDot,
  disconnect: Unplug,
};

/** The actions of the session called `name`, as its menu has them; one that
 * cannot be used now says why. */
export function sessionPaletteActions(
  actions: readonly SessionAction[],
  name: string,
): PaletteAction[] {
  const place = (id: string) => {
    const at = FIRST.indexOf(id);
    return at === -1 ? FIRST.length : at;
  };
  return (
    actions
      // The window has its own entry for it, with or without a session.
      .filter((action) => action.id !== "close-shared-jumps")
      .map((action) => ({
        id: `session-${action.id}`,
        label: action.label,
        words: `session tab terminal ${name}`,
        detail: action.disabled
          ? (action.title ?? "Not now")
          : [name, action.shortcut].filter(Boolean).join(", "),
        icon: ICONS[action.id] ?? SquareTerminal,
        blocked: action.disabled,
        opening: FIRST.includes(action.id) && !action.disabled,
        run: action.run,
      }))
      .sort(
        (a, b) =>
          place(a.id.slice("session-".length)) -
          place(b.id.slice("session-".length)),
      )
  );
}

/** Every theme by name, and following the system. */
export function themePaletteActions(): PaletteAction[] {
  const { theme, darkTheme, lightTheme } = preferences.current;
  const entry = (
    id: string,
    name: string,
    now: boolean,
    run: () => void,
  ): PaletteAction => ({
    id: `theme-${id}`,
    label: `Theme: ${name}`,
    words: "colours colors appearance dark light look",
    detail: now ? "In use" : "",
    icon: Palette,
    run,
  });
  return [
    entry("system", "as the system", theme === "system", () => {
      void changePreferences({ theme: "system" });
    }),
    ...DARK_THEMES.map(({ id, name }) =>
      entry(id, name, theme !== "light" && darkTheme === id, () => {
        void changePreferences({ theme: "dark", darkTheme: id });
      }),
    ),
    ...LIGHT_THEMES.map(({ id, name }) =>
      entry(id, name, theme !== "dark" && lightTheme === id, () => {
        void changePreferences({ theme: "light", lightTheme: id });
      }),
    ),
  ];
}
