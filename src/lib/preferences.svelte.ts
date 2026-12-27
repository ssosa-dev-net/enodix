// The user's preferences (theme, terminal font, scrollback, copy and
// paste, the update check), as the core keeps them in the data folder
// (edited in the Preferences view tab, #68). The interface applies them: the theme to the
// whole page, the rest to every terminal.

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { invoke } from "@tauri-apps/api/core";
import type { ITheme } from "@xterm/xterm";
import {
  COLOR_NAMES,
  SCHEME_THEMES,
  themeKey,
  type ColorScheme,
} from "./colorSchemes";
import {
  DARK_THEMES,
  LIGHT_THEMES,
  TERMINAL_THEMES,
  type DarkTheme,
  type LightTheme,
  type Palette,
} from "./palettes";

import { doneWithin } from "./hostSaves";
import type { KeyAction, ResolvedKey } from "./keyBindings";

export type { ColorScheme };

export type Theme = "system" | "light" | "dark";
export type FontZoom = "in" | "out" | "reset";
/** What the activity rail shows in the side view. */
export type SideView =
  "hosts" | "snippets" | "jobs" | "backups" | "credentials";

export interface Preferences {
  theme: Theme;
  /** The theme shown when the app is dark, and the one when it is light. */
  darkTheme: DarkTheme;
  lightTheme: LightTheme;
  fontFamily: string;
  fontSize: number;
  /** The height of a terminal line, in percent of the font's own
   * (`LINE_HEIGHTS`). */
  lineHeight: number;
  /** Whether the terminal's cursor blinks. */
  cursorBlink: boolean;
  /** A production pane keeps its red frame with one pane open too. */
  alwaysFrameProduction: boolean;
  /** The size of the whole window's content, in percent. */
  interfaceSize: number;
  /** The rail shows each view's name under its icon. */
  railNames: boolean;
  scrollback: number;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
  /** Keyword highlighting in every terminal. */
  highlighting: boolean;
  /** A paste of more than one line asks first (in a multi-send group, any
   * line break); production hosts always ask for a line break. */
  confirmMultiLinePaste: boolean;
  /** A single line that ends with its line break asks first too. */
  confirmLineBreakPaste: boolean;
  /** A line that runs a command that can take a device down (`reload`,
   * #120) asks first on hosts not marked production too; production hosts
   * always ask. */
  guardOutsideProduction: boolean;
  /** A restored layout connects its tabs at once, production hosts
   * excepted (#104). Off: each tab waits, closed. */
  reconnectRestoredTabs: boolean;
  /** Look for a newer version at start (off: no connection on its own). */
  checkForUpdates: boolean;
  /** Minutes without input after which the vault locks itself (#96);
   * 0: never. */
  vaultLockMinutes: number;
  /** The vault locks when the computer locks or goes to sleep (#96); on
   * by default. */
  vaultLockWithComputer: boolean;
  /** A logged-in connection to a jump host is shared by tabs, jobs and
   * tunnels (#125). */
  shareJumpHosts: boolean;
  /** Minutes it stays after its last use; 0: it ends with it. */
  jumpHostGraceMinutes: number;
  /** The side view the rail selected; `leftPanelWidth` is its width and
   * `leftPanelHidden` whether it is folded away. */
  sideView: SideView;
  /** The side view's width in pixels (`PANEL_WIDTHS`). */
  leftPanelWidth: number;
  /** The side view folded away, for a wider terminal. */
  leftPanelHidden: boolean;
  /** The main window's button bar folded to a strip (#107). */
  buttonBarHidden: boolean;
  /** The local shell a new local session opens (`LocalShell.id`); empty:
   * the first one the computer lists. */
  localShell: string;
  /** The local shells of the user's own (#210), changed with
   * `saveOwnShell` and `removeOwnShell` only. */
  ownShells: { name: string; program: string; args: string[] }[];
  /** The local git repository config backups are committed to (#163) for a
   * workspace not in `configGitRepositories`; empty: none. An earlier
   * version's choice: never changed here. */
  configGitRepository: string;
  /** Each workspace's own such repository, by the workspace's id (#531);
   * an empty one is none for that workspace. */
  configGitRepositories: Record<string, string>;
  /** The client run for a secret manager (#177), by its key (`one_password`),
   * a full path; one not here is looked for on the PATH. */
  secretManagerPrograms: Record<string, string>;
  /** The folder session logs go to (#151), a full path; empty: the app's
   * own. */
  logFolder: string;
  /** How log files are named (#151), a template of text and `{fields}`;
   * empty: `{date}_{time}`. */
  logFileName: string;
  /** A folder each finished session log is copied to (#154), a full path;
   * empty: none. */
  logCopyFolder: string;
  /** A syslog server each line of a session log is sent to (#154),
   * `tls://host:port`, `tcp://...` or `udp://...`; empty: none. */
  logSyslog: string;
  /** The git store commits configurations with secrets masked (#163). */
  configGitMaskSecrets: boolean;
  /** A configuration saved or copied out of the history is masked (#163). */
  configExportMaskSecrets: boolean;
  /** Days a job run is kept after its end (#510); 0: until it is deleted by
   * hand. */
  runKeepDays: number;
  /** Hours after which the neighbour list is brought up to date by itself
   * (#684); 0: never. It never changes the workspace. */
  neighbourRefreshHours: number;
  /** The terminal's colour scheme (#24). */
  colorScheme: ColorScheme;
  /** What a terminal's bell does: nothing, mark a tab that is not shown, or
   * play a sound too (#106). */
  bell: "off" | "mark" | "sound";
  /** Colours set over the scheme's, by `COLOR_NAMES`, each `#rrggbb`. */
  customColors: Record<string, string>;
  /** Shortcuts moved off their default key: action id → chord (#24). */
  shortcuts: Record<string, string>;
  /** Keys that send a snippet to the active session: chord → snippet name. */
  snippetKeys: Record<string, string>;
  /** The keymap: chord → what the key does (#101). */
  keymap: Record<string, KeyAction>;
  /** What the core made of each keymap entry: the writes a string types,
   * and why an entry is not in force. Read-only: worked out by the core. */
  keymapResolved: Record<string, ResolvedKey>;
}

