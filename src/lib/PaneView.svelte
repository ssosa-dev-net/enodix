<script lang="ts" module>
  import Columns2 from "@lucide/svelte/icons/columns-2";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import Plus from "@lucide/svelte/icons/plus";
  import Rows2 from "@lucide/svelte/icons/rows-2";
  import SquareX from "@lucide/svelte/icons/square-x";
  import X from "@lucide/svelte/icons/x";
  import type { Attachment } from "svelte/attachments";
  import type {
    LayoutNode,
    SplitNode,
    PaneId,
    SplitDirection,
    TabId,
    ViewName,
  } from "./layout";
  import type { Environment, Role } from "./workspace";
  import type { Point } from "./windows";

  /** What a tab shows about its session, or about its view (#68). */
  export interface TabInfo {
    /** The view the tab shows; null for a session's tab. A view tab has
     * the view's icon and no connection state, and is never a member. */
    view: ViewName | null;
    /** The host name (or address, or serial port). */
    name: string;
    /** More detail, for the tooltip (`user@host:port`). */
    title: string;
    role: Role | null;
    /** The host's environment, which colours the tab; null: none. */
    environment: Environment | null;
    state: "connecting" | "connected" | "disconnected";
    /** Whether the tab is in the multi-send group. */
    member: boolean;
    /** What the tab did while it was not shown and has not been looked at
     * since (#106): printed something, or rang the bell (which counts for
     * more). */
    unseen?: "output" | "bell" | null;
    /** Whether the user gave it a name of its own (`name` is that). */
    renamed?: boolean;
  }

  export interface PaneHandlers {
    tab: (tab: TabId) => TabInfo | null;
    activate: (tab: TabId) => void;
    activatePane: (pane: PaneId) => void;
    close: (tab: TabId) => void;
    /** `index` counts the target pane's other tabs. */
    move: (tab: TabId, pane: PaneId, index: number) => void;
    /** The tab is dragged outside the window, the pointer at `at` of the
     * page (#209); null: back inside, or called off. */
    dragOut?: (tab: TabId, at: Point | null) => void;
    /** The tab was dropped at `at`, outside the window. */
    dropOut?: (tab: TabId, at: Point) => void;
    newTab: (pane: PaneId) => void;
    split: (pane: PaneId, direction: SplitDirection) => void;
    closePane: (pane: PaneId) => void;
    /** The tab being renamed in its bar (#106); null: none. */
    renaming?: () => TabId | null;
    startRename?: (tab: TabId) => void;
    /** Ends a rename: `name` is the new one, "" gives the default back,
     * null leaves it as it was. */
    rename?: (tab: TabId, name: string | null) => void;
    /** Opens the list of the pane's tabs, with every full name, at x, y. */
    tabList?: (pane: PaneId, x: number, y: number) => void;
    /** Moves a divider (#103): `pane` is the branch's `edgePane`;
     * `ratio` is the part before it taking that much of the two parts'
     * room, null evening them. */
    divider: (
      pane: PaneId,
      direction: SplitDirection,
      ratio: number | null,
    ) => void;
    /** Adds every tab of the pane to the multi-send group. */
    joinPane: (pane: PaneId) => void;
    /** Gives the shown terminal the keys again (a menu of the bar closed). */
    refocus: () => void;
    /** Opens the tab's context menu (its session's actions) at x, y. */
    menu: (tab: TabId, x: number, y: number) => void;
    /** Attaches to each pane's body, where its terminal is placed. */
    body: (pane: PaneId) => Attachment<HTMLElement>;
  }
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import PaneView from "./PaneView.svelte";
  import { edgePane, panesOf } from "./layout";
  import { preferences } from "./preferences.svelte";
  import SplitDivider from "./SplitDivider.svelte";
  import RoleIcon from "./RoleIcon.svelte";
  import { VIEWS } from "./views";
  import { ENVIRONMENT_NAMES } from "./paste";
  import WindowControls from "./WindowControls.svelte";
  import SessionMenu, { type SessionAction } from "./SessionMenu.svelte";
  import { wheelSideways } from "./sideways";
  import { arriving, dropPlace, outside } from "./tabDrag.svelte";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";

  interface Props {
    node: LayoutNode;
    activePane: PaneId;
    /** Whether there is more than one pane (each can then be closed). */
    several: boolean;
    handlers: PaneHandlers;
    /** Whether the pane (or split) reaches the window's top edge: its tab
     * bar is then part of the window's top bar, and drags the window
     * (#80). */
    top?: boolean;
    /** Whether it reaches the window's right edge: the top-right pane's
     * bar ends with the window's buttons. */
    right?: boolean;
    /**
     * Whether a pane offers a new connection (its bar's new tab, an empty
     * pane's Connect here) and multi-send (joining the pane); a session
     * window's (#85) offers neither, only split and close pane.
     */
    connects?: boolean;
    /** The share of its split's room (#103). */
    grow?: number;
  }

  let {
    node,
    activePane,
    several,
    handlers,
    top = true,
    right = true,
    connects = true,
    grow = 1,
  }: Props = $props();

  /** The divider being dragged, after the child `index`: its ratio now. */
  let live = $state<{ index: number; ratio: number } | null>(null);
  // Kept after the release, until the core answers with a layout: the panes
  // do not jump back and forth.
  $effect(() => {
    void node;
    live = null;
  });

  /** Child `index`'s share, with the divider being dragged applied. */
  function shareOf(split: SplitNode, index: number): number {
    const shares = split.shares;
    if (live && (index === live.index || index === live.index + 1)) {
      const pair = shares[live.index] + shares[live.index + 1];
      return index === live.index ? pair * live.ratio : pair * (1 - live.ratio);
    }
    return shares[index];
  }

  const STATE_TEXT = {
    connecting: "Connecting",
    connected: "Connected",
    disconnected: "Disconnected",
  };

  /** Pixels the pointer moves before a press on a tab becomes a drag. */
  const DRAG_THRESHOLD = 5;

  /** The tab being pressed or dragged. */
  let drag = $state<{
    tab: TabId;
    x: number;
    y: number;
    moving: boolean;
    /** Outside the window (#209). */
    out: boolean;
  } | null>(null);
  /** Set just after a drag ends, so the click that follows does nothing. */
  let dragged = false;

  /** Like the tabs, the pane's tools leave the keys where they were (the
   * terminal): a mouse click on Split right took them (#94). */
  function keepKeys(event: MouseEvent) {
    event.preventDefault();
  }

  /** Whether the pane offers to add its tabs to the multi-send group: a
   * session tab of it is not a member yet. */
  function joinable(tabs: TabId[]): boolean {
    return (
      connects &&
      tabs.some((tab) => {
        const info = handlers.tab(tab);
        return info !== null && !info.view && !info.member;
      })
    );
  }

  // The "…" holds what is not done every day (adding the pane's tabs to the
  // multi-send group, #705), and the pane's tools by name. In a narrow bar the
  // tools give way first; once they no longer fit, they fold into it, with
  // the new-tab button (#100: clipped, they could not be clicked at all; the
  // "…" alone left no room for the window's buttons).
  let bar = $state<HTMLElement>();
  let tools = $state<HTMLElement>();
  let spacer = $state<HTMLElement>();
  let more = $state<HTMLButtonElement>();
  /** Whether the tools are folded into the "…" button. */
  let folded = $state(false);
  /** Where the "…" menu is open; null: closed. */
  let toolsMenu = $state<{ x: number; y: number } | null>(null);

  /** Folds the tools when they are clipped, and unfolds them once the
   * room they would take (the free space and the "…" button's) is there. */
  function fitTools() {
    if (!bar || !tools || !spacer) return;
    const natural = tools.scrollWidth;
    if (!folded) {
      if (natural > tools.clientWidth + 0.5) folded = true;
      return;
    }
    const gap = parseFloat(getComputedStyle(bar).columnGap) || 0;
    // Unfolded, the new-tab button comes back too (as wide as the "…",
    // which stays while the pane's tabs can join the multi-send group).
    const button = (more?.offsetWidth ?? 0) + gap;
    const stays = node.kind === "pane" && joinable(node.tabs);
    const needed = natural + (connects ? button : 0) + (stays ? button : 0);
    // The spacer keeps its least width (room to drag the window, #120).
    const kept = parseFloat(getComputedStyle(spacer).minWidth) || 0;
    // Tabs that scroll give up what they have over their least width.
    const tabs = bar.querySelector<HTMLElement>(".tabs");
    const given =
      tabs && !bar.closest(".pane.corner")
        ? Math.max(
            0,
            tabs.clientWidth -
              (parseFloat(getComputedStyle(tabs).minWidth) || 0),
          )
        : 0;
    if (needed <= spacer.clientWidth - kept + button + given) folded = false;
  }

  $effect(() => {
    if (node.kind !== "pane" || !bar) {
      folded = false;
      return;
    }
    const watched = [bar, tools, spacer, bar.querySelector(".tabs")];
    const observer = new ResizeObserver(() => fitTools());
    for (const element of watched) if (element) observer.observe(element);
    fitTools();
    return () => observer.disconnect();
  });

  // A tool appearing or going (Close pane, multi-send) changes the room
  // they need: measured again.
  $effect(() => {
    void several;
    if (node.kind === "pane") void joinable(node.tabs);
    queueMicrotask(fitTools);
  });

  function openToolsMenu() {
    if (toolsMenu) {
      toolsMenu = null;
      return;
    }
    const box = more?.getBoundingClientRect();
    if (box) toolsMenu = { x: box.right - 192, y: box.bottom + 2 };
  }

  /** The tools, as the "…" menu offers them. */
  function toolEntries(pane: PaneId, tabs: TabId[]): SessionAction[] {
    return [
      ...(connects
        ? [
            {
              id: "new-tab",
              label: "New connection in this pane",
              run: () => handlers.newTab(pane),
            },
          ]
        : []),
      ...(joinable(tabs)
        ? [
            {
              id: "join-pane",
              label: "Add this pane's tabs to multi-send",
              run: () => handlers.joinPane(pane),
            },
          ]
        : []),
      {
        id: "split-right",
        label: "Split right",
        run: () => handlers.split(pane, "right"),
      },
      {
        id: "split-down",
        label: "Split down",
        run: () => handlers.split(pane, "down"),
      },
      ...(several
        ? [
            {
              id: "close-pane",
              label: "Close pane",
              title: "Its tabs move to the pane next to it",
              run: () => handlers.closePane(pane),
            },
          ]
        : []),
    ];
  }

  function onpointerdown(event: PointerEvent, tab: TabId) {
    if (event.button !== 0) return;
    if (
      (event.target as Element).closest("[data-tab-close], [data-tab-rename]")
    )
      return;
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
    dragged = false;
    drag = {
      tab,
      x: event.clientX,
      y: event.clientY,
      moving: false,
      out: false,
    };
  }

  function onpointermove(event: PointerEvent) {
    if (!drag) return;
    const at = { x: event.clientX, y: event.clientY };
    if (Math.hypot(at.x - drag.x, at.y - drag.y) >= DRAG_THRESHOLD)
      drag.moving = true;
    if (!drag.moving) return;
    const out = outside(at);
    if (out) handlers.dragOut?.(drag.tab, at);
    else if (drag.out) handlers.dragOut?.(drag.tab, null);
    drag.out = out;
  }

  /** Calls the drag off: the tab stays where it is. */
  function endDrag() {
    if (drag?.out) handlers.dragOut?.(drag.tab, null);
    drag = null;
  }

  // Escape calls a drag off, and is not typed in the terminal that has the
  // keys.
  const dragging = $derived(drag?.moving ?? false);
  $effect(() => {
    if (!dragging) return;
    const cancel = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopImmediatePropagation();
      endDrag();
      // The release that follows is not a click on the tab either.
      dragged = true;
      addEventListener("pointerup", () => setTimeout(() => (dragged = false)), {
        once: true,
        capture: true,
      });
    };
    addEventListener("keydown", cancel, true);
    return () => removeEventListener("keydown", cancel, true);
  });
  // The pane may go while a tab of it is dragged, too.
  $effect(() => () => untrack(endDrag));
  // A tab that goes while it is dragged (its session closed by itself) takes
  // the pointer's events with it.
  $effect(() => {
    if (drag && !(node.kind === "pane" && node.tabs.includes(drag.tab)))
      untrack(endDrag);
  });

  /** Drops the dragged tab where the pointer is (`dropPlace`), or outside
   * the window (#209). */
  function onpointerup(event: PointerEvent) {
    const ended = drag;
    drag = null;
    if (!ended?.moving) return;
    // The click that may follow the drag is not a click on the tab.
    dragged = true;
    setTimeout(() => (dragged = false));
    const at = { x: event.clientX, y: event.clientY };
    if (outside(at)) {
      handlers.dropOut?.(ended.tab, at);
      return;
    }
    if (ended.out) handlers.dragOut?.(ended.tab, null);
    const place = dropPlace(at, ended.tab);
    if (place) handlers.move(ended.tab, place.pane, place.index);
  }

  /** The name typed in a tab being renamed. */
  let renameText = $state("");
  /** Set once a rename has ended, so that the input's blur adds nothing. */
  let renameEnded = false;

  /** Puts the field on its text and selects it, as it appears. */
  function focusName(element: HTMLInputElement) {
    renameEnded = false;
    element.focus();
    // After the field has taken its text: setting a value drops a selection.
    void tick().then(() => element.select());
  }

  function endRename(tab: TabId, name: string | null) {
    if (renameEnded) return;
    renameEnded = true;
    handlers.rename?.(tab, name);
  }

  function onclick(tab: TabId) {
    if (!dragged) handlers.activate(tab);
  }
