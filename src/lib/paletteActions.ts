// What the palette offers besides hosts, snippets and the window's own
// commands (#705): the actions of the session in front and the themes.
import CircleDot from "@lucide/svelte/icons/circle-dot";
import Copy from "@lucide/svelte/icons/copy";
import FileText from "@lucide/svelte/icons/file-text";
import FolderOpen from "@lucide/svelte/icons/folder-open";
import Palette from "@lucide/svelte/icons/palette";
import RotateCcw from "@lucide/svelte/icons/rotate-ccw";
import Pencil from "@lucide/svelte/icons/pencil";
import Radar from "@lucide/svelte/icons/radar";
import Search from "@lucide/svelte/icons/search";
import Server from "@lucide/svelte/icons/server";
import SquareTerminal from "@lucide/svelte/icons/square-terminal";
import Trash2 from "@lucide/svelte/icons/trash-2";
import Unplug from "@lucide/svelte/icons/unplug";
import Users from "@lucide/svelte/icons/users";
import type { PaletteAction } from "./CommandPalette.svelte";
import type { MenuEntry } from "./Menu.svelte";
import { DARK_THEMES, LIGHT_THEMES } from "./palettes";
import { changePreferences, preferences } from "./preferences.svelte";
import type { SessionAction } from "./SessionMenu.svelte";
import { SIDE_VIEW_ICONS } from "./ActivityRail.svelte";
import { VIEWS } from "./views";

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

/** How an entry of a host's, a folder's or several hosts' menu reads where
 * the item is not in sight, with more words that find it. One not here is
 * its label with the item's name behind it. */
const ON_ITEM: Record<
  string,
  {
    label?: (name: string) => string;
    words: string;
    icon?: PaletteAction["icon"];
  }
> = {
  "connect-all": { label: (name) => `Connect to ${name}`, words: "open all" },
  "run-snippet": {
    label: (name) => `Run snippet on ${name}`,
    words: "job commands",
  },
  "back-up": {
    label: (name) => `Back up ${name}`,
    words: "job config configuration backup",
    icon: SIDE_VIEW_ICONS.backups,
  },
  "run-script": {
    label: (name) => `Run script for ${name}`,
    words: "job python",
  },
  "send-file": {
    label: (name) => `Send file to ${name}`,
    words: "job upload copy firmware image",
  },
  "fetch-file": {
    label: (name) => `Fetch file from ${name}`,
    words: "job download copy",
  },
  enrich: {
    label: (name) => `Fill in ${name} from the device`,
    words: "job napalm vendor model serial version details",
  },
  neighbours: {
    label: (name) => `Find neighbours of ${name}`,
    words: "job lldp cdp topology connected ports",
  },
  files: {
    label: (name) => `Files of ${name}`,
    words: "sftp browse upload download",
    icon: VIEWS.files.icon,
  },
  "port-forwards": {
    label: (name) => `Port forwards of ${name}`,
    words: "tunnel ssh socks proxy listen without terminal",
    icon: VIEWS.forwards.icon,
  },
  "config-history": {
    label: (name) => `Config history of ${name}`,
    words: "backups versions compare diff",
    icon: SIDE_VIEW_ICONS.backups,
  },
  "session-logs": {
    label: (name) => `Session logs of ${name}`,
    words: "open log folder",
    icon: FolderOpen,
  },
  ping: {
    label: (name) => `Ping ${name}`,
    words: "network tools icmp reachable",
    icon: Radar,
  },
  traceroute: {
    label: (name) => `Traceroute to ${name}`,
    words: "network tools tracert hops path",
    icon: Radar,
  },
  "edit-setting": {
    label: (name) => `Edit a setting of ${name}`,
    words: "change write bulk",
    icon: Pencil,
  },
  details: {
    label: (name) => `Settings of ${name}`,
    words: "folder workspace details inherit",
    icon: FolderOpen,
  },
  rename: { label: (name) => `Rename ${name}…`, words: "name", icon: Pencil },
  move: { label: (name) => `Move ${name}…`, words: "folder", icon: Server },
  delete: {
    label: (name) => `Delete ${name}…`,
    words: "remove",
    icon: Trash2,
  },
};

/** What the palette has an entry of its own for. */
const ELSEWHERE = /^(connect|edit|new-host|new-folder|import(-.*)?)$/;

/** The menu of what is selected in the host list, for the palette: the same
 * entries, each with the name of what it is about. */
export function itemPaletteActions(
  entries: readonly MenuEntry[],
  name: string,
): PaletteAction[] {
  return entries
    .flatMap((entry) => ("entries" in entry ? entry.entries : entry))
    .flatMap((entry) => {
      if ("separator" in entry || !entry.id || ELSEWHERE.test(entry.id))
        return [];
      const on = ON_ITEM[entry.id];
      const label = entry.label.replace(/…$/, "");
      return {
        id: `item-${entry.id}`,
        label: on?.label?.(name) ?? `${label}: ${name}`,
        words: `selected ${label} ${on?.words ?? ""}`,
        detail: entry.disabled ? (entry.title ?? "Not now") : "",
        icon: on?.icon ?? VIEWS.job.icon,
        blocked: entry.disabled,
        run: entry.run,
      };
    });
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