/** The core's limits (`enodix_core::preferences`), for the form. */
export const FONT_SIZES = { min: 8, max: 36 } as const;
export const LINE_HEIGHTS = { min: 100, max: 160 } as const;
export const MAX_SCROLLBACK = 100_000;
export const MAX_RUN_KEEP_DAYS = 3650;
export const PANEL_WIDTHS = {
  min: 200,
  max: 800,
  left: 288,
} as const;

/** Offered in the font field; any installed font can be typed. */
export const SUGGESTED_FONTS = [
  "Cascadia Mono",
  "Cascadia Code",
  "Consolas",
  "Lucida Console",
  "Courier New",
  "JetBrains Mono",
  "Fira Code",
  "Source Code Pro",
  "DejaVu Sans Mono",
];

/** Where the page keeps the theme it last showed, for `public/theme.js` to
 * show it again before anything is drawn. */
const LAST_THEME = "theme";

/** The theme shown last, until the core says which is chosen: a window does
 * not flash in another one as it opens. */
function lastTheme(): Pick<Preferences, "theme" | "darkTheme" | "lightTheme"> {
  let kept: string[] = [];
  try {
    kept = (localStorage.getItem(LAST_THEME) ?? "").split(" ");
  } catch {
    // Nothing kept.
  }
  const [theme, dark, light] = kept;
  return {
    theme: theme === "light" || theme === "dark" ? theme : "system",
    darkTheme: DARK_THEMES.find(({ id }) => id === dark)?.id ?? "graphite",
    lightTheme: LIGHT_THEMES.find(({ id }) => id === light)?.id ?? "daylight",
  };
}

const systemDark = window.matchMedia("(prefers-color-scheme: dark)");

export const preferences = $state({
  /** The core's defaults until it answers (see `loadPreferences`). */
  current: {
    ...lastTheme(),
    fontFamily: "Cascadia Mono",
    fontSize: 14,
    lineHeight: 100,
    cursorBlink: true,
    alwaysFrameProduction: false,
    railNames: true,
    interfaceSize: 100,
    scrollback: 10_000,
    copyOnSelect: false,
    rightClickPaste: false,
    highlighting: true,
    confirmMultiLinePaste: true,
    confirmLineBreakPaste: false,
    guardOutsideProduction: true,
    reconnectRestoredTabs: false,
    checkForUpdates: true,
    vaultLockMinutes: 0,
    vaultLockWithComputer: true,
    shareJumpHosts: true,
    jumpHostGraceMinutes: 5,
    sideView: "hosts",
    leftPanelWidth: PANEL_WIDTHS.left,
    leftPanelHidden: false,
    buttonBarHidden: false,
    localShell: "",
    ownShells: [],
    configGitRepository: "",
    configGitRepositories: {},
    secretManagerPrograms: {},
    logFolder: "",
    logFileName: "",
    logCopyFolder: "",
    logSyslog: "",
    configGitMaskSecrets: true,
    configExportMaskSecrets: false,
    runKeepDays: 0,
    neighbourRefreshHours: 0,
    colorScheme: "default",
    bell: "mark",
    customColors: {},
    shortcuts: {},
    snippetKeys: {},
    keymap: {},
    keymapResolved: {},
  } as Preferences,
  /** Whether the operating system is set to dark. */
  systemDark: systemDark.matches,
  /** Why the last change could not be saved, if it could not. */
  error: null as string | null,
});

