<script lang="ts" module>
  import type { Component } from "svelte";

  /** One entry of a menu. */
  export interface MenuItem {
    /** Its marker: the menu's `marker` attribute holds it. */
    id?: string;
    label: string;
    /** A lucide icon, shown before the label. */
    icon?: Component<{ size?: number; "aria-hidden"?: "true" }>;
    /** The key that does the same, shown beside the label. */
    shortcut?: string;
    /** More about it, as the entry's tooltip (or why it is disabled). */
    title?: string;
    /** Shown but not offered: it keeps its place, can be reached with the
     * arrows (so that its reason is read) and does nothing. */
    disabled?: boolean;
    /** Set for a switch: whether it is on (the entry is then a checkbox). */
    checked?: boolean;
    /** Drawn as a destructive action. */
    danger?: boolean;
    /** Extra attributes for the entry (the `data-*` markers the smoke
     * test drives). */
    attributes?: Record<string, string | undefined>;
    run: () => void;
  }

  /** An entry that opens a second list beside it. Its own entries open
   * no further one. */
  export interface MenuGroup extends Omit<MenuItem, "run" | "checked"> {
    entries: (MenuItem | MenuSeparator)[];
  }

  /** A line between groups of entries; with a label, the group's name. */
  export interface MenuSeparator {
    separator: true;
    label?: string;
  }

  export type MenuEntry = MenuItem | MenuGroup | MenuSeparator;
</script>