</script>

{#if node.kind === "split"}
  <div
    class="split {node.direction}"
    class:corner={top && right}
    style:flex-grow={grow}
  >
    {#each node.children as child, index (child.kind === "pane" ? `p${child.id}` : `s${panesOf(child)[0].id}`)}
      {@const last = index === node.children.length - 1}
      {#if index > 0}
        {@const before = node.shares[index - 1]}
        <SplitDivider
          direction={node.direction}
          ratio={before / (before + node.shares[index])}
          onlive={(ratio) => {
            if (ratio !== null) live = { index: index - 1, ratio };
          }}
          oncommit={(ratio) =>
            handlers.divider(
              edgePane(node.children[index - 1]),
              node.direction,
              ratio,
            )}
        />
      {/if}
      <PaneView
        grow={shareOf(node, index)}
        node={child}
        {activePane}
        {several}
        {handlers}
        top={top && (node.direction === "right" || index === 0)}
        right={right && (node.direction === "down" || last)}
        {connects}
      />
    {/each}
  </div>
{:else}
  {@const pane = node}
  {@const info = pane.active === null ? null : handlers.tab(pane.active)}
  <div
    class="pane"
    class:several
    class:active={pane.id === activePane}
    class:resting={several && pane.id !== activePane}
    class:corner={top && right}
    style:flex-grow={grow}
    data-pane={pane.id}
  >
    <!-- At the top, the bar's empty parts drag the window and a double
         click maximizes it; a tab, a button or a field never does (Tauri's
         drag region skips them). -->
    <div
      class="bar"
      class:framed={top && right}
      class:arriving={arriving.pane === pane.id}
      data-arriving={arriving.pane === pane.id || undefined}
      bind:this={bar}
      data-tab-bar={pane.id}
      data-pane={pane.id}
      data-window-bar={top || undefined}
      data-tauri-drag-region={top ? "deep" : undefined}
    >
      <div
        class="tabs"
        role="tablist"
        aria-label="Tabs"
        onwheel={wheelSideways}
      >
        {#each pane.tabs as tab (tab)}
          {@const info = handlers.tab(tab)}
          {#if info}
            <div
              class="tab"
              class:dragging={drag?.tab === tab && drag.moving}
              role="tab"
              tabindex="-1"
              aria-selected={pane.active === tab}
              data-tab={tab}
              data-tab-view={info.view ?? undefined}
              data-tab-state={info.view ? undefined : info.state}
              data-tab-unseen={info.unseen ?? undefined}
              data-tab-renamed={info.renamed ? "" : undefined}
              data-environment={info.environment}
              data-multi-send={info.member
                ? info.state === "connected"
                  ? "receiving"
                  : "not-receiving"
                : undefined}
              title={info.view
                ? info.title
                : `${info.title} (${STATE_TEXT[info.state]}${info.environment ? `, ${ENVIRONMENT_NAMES[info.environment]}` : ""}${info.member ? ", in the multi-send group" : ""})`}
              {@attach (element) => {
                // The shown tab stays in sight when the tabs overflow, and
                // as the pane gets narrower.
                if (pane.active !== tab) return;
                const show = () =>
                  element.scrollIntoView({
                    block: "nearest",
                    inline: "nearest",
                  });
                show();
                const strip = element.parentElement;
                if (!strip) return;
                const sizes = new ResizeObserver(show);
                sizes.observe(strip);
                return () => sizes.disconnect();
              }}
              onpointerdown={(event) => onpointerdown(event, tab)}
              {onpointermove}
              {onpointerup}
              onpointercancel={endDrag}
              onlostpointercapture={endDrag}
              onmousedown={(event) => {
                // The keys stay with the terminal.
                if (
                  !(event.target as Element).closest(
                    "[data-tab-close], [data-tab-rename]",
                  )
                )
                  event.preventDefault();
              }}
              onclick={() => onclick(tab)}
              ondblclick={(event) => {
                // On the tab, not on its name: a press on the tab captures
                // the pointer, so the second click reaches the tab itself.
                if (info.view || !handlers.startRename) return;
                if ((event.target as Element).closest("[data-tab-close]"))
                  return;
                handlers.startRename(tab);
              }}
              onauxclick={(event) => {
                if (event.button === 1) handlers.close(tab);
              }}
              oncontextmenu={(event) => {
                event.preventDefault();
                handlers.menu(tab, event.clientX, event.clientY);
              }}
              onkeydown={(event) => {
                if (event.key === "Enter" || event.key === " ")
                  handlers.activate(tab);
              }}
            >
              {#if info.view}
                {@const Icon = VIEWS[info.view].icon}
                <span class="view-icon"
                  ><Icon size={14} aria-hidden="true" /></span
                >
              {:else}
                <span class="state-mark {info.state}" aria-hidden="true"></span>
              {/if}
              {#if info.role}
                <span class="role"><RoleIcon role={info.role} /></span>
              {/if}
              {#if handlers.renaming?.() === tab}
                <input
                  class="rename"
                  data-tab-rename
                  name="tab-name"
                  aria-label="Name of this tab"
                  placeholder={info.title}
                  maxlength="80"
                  autocomplete="off"
                  bind:value={renameText}
                  {@attach (element) => {
                    // Once, as the field appears: not again when the tab
                    // changes under what is being typed.
                    untrack(() => {
                      renameText = info.renamed ? info.name : "";
                      focusName(element);
                    });
                  }}
                  onkeydown={(event) => {
                    event.stopPropagation();
                    if (event.key === "Enter") {
                      event.preventDefault();
                      endRename(tab, renameText);
                    } else if (event.key === "Escape") {
                      event.preventDefault();
                      endRename(tab, null);
                    }
                  }}
                  onblur={() => endRename(tab, renameText)}
                  onclick={(event) => event.stopPropagation()}
                  ondblclick={(event) => event.stopPropagation()}
                />
              {:else}
                <span class="name" class:unseen={info.unseen} data-tab-name
                  >{info.name}</span
                >
              {/if}
              {#if info.unseen}
                <span
                  class="mark"
                  class:bell={info.unseen === "bell"}
                  data-tab-mark={info.unseen}
                  aria-hidden="true"
                ></span>
                <span class="visually-hidden"
                  >{info.unseen === "bell"
                    ? "Rang the bell"
                    : "Has new output"}</span
                >
              {/if}
              {#if info.member}
                <span class="member" data-tab-multi-send>Multi</span>
              {/if}
              {#if info.environment}
                <span
                  class="env-line {info.environment}"
                  class:over={!info.view && info.state === "disconnected"}
                  data-tab-production={info.environment === "production"
                    ? ""
                    : undefined}
                  aria-hidden="true"
                ></span>
                <span class="visually-hidden"
                  >{ENVIRONMENT_NAMES[info.environment]}</span
                >
              {/if}
              {#if !info.view}
                <span class="visually-hidden">{STATE_TEXT[info.state]}</span>
              {/if}
              <button
                class="close"
                data-tab-close
                aria-label={`Close ${info.name}`}
                title="Close (Ctrl+Shift+W)"
                onclick={(event) => {
                  event.stopPropagation();
                  handlers.close(tab);
                }}><X size={13} aria-hidden="true" /></button
              >
            </div>
          {/if}
        {/each}
      </div>
      {#if pane.tabs.length > 1 && handlers.tabList}
        <button
          class="icon"
          data-tab-list
          aria-label="List this pane's tabs"
          title="List this pane's tabs"
          onclick={(event) => {
            const box = event.currentTarget.getBoundingClientRect();
            handlers.tabList?.(pane.id, box.left, box.bottom);
          }}
          onmousedown={keepKeys}
          ><ChevronDown size={16} aria-hidden="true" /></button
        >
      {/if}
      {#if connects && !folded}
        <button
          class="icon"
          data-new-tab
          aria-label="New connection in this pane"
          title="New connection in this pane"
          onclick={() => handlers.newTab(pane.id)}
          ><Plus size={16} aria-hidden="true" /></button
        >
      {/if}
      <span class="spacer" bind:this={spacer}></span>
      <!-- Next to the window's buttons, these give way first in a narrow
           pane, then fold into the "…" button (#100). -->
      <div class="tools" class:folded bind:this={tools} inert={folded}>
        <button
          class="icon"
          data-split="right"
          aria-label="Split right"
          title="Split right"
          onclick={() => handlers.split(pane.id, "right")}
          onmousedown={keepKeys}
        >
          <Columns2 size={15} aria-hidden="true" />
        </button>
        <button
          class="icon"
          data-split="down"
          aria-label="Split down"
          title="Split down"
          onclick={() => handlers.split(pane.id, "down")}
          onmousedown={keepKeys}
        >
          <Rows2 size={15} aria-hidden="true" />
        </button>
        {#if several}
          <button
            class="icon"
            data-close-pane
            aria-label="Close pane"
            title="Close pane (its tabs move to the pane next to it)"
            onclick={() => handlers.closePane(pane.id)}
            onmousedown={keepKeys}
          >
            <SquareX size={15} aria-hidden="true" />
          </button>
        {/if}
      </div>
      {#if folded || joinable(pane.tabs)}
        <button
          class="icon"
          bind:this={more}
          data-pane-menu
          data-pane-tools-more={folded ? "" : undefined}
          aria-label="Pane actions"
          title="Pane actions: multi-send, split, close pane"
          aria-haspopup="menu"
          aria-expanded={toolsMenu !== null}
          onclick={openToolsMenu}
          onmousedown={keepKeys}
        >
          <Ellipsis size={16} aria-hidden="true" />
        </button>
      {/if}
      {#if toolsMenu}
        <SessionMenu
          entries={toolEntries(pane.id, pane.tabs)}
          x={toolsMenu.x}
          y={toolsMenu.y}
          opener={more}
          onclose={() => {
            toolsMenu = null;
            handlers.refocus();
          }}
        />
      {/if}
      {#if top && right}
        <WindowControls />
      {/if}
    </div>
    <div class="body" data-pane={pane.id} {@attach handlers.body(pane.id)}>
      {#if !connects && pane.active === null}
        <!-- A session window has no connect view (#85). -->
        <div class="empty" data-empty-pane="drop">
          <p>Drag a tab into this pane.</p>
        </div>
      {:else if pane.active === null && pane.id !== activePane}
        <div class="empty">
          <button onclick={() => handlers.activatePane(pane.id)}
            >Connect here</button
          >
          <p>Or drag a tab into this pane.</p>
        </div>
      {/if}
    </div>
    <!-- Drawn over the pane, tab and all: it never changes the terminal's
         size. One pane alone gets it while a question about production is
         open (the style below). -->
    {#if info?.environment === "production"}
      <div
        class="frame"
        class:on={info.member ||
          preferences.current.alwaysFrameProduction ||
          (several && pane.id === activePane)}
        class:alone={!several}
        class:ended={info.state === "disconnected"}
        data-production-frame={pane.id}
        aria-hidden="true"
      ></div>
    {:else if several && pane.id === activePane}
      <!-- The keys go here: the same frame, without production's colour. -->
      <div
        class="frame on calm"
        class:lined={!!info?.environment}
        data-active-frame={pane.id}
        aria-hidden="true"
      ></div>
    {/if}
  </div>
{/if}

<style>
  .split {
    display: flex;
    min-width: 0;
    min-height: 0;
    flex: 1 1 0;
    background: var(--border);
  }

  /* The panes and splits give way in a narrow window, the top-right pane
     last: it keeps room for one tab, an empty part that drags the window,
     the "…" button and the window's buttons (#120: narrower, those left
     the window). Its splits are as wide as it needs (their other panes
     count for nothing, so tab names never widen them). */
  .split,
  .pane {
    contain: inline-size;
  }

  .split.corner {
    contain: none;
    min-width: min-content;
  }

  .pane.corner {
    min-width: var(--corner-pane-min);
  }

  .split.right {
    flex-direction: row;
  }

  .split.down {
    flex-direction: column;
  }

  /* Production has the keys, and there is another pane to mistake it for. */
  .frame {
    position: absolute;
    inset: 0;
    z-index: 4;
    display: none;
    pointer-events: none;
    border: var(--env-line-width) solid var(--env-production);
  }

  .frame.calm {
    border-color: var(--border-strong);
  }

  /* Its environment's line is that side of the frame. */
  .frame.calm.lined {
    border-left-color: transparent;
  }

  .frame.on,
  :global(
      :has(
        > .slot:not([hidden])
          :is(
            [data-paste-confirm="production"],
            [data-steps-confirm="production"],
            [data-variables-for="production"]
          )
      )
    )
    > .pane
    > .frame.alone {
    display: block;
  }

  .frame.ended {
    border-color: var(--state-disconnected);
  }

  .pane {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    background: var(--bg);
    /* A pane squeezed narrower than its bar clips it rather than drawing
       over the pane beside it (clip: never scrolled, as by a tab brought
       into view). */
    overflow: clip;
  }

  .bar {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
    min-width: 0;
    min-height: 38px;
    padding: 0 var(--space-1-5);
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }

  /* The window's buttons sit flush with the window's top-right corner. */
  .bar.framed {
    padding-right: 0;
  }

  .bar.framed > :global([data-window-controls]) {
    margin-left: var(--space-1-5);
  }

  /* A narrow pane's tools give way first (clipped), so that the shown tab
     and the window's buttons stay in sight. */
  .tools {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
    flex: 0 100 auto;
    min-width: 0;
    overflow: hidden;
  }

  /* Folded into the "…" button: no room taken, still measured. */
  .tools.folded {
    flex: 0 0 0;
    visibility: hidden;
  }

  .tabs {
    display: flex;
    align-items: stretch;
    align-self: stretch;
    min-width: 0;
    flex: 0 1 auto;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .tabs:has([data-tab]) {
    min-width: 3.5rem;
  }

  /* Away from the window's buttons there is more room: many tabs scroll
     first, and the tools fold only once the pane itself is narrow. */
  .pane:not(.corner) .tools:not(.folded) {
    flex-shrink: 1;
  }

  .pane:not(.corner) .tabs {
    flex-shrink: 100000;
  }

  .pane:not(.corner) .tabs:has([data-tab]) {
    min-width: 6rem;
  }

  .pane:not(.corner) .tabs:has([data-tab] ~ [data-tab]) {
    min-width: 12rem;
  }

  .tab {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    flex: 0 0 auto;
    max-width: 14rem;
    padding: 0 var(--space-1-5) 0 var(--space-3);
    font-size: var(--text-sm);
    color: var(--muted);
    background: transparent;
    cursor: pointer;
    user-select: none;
    touch-action: none;
  }

  .tab:hover {
    color: var(--text);
  }

  /* A tab dragged from another window would go into this pane (#209). */
  .bar.arriving {
    box-shadow: inset 0 0 0 2px var(--accent);
  }

  /* A tab not shown that printed something or rang the bell (#106). */
  .name.unseen {
    color: var(--text);
    font-weight: var(--weight-semibold);
  }

  .mark {
    flex: none;
    width: 0.5rem;
    height: 0.5rem;
    border-radius: 50%;
    background: var(--accent);
  }

  .mark.bell {
    background: var(--warning);
    box-shadow: 0 0 0 2px var(--warning-bg);
  }

  .rename {
    width: 9rem;
    min-width: 0;
    min-height: 0;
    padding: 0 var(--space-1);
    font: inherit;
    color: var(--text);
    background: var(--input);
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
    user-select: text;
  }

  .tab[aria-selected="true"] {
    color: var(--text);
    background: var(--surface-raised);
  }

  /* Production cannot be mistaken for anything else: a red ground, shown
     or not, beside its solid line. */
  .tab[data-environment="production"] {
    background: color-mix(
      in srgb,
      var(--env-production-bg) 50%,
      var(--surface)
    );
  }

  .tab[data-environment="production"][aria-selected="true"] {
    background: var(--env-production-bg);
  }

  .member {
    flex: 0 0 auto;
    padding: 0 var(--space-1-5);
    border: 1px solid var(--multi-send);
    border-radius: var(--radius-sm);
    color: var(--multi-send-text);
    background: var(--multi-send-bg);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
  }

  /* The pane that has the keys, among several: a bar over its shown tab,
     and the other panes' tabs all quiet. */
  .pane.several.active .tab[aria-selected="true"]::before {
    content: "";
    position: absolute;
    inset: 0 0 auto;
    /* A border, which stays in the system's contrast themes. */
    border-top: var(--env-line-width) solid var(--accent);
    pointer-events: none;
  }

  /* Under the red frame, not covered by it: several panes can be framed. */
  .pane.several.active:has(> .frame.on) .tab[aria-selected="true"]::before {
    top: var(--env-line-width);
  }

  .pane.resting .tab[aria-selected="true"] {
    color: var(--muted);
  }

  .tab[data-multi-send] {
    outline: 1px dashed var(--multi-send);
    outline-offset: -2px;
  }

  .tab[data-multi-send="not-receiving"] .member {
    border-style: dashed;
  }

  .tab.dragging {
    opacity: 0.6;
    cursor: grabbing;
  }

  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .view-icon {
    display: inline-flex;
    flex: 0 0 auto;
    color: var(--accent);
  }

  .role {
    display: inline-flex;
  }

  .close {
    display: inline-grid;
    place-items: center;
    min-height: 0;
    padding: var(--space-0-5);
    color: var(--muted);
    background: none;
    border: none;
    border-radius: var(--radius-sm);
  }

  .close:hover:not(:disabled) {
    color: var(--text);
    background: var(--selected);
  }

  .icon {
    flex: 0 0 auto;
    display: inline-grid;
    place-items: center;
    width: var(--pane-tool-size);
    height: var(--pane-tool-size);
    min-height: 0;
    padding: 0;
    color: var(--muted);
    background: none;
    border: none;
    border-radius: var(--radius-md);
  }

  .icon:hover:not(:disabled) {
    color: var(--text);
    background: var(--surface-raised);
  }

  .spacer {
    flex: 1 1 auto;
  }

  /* The top-right bar always keeps an empty part to drag the window by. */
  .bar.framed .spacer {
    min-width: var(--space-6);
  }

  .body {
    min-width: 0;
    min-height: 0;
    position: relative;
  }

  .empty {
    height: 100%;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--space-2);
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .empty p {
    margin: 0;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