// The system setting is followed live, not only at launch.
systemDark.addEventListener(
  "change",
  (event) => (preferences.systemDark = event.matches),
);

/** The sections of the settings, by the id each has in the page. */
export type SettingsSection =
  | "appearance"
  | "terminal"
  | "keys"
  | "safety"
  | "connections"
  | "jobs"
  | "logs"
  | "vault"
  | "python"
  | "updates"
  | "approvals"
  | "organisation";

/** The sections, in page order; the last only where a policy is set. */
export const SETTINGS_SECTIONS: [SettingsSection, string][] = [
  ["appearance", "Appearance"],
  ["terminal", "Terminal"],
  ["keys", "Keys"],
  ["safety", "Paste safety"],
  ["connections", "Connections"],
  ["jobs", "Jobs and backups"],
  ["logs", "Session logs"],
  ["vault", "Vault and secret managers"],
  ["python", "Python"],
  ["updates", "Updates"],
  ["approvals", "Approvals on this computer"],
  ["organisation", "Set by your organisation"],
];

/** The section the settings are to show once they are on screen; null: they
 * stay where they are. */
export const settingsAt = $state<{ section: SettingsSection | null }>({
  section: null,
});

/** Whether the app is dark now: the preference, or the system's. */
export function isDark(): boolean {
  const theme = preferences.current.theme;
  return theme === "system" ? preferences.systemDark : theme === "dark";
}

/** The theme shown now. */
export function palette(): Palette {
  const { darkTheme, lightTheme } = preferences.current;
  return isDark() ? darkTheme : lightTheme;
}

/** Gives the whole page the theme shown now (`themes.css`). */
export function showTheme() {
  const { theme, darkTheme, lightTheme } = preferences.current;
  const { dataset } = document.documentElement;
  dataset.theme = isDark() ? "dark" : "light";
  dataset.palette = palette();
  try {
    localStorage.setItem(LAST_THEME, `${theme} ${darkTheme} ${lightTheme}`);
  } catch {
    // Only the first moment of the next start goes by it.
  }
}

let shownSize = 100;

/** Gives the window the interface size chosen: the web view's own zoom, so
 * that everything in it keeps its proportions. */
export function showInterfaceSize() {
  const size = preferences.current.interfaceSize;
  if (size === shownSize) return;
  shownSize = size;
  void getCurrentWebview()
    .setZoom(size / 100)
    .catch(() => (shownSize = 100));
}

// Requests go to the core one at a time, in order, so that a zoom never
// overtakes an earlier change (or the other way round).
let queue: Promise<void> = Promise.resolve();

/** Runs `request` after the earlier ones and shows what the core saved; on
 * failure, says why and shows what the core still has. */
/** Changes shown but not saved yet. Every answer from the core is shown
 * with these over it, so an earlier request's answer cannot undo a newer
 * change (two quick toggles would otherwise end where they started). */
let pending: Partial<Preferences>[] = [];

function adopt(
  request: () => Promise<Preferences>,
  saving?: Partial<Preferences>,
): Promise<void> {
  queue = queue.then(async () => {
    const shown = (answer: Preferences) => {
      if (saving) pending = pending.filter((change) => change !== saving);
      preferences.current = Object.assign({}, answer, ...pending);
    };
    try {
      shown(await request());
      preferences.error = null;
    } catch (error) {
      preferences.error = String(error);
      try {
        shown(await invoke<Preferences>("preferences_get"));
      } catch {
        // Keep what is shown; the error says it was not saved.
        if (saving) pending = pending.filter((change) => change !== saving);
      }
    }
  });
  return queue;
}

/** The keys the app keeps for itself (`RESERVED_KEYS` in the core): no
 * shortcut or snippet can be bound to one. Empty until the core answers. */
export const reservedKeys = $state<{ list: { chord: string; what: string }[] }>(
  { list: [] },
);