<script lang="ts">
  // Every menu of the app: the host list's, a session's, a pane's and the
  // ones buttons open. It takes the keys as it opens; the arrows, Home, End
  // and an entry's first letter move, Right and Left open and leave a second
  // list, Escape closes and gives the keys back, Tab closes. A press
  // outside, another window and a scrolled or resized page close it.
  //
  // Both lists are popovers (the top layer), so that nothing around the
  // opener cuts them.
  import Check from "@lucide/svelte/icons/check";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";
  import { onDestroy, tick, untrack } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import { keysNow } from "./keys";
  import { anyOver, ignoreHeld } from "./overWindow";

  /** Room below its corner (px) in which a taller menu scrolls rather
   * than move up. */
  const ROOM_TO_SCROLL = 160;
  /** How long (ms) the pointer rests on an entry before a second list
   * opens or closes: long enough to cross a corner on the way there. */
  const REST = 160;
  /** The space (px) kept between a menu and the window's edge. */
  const MARGIN = 4;

  interface Props {
    entries: MenuEntry[];
    /** What it is a menu of, for screen readers. */
    label?: string;
    /** Where it opens: its top left corner, kept inside the window. */
    x: number;
    y: number;
    /** `x` is its right edge instead. */
    alignRight?: boolean;
    /** Where its lower edge goes when there is no room below `y` (the top
     * of the button that opens it). */
    above?: number;
    /** Which entry takes the keys as it opens. */
    opening?: "first" | "last";
    /** The control that opens it, whose own click toggles it. */
    opener?: Element | null;
    /** The attribute that holds each entry's id. */
    marker?: `data-${string}`;
    /** Attributes of the list itself. */
    attributes?: HTMLAttributes<HTMLDivElement> &
      Record<`data-${string}`, string | number | undefined>;
    onclose: () => void;
  }

  let {
    entries,
    label,
    x,
    y,
    alignRight = false,
    above,
    opening = "first",
    opener = null,
    marker = "data-menu",
    attributes = {},
    onclose,
  }: Props = $props();

  const id = $props.id();

  interface Place {
    left: number;
    top: number;
    /** Set when the list scrolls within the room it has. */
    maxHeight: number | null;
  }

  let list = $state<HTMLDivElement>();
  let second = $state<HTMLDivElement>();
  /** Null until the list is measured and put inside the window: it is
   * not shown at the raw corner. */
  let place = $state<Place | null>(null);
  let secondPlace = $state<Place | null>(null);
  /** The entry whose second list is open (`keyOf`): entries can come
   * before it meanwhile. */
  let open = $state<string | null>(null);
  const opened = $derived.by(() => {
    const entry = entries.find((each, index) => keyOf(each, index) === open);
    return entry && "entries" in entry ? entry : null;
  });

  function keyOf(entry: MenuEntry, index: number): string {
    return "separator" in entry ? `line ${index}` : (entry.id ?? `${index}`);
  }
  let resting: ReturnType<typeof setTimeout> | undefined;

  /** What had the keys as it opened: they go back there. */
  let before =
    document.activeElement instanceof HTMLElement &&
    document.activeElement !== document.body
      ? document.activeElement
      : null;
  const keys = keysNow();

  function giveBack() {
    if (before?.isConnected) before.focus({ preventScroll: true });
  }

  // Closed by a press on something that takes no keys: back where they were.
  onDestroy(() => {
    clearTimeout(resting);
    void tick().then(() => keys.giveBack());
  });

  /** Puts `node` in the top layer (a plain fixed box without popovers). */
  function lift(node: HTMLElement) {
    try {
      node.showPopover();
    } catch {
      node.removeAttribute("popover");
    }
  }

  function items(node: HTMLElement | undefined): HTMLButtonElement[] {
    return node
      ? [...node.querySelectorAll<HTMLButtonElement>("[role^=menuitem]")]
      : [];
  }

  /** The keys go to the first (or last) entry that can be used. */
  function enter(node: HTMLElement | undefined, at: "first" | "last") {
    const all = items(node);
    const offered = all.filter(
      (item) => item.getAttribute("aria-disabled") !== "true",
    );
    const pool = offered.length > 0 ? offered : all;
    (at === "last" ? pool.at(-1) : pool[0])?.focus();
  }

  function putFirst() {
    if (!list) return;
    const box = list.getBoundingClientRect();
    const left = Math.max(
      MARGIN,
      Math.min(
        alignRight ? x - box.width : x,
        window.innerWidth - box.width - MARGIN,
      ),
    );
    const below = window.innerHeight - y - MARGIN;
    if (box.height <= below) {
      place = { left, top: y, maxHeight: null };
    } else if (above !== undefined && box.height <= above - MARGIN) {
      place = { left, top: above - box.height, maxHeight: null };
    } else if (below >= ROOM_TO_SCROLL) {
      // Taller than the room below: it stays where it opens and scrolls,
      // rather than move up over the control that opened it.
      place = { left, top: y, maxHeight: below };
    } else {
      place = {
        left,
        top: Math.max(MARGIN, window.innerHeight - box.height - MARGIN),
        maxHeight: null,
      };
    }
  }

  // Inside the window, whatever the size of the menu; again when its
  // corner moves (another row's menu).
  $effect(() => {
    void [x, y, above];
    untrack(() => {
      place = null;
      open = null;
    });
    void tick()
      .then(() => {
        putFirst();
        return tick();
      })
      .then(() => enter(list, opening));
  });

  // Entries can come later (a host's ways in, once its settings are read):
  // the list is put inside the window again, and the keys stay where they
  // are.
  $effect(() => {
    if (!list || typeof ResizeObserver === "undefined") return;
    const seen = new ResizeObserver(() => {
      if (place && place.maxHeight === null) putFirst();
    });
    seen.observe(list);
    return () => seen.disconnect();
  });

  /** Opens the second list of the entry `key`, beside it. */
  async function openSecond(key: string, withKeys: boolean) {
    clearTimeout(resting);
    if (open !== key) {
      secondPlace = null;
      open = key;
    }
    await tick();
    const row = rowOf(key);
    if (!row || !second || open !== key) return;
    const from = row.getBoundingClientRect();
    const box = second.getBoundingClientRect();
    const right = from.right + 2;
    const left =
      right + box.width <= window.innerWidth - MARGIN
        ? right
        : Math.max(MARGIN, from.left - box.width - 2);
    // Its first entry stands level with the one that opens it.
    const top = Math.max(
      MARGIN,
      Math.min(from.top - 5, window.innerHeight - box.height - MARGIN),
    );
    secondPlace = { left, top, maxHeight: null };
    await tick();
    if (withKeys) enter(second, "first");
  }

  function rowOf(key: string): HTMLButtonElement | undefined {
    return items(list).find((item) => item.dataset.row === key);
  }

  function closeSecond(refocus: boolean) {
    clearTimeout(resting);
    if (open === null) return;
    const row = rowOf(open);
    // The keys do not go with the entry that had them.
    const hadKeys = !!second?.contains(document.activeElement);
    open = null;
    if (refocus || hadKeys) row?.focus();
  }

  /** The pointer is on an entry of the first list. */
  function rest(entry: MenuEntry, key: string) {
    clearTimeout(resting);
    if (key === open) return;
    const opens = "entries" in entry && !entry.disabled;
    if (!opens && open === null) return;
    resting = setTimeout(() => {
      if (opens) void openSecond(key, false);
      else closeSecond(false);
    }, REST);
  }

  function choose(entry: MenuItem) {
    if (entry.disabled) return;
    // The keys are back where they were before the action runs, which may
    // move them on (a dialog, a tab).
    ignoreHeld();
    giveBack();
    onclose();
    entry.run();
  }

  /** Closed with nothing chosen; a key still held does not go on to what
   * has the keys now (a terminal). */
  function leave() {
    ignoreHeld();
    giveBack();
    onclose();
  }

  function onkeydown(event: KeyboardEvent) {
    const inSecond = !!second?.contains(document.activeElement);
    const all = items(inSecond ? second : list);
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    let next: number | null = null;
    switch (event.key) {
      case "ArrowDown":
        next = (at + 1) % all.length;
        break;
      case "ArrowUp":
        next = (at <= 0 ? all.length : at) - 1;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = all.length - 1;
        break;
      case "ArrowRight": {
        const row = all[at];
        if (
          !inSecond &&
          row?.getAttribute("aria-haspopup") === "menu" &&
          row.getAttribute("aria-disabled") !== "true"
        )
          void openSecond(row.dataset.row ?? "", true);
        break;
      }
      case "ArrowLeft":
        if (inSecond) closeSecond(true);
        break;
      case "Escape":
        // One step back: not the sheet or the dialog around it.
        event.stopPropagation();
        if (inSecond) closeSecond(true);
        else leave();
        break;
      case "Tab":
        // The keys go on to the next control as usual.
        leave();
        return;
      default: {
        if (
          event.key.length !== 1 ||
          event.key === " " ||
          event.ctrlKey ||
          event.altKey ||
          event.metaKey
        )
          return;
        // The next entry that starts with the letter typed.
        const letter = event.key.toLowerCase();
        const after = [...all.slice(at + 1), ...all.slice(0, at + 1)];
        const found = after.find((item) =>
          item.dataset.label?.toLowerCase().startsWith(letter),
        );
        next = found ? all.indexOf(found) : null;
      }
    }
    event.preventDefault();
    if (next === null) return;
    if (!inSecond) closeSecond(false);
    all[next]?.focus();
  }

  $effect(() => {
    const inside = (target: EventTarget | null) =>
      target instanceof Node &&
      (list?.contains(target) || second?.contains(target));
    const pressed = (event: PointerEvent) => {
      if (inside(event.target)) return;
      if (opener?.contains(event.target as Node)) return;
      onclose();
    };
    // What it was opened from has moved from under it. Other parts scroll
    // on their own (a terminal, as its device writes).
    const scrolled = (event: Event) => {
      if (inside(event.target)) return;
      if (opener && (event.target as Node).contains(opener)) onclose();
    };
    // Escape closes it wherever the keys are (a click on it may have taken
    // them).
    const pressedKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || inside(event.target)) return;
      event.preventDefault();
      onclose();
    };
    const away = () => onclose();
    // Something else took the keys: a dialog, a question, a tab. The menu
    // would stay drawn over it.
    const focused = (event: FocusEvent) => {
      if (inside(event.target)) return;
      if (event.target === before && !anyOver()) return;
      if (opener?.contains(event.target as Node)) return;
      // The terminal of the tab the menu just brought forward asks for the
      // keys a moment later: it gets them once the menu closes.
      if (
        event.target instanceof HTMLElement &&
        event.target.matches(".xterm-helper-textarea") &&
        !anyOver()
      ) {
        before = event.target;
        enter(list, "first");
        return;
      }
      onclose();
    };
    window.addEventListener("focusin", focused);
    window.addEventListener("pointerdown", pressed, true);
    window.addEventListener("scroll", scrolled, true);
    window.addEventListener("keydown", pressedKey);
    window.addEventListener("resize", away);
    window.addEventListener("blur", away);
    return () => {
      window.removeEventListener("pointerdown", pressed, true);
      window.removeEventListener("scroll", scrolled, true);
      window.removeEventListener("keydown", pressedKey);
      window.removeEventListener("resize", away);
      window.removeEventListener("blur", away);
      window.removeEventListener("focusin", focused);
    };
  });
