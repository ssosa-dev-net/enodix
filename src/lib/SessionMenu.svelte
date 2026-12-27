<script lang="ts" module>
  import type { MenuEntry, MenuItem } from "./Menu.svelte";

  /** One of a session's actions, as its header's menu, its tab's context
   * menu and the palette offer them (#67). */
  export interface SessionAction extends MenuItem {
    /** Its `data-session-action`. */
    id: string;
  }

  /** A way the window offers to move a session to another window (#84,
   * #85), shown as one of its actions. */
  export interface SessionMove extends Omit<SessionAction, "disabled"> {
    /** What it does, as the entry's tooltip while it is allowed (its id
     * is also a `data-<id>` marker). */
    title: string;
    /** Why the window cannot make it now, beyond the session's own
     * reasons; null: it can. */
    refusal?: () => string | null;
  }

  /** The groups of a session's menu, by name, and what is in each; the rest
   * (the moves to other windows, say) is about the session. */
  const GROUPS: [string, readonly string[]][] = [
    // The tab's own, then the header's buttons that no longer fit there.
    ["", ["rename-tab", "duplicate", "files", "snippets", "search"]],
    [
      "Terminal",
      ["select-all", "clear-scrollback", "save-scrollback", "hex-view"],
    ],
    [
      "Send",
      [
        "multi-send",
        "end-group",
        "send-break",
        "send-file",
        "receive-file",
        "cancel-transfer",
        "record",
        "record-stop",
        "record-discard",
      ],
    ],
  ];
  /** The end of the last group: what ends or replaces the session. */
  const LAST = [
    "reconnect",
    "new-connection",
    "disconnect",
    "close-shared-jumps",
    "close-tab",
  ];

  /** A session's actions under their groups' names. Other lists (the tabs of
   * a pane, a pane's buttons) stay as they are. */
  export function grouped(entries: SessionAction[]): MenuEntry[] {
    if (!entries.some(({ id }) => id === "select-all")) return entries;
    const known = GROUPS.flatMap(([, ids]) => ids);
    const last = LAST.flatMap(
      (id) => entries.find((entry) => entry.id === id) ?? [],
    );
    const session = entries.filter(
      (entry) => !known.includes(entry.id) && !last.includes(entry),
    );
    const groups: [string, SessionAction[]][] = [
      ...GROUPS.map(([name, ids]): [string, SessionAction[]] => [
        name,
        ids.flatMap((id) => entries.filter((entry) => entry.id === id)),
      ]),
      ["Session", [...session, ...last]],
    ];
    return groups.flatMap(([name, list]) =>
      list.length === 0
        ? []
        : name
          ? [{ separator: true as const, label: name }, ...list]
          : list,
    );
  }
</script>

<script lang="ts">
  import Menu from "./Menu.svelte";

  interface Props {
    entries: SessionAction[];
    /** Where it opens: its top left corner, kept inside the window. */
    x: number;
    y: number;
    /** `x` is its right edge instead. */
    alignRight?: boolean;
    /** The control that opens it, whose own click toggles it. */
    opener?: Element | null;
    onclose: () => void;
  }

  let { entries, x, y, alignRight, opener = null, onclose }: Props = $props();
</script>

<Menu
  entries={grouped(entries)}
  {x}
  {y}
  {alignRight}
  {opener}
  {onclose}
  label="Session"
  marker="data-session-action"
  attributes={{ "data-session-actions": "" }}
/>