export async function loadReservedKeys() {
  try {
    reservedKeys.list = await invoke("reserved_keys");
  } catch {
    // Without the list the core still refuses these keys when saving.
  }
}

/** Resolves once every change made here so far is saved, or refused; with
 * `atMost`, after that many milliseconds at the latest. A change shows at
 * once, but the core goes by it once it is saved, which on a slow disk takes
 * a while (#494): what the core does by a preference waits for this first. */
export function preferencesSaved(atMost?: number): Promise<void> {
  return doneWithin(queue, atMost);
}

export function loadPreferences() {
  return adopt(() => invoke<Preferences>("preferences_get"));
}

/** Saves `changes` over the current preferences (the core normalises). */
export function changePreferences(changes: Partial<Preferences>) {
  // Shown at once; the core's answer then replaces it.
  pending.push(changes);
  preferences.current = { ...preferences.current, ...changes };
  return adopt(
    () =>
      invoke<Preferences>("preferences_save", {
        // Over what the earlier requests left, when this one's turn comes.
        preferences: { ...preferences.current, ...changes },
      }),
    changes,
  );
}

/** The git repository the config backups of the workspace with the id
 * `workspace` are committed to; empty: none. */
export function configGitRepositoryOf(workspace: string): string {
  const { configGitRepositories, configGitRepository } = preferences.current;
  return configGitRepositories[workspace] ?? configGitRepository;
}

/** Commits the config backups of the workspace with the id `workspace` to
 * the repository `folder` from now on; empty: to none. */
export function setConfigGitRepository(workspace: string, folder: string) {
  return changePreferences({
    configGitRepositories: {
      ...preferences.current.configGitRepositories,
      [workspace]: folder,
    },
  });
}

/** Keeps a local shell of the user's own as typed, in the place of the one
 * named `replacing` if given. Throws the reason when it is refused; nothing
 * changes then. */
export async function saveOwnShell(
  typed: { name: string; program: string; arguments: string },
  replacing: string | null,
) {
  let refused: unknown = null;
  await adopt(async () => {
    try {
      return await invoke<Preferences>("own_shell_save", {
        ...typed,
        replacing,
      });
    } catch (error) {
      // Shown beside the form, not as a failure to save the preferences.
      refused = error;
      return preferences.current;
    }
  });
  if (refused !== null) throw refused;
}

export function removeOwnShell(name: string) {
  return adopt(() => invoke<Preferences>("own_shell_remove", { name }));
}

/** Steps the terminal font size, or resets it. */
export function zoomFont(zoom: FontZoom) {
  return adopt(() => invoke<Preferences>("preferences_zoom", { zoom }));
}

/** The CSS font stack for a family name, falling back to monospace. */
export function fontStack(family: string): string {
  const named = /[,"']/.test(family) ? family : `"${family}"`;
  return `${named}, "Cascadia Mono", Consolas, "Courier New", monospace`;
}

/** The terminal's colours: the chosen scheme (the app's own, light or dark
 * as `dark` says, unless one is chosen), with the user's own colours over it. */
export function terminalTheme(dark: boolean): ITheme {
  const { colorScheme, customColors } = preferences.current;
  const base =
    colorScheme !== "default" && SCHEME_THEMES[colorScheme]
      ? SCHEME_THEMES[colorScheme]
      : dark
        ? TERMINAL_THEMES[preferences.current.darkTheme]
        : TERMINAL_THEMES[preferences.current.lightTheme];
  const theme: ITheme = { ...base };
  for (const name of COLOR_NAMES) {
    const color = customColors[name];
    if (color) (theme as Record<string, string>)[themeKey(name)] = color;
  }
  return theme;
}

/** Changes whenever the colours highlight rules resolve to change (so a
 * highlighter redraws when the scheme or an own colour does). */
export function paletteKey(): string {
  const { colorScheme, customColors } = preferences.current;
  return `${palette()}|${colorScheme}|${JSON.stringify(customColors)}`;
}

/**
 * A highlight rule's colour as `#rrggbb`: a palette name (`bright-cyan`)
 * becomes the theme's colour.
 */
export function highlightColor(color: string, dark: boolean): string {
  if (color.startsWith("#")) return color;
  const key = color.replace(/-(\w)/g, (_, c: string) => c.toUpperCase());
  const value = terminalTheme(dark)[key as keyof ITheme];
  return typeof value === "string" ? value : terminalTheme(dark).foreground!;
}