</script>

{#snippet rows(all: MenuEntry[], first: boolean)}
  <!-- Room for ticks and icons only where the list has some, so that its
       labels stay in one line. -->
  {@const ticks = all.some(
    (entry) => "checked" in entry && entry.checked !== undefined,
  )}
  {#each all as entry, index (keyOf(entry, index))}
    {@const key = keyOf(entry, index)}
    {#if "separator" in entry}
      <div class="separator" role="separator" aria-label={entry.label}>
        {#if entry.label}<span aria-hidden="true">{entry.label}</span>{/if}
      </div>
    {:else}
      {@const group = "entries" in entry ? entry : null}
      {@const item = "run" in entry ? entry : null}
      {@const Icon = entry.icon}
      <button
        type="button"
        class="item"
        class:danger={entry.danger}
        class:open={first && open === key}
        role={item?.checked === undefined ? "menuitem" : "menuitemcheckbox"}
        tabindex="-1"
        aria-checked={item?.checked}
        aria-disabled={entry.disabled ? "true" : undefined}
        aria-haspopup={group ? "menu" : undefined}
        aria-expanded={group ? open === key : undefined}
        aria-controls={group && open === key ? `${id}-second` : undefined}
        data-row={key}
        data-label={entry.label}
        title={entry.title}
        {...{ [marker]: entry.id }}
        {...entry.attributes}
        onpointerenter={() => (first ? rest(entry, key) : undefined)}
        onclick={(event) => {
          if (item) choose(item);
          // A press of Enter or Space (no pointer) takes the keys along.
          else if (!entry.disabled) void openSecond(key, event.detail === 0);
        }}
      >
        {#if ticks}
          <span class="tick">
            {#if item?.checked}<Check size={14} aria-hidden="true" />{/if}
          </span>
        {/if}
        {#if Icon}<Icon size={14} aria-hidden="true" />{/if}
        <span class="name">{entry.label}</span>
        {#if entry.shortcut}<kbd>{entry.shortcut}</kbd>{/if}
        {#if group}<ChevronRight size={14} aria-hidden="true" />{/if}
      </button>
    {/if}
  {/each}
{/snippet}

<!-- svelte-ignore a11y_interactive_supports_focus -->
<div
  class="menu"
  role="menu"
  aria-label={label}
  popover="manual"
  {...attributes}
  bind:this={list}
  {@attach lift}
  {onkeydown}
  style:left="{place?.left ?? 0}px"
  style:top="{place?.top ?? 0}px"
  style:max-height={place?.maxHeight ? `${place.maxHeight}px` : undefined}
  style:visibility={place ? "visible" : "hidden"}
>
  {@render rows(entries, true)}
</div>
{#if opened}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div
    id="{id}-second"
    class="menu"
    role="menu"
    aria-label={opened.label}
    popover="manual"
    data-second-menu
    bind:this={second}
    {@attach lift}
    {onkeydown}
    onpointerenter={() => clearTimeout(resting)}
    style:left="{secondPlace?.left ?? 0}px"
    style:top="{secondPlace?.top ?? 0}px"
    style:visibility={secondPlace ? "visible" : "hidden"}
  >
    {@render rows(opened.entries, false)}
  </div>
{/if}

<style>
  /* A popover brings its own box (centred, bordered, padded): replaced. */
  .menu {
    position: fixed;
    inset: auto;
    z-index: 25;
    display: grid;
    align-content: start;
    width: max-content;
    height: max-content;
    min-width: 12rem;
    max-width: calc(100vw - 8px);
    max-height: calc(100vh - 8px);
    margin: 0;
    padding: var(--space-1);
    overflow-x: hidden;
    overflow-y: auto;
    color: var(--text);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  .item {
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: var(--space-2);
    min-height: var(--control-height);
    padding: 0 var(--space-2-5);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: inherit;
    text-align: left;
    white-space: nowrap;
  }

  .item > :global(.lucide-icon) {
    flex: none;
    color: var(--muted);
  }

  .name {
    flex: 1;
  }

  .tick {
    display: inline-grid;
    width: 14px;
    flex: none;
  }

  .item:hover,
  .item.open,
  .item:focus-visible {
    background: var(--selected);
  }

  .item:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .item.danger {
    color: var(--danger);
  }

  .item[aria-disabled="true"] {
    color: var(--muted);
    cursor: default;
  }

  .item[aria-disabled="true"]:hover {
    background: none;
  }

  .separator {
    margin: var(--space-1) 0;
    border-top: 1px solid var(--border);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .separator:first-child {
    margin-top: 0;
    border-top: 0;
  }

  .separator span {
    display: block;
    padding: var(--space-1) var(--space-2-5) 0;
  }

  kbd {
    margin-left: var(--space-4);
    color: var(--muted);
    font-family: var(--font-ui);
    font-size: var(--text-xs);
  }
</style>
