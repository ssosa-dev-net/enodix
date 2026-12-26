// Dragging a tab out of its window (#209), into another window or outside
// every one, where it gets a window of its own. The page holding the tab has
// the pointer for the whole drag; the shell says which window is under it
// (`src-tauri/src/tab_drag.rs`). The move is the one of the tab's menu, begun
// only once the tab is dropped: a drag called off has let go of nothing.

import type { PaneId, TabId } from "./layout";
import {
  dropTab,
  onTabDraggedOver,
  tabDraggedOver,
  tabDragLeft,
  type Point,
} from "./windows";

/** A place in a pane's tabs: `index` counts its other tabs. */
export interface TabPlace {
  pane: PaneId;
  index: number;
}

/** How far outside the window (pixels) a drag still counts as inside: the
 * tab bar is at the window's very edge, and reordering tabs overshoots. */
const EDGE = 16;

/** Whether the pointer at `at` of this page has left the window. */
export function outside({ x, y }: Point): boolean {
  return (
    x < -EDGE || y < -EDGE || x >= innerWidth + EDGE || y >= innerHeight + EDGE
  );
}

/** Where a tab dropped at `at` of this page goes: into a pane's tab bar at
 * that place, or onto a pane (at the end of its tabs); null: nowhere. `tab`:
 * the one dragged, if it is this window's. */
export function dropPlace(at: Point, tab: TabId | null): TabPlace | null {
  const x = Math.min(Math.max(at.x, 0), innerWidth - 1);
  const y = Math.min(Math.max(at.y, 0), innerHeight - 1);
  const target = document
    .elementFromPoint(x, y)
    ?.closest<HTMLElement>("[data-pane]");
  if (!target) return null;
  const pane = Number(target.dataset.pane);
  const bar = target.closest("[data-tab-bar]");
  if (!bar) return { pane, index: Number.MAX_SAFE_INTEGER };
  const others = [...bar.querySelectorAll<HTMLElement>("[data-tab]")].filter(
    (element) => Number(element.dataset.tab) !== tab,
  );
  const index = others.filter((element) => {
    const box = element.getBoundingClientRect();
    return box.left + box.width / 2 < x;
  }).length;
  return { pane, index };
}

/** The pane a tab of another window would be dropped into now. */
export const arriving = $state<{ pane: PaneId | null }>({ pane: null });

/** Shows where another window's dragged tab would go, for as long as the
 * page lives. */
export function followTabDrags() {
  void onTabDraggedOver((at) => {
    arriving.pane = at && (dropPlace(at, null)?.pane ?? null);
  });
  // The dragging window has the pointer: seen here, the drag is over, though
  // nobody said so (that window closed or its page died).
  addEventListener("pointermove", () => (arriving.pane = null), true);
}

/** Why a tab cannot move to another window now; null: it can. `session`: what
 * the tab shows (undefined: a view), still `closed` if a layout brought it
 * back (#104). */
export function dragRefusal(
  session: { closed: boolean } | undefined,
  terminal: { moveRefusal: () => string | null } | null | undefined,
): string | null {
  if (!session) return "Only a session's tab can go to another window";
  if (session.closed) return "Not until it is connected";
  return terminal ? terminal.moveRefusal() : "Not until the session has opened";
}

/** What a window does with a tab of its own dragged out of it. */
interface Mover {
  /** Why the tab cannot move to another window now; null: it can. */
  refusal: (tab: TabId) => string | null;
  /** Moves it to the window `into` (`MAIN_WINDOW_ID`: the main one; null: a
   * new one), dropped there at `at`. */
  move: (tab: TabId, into: number | null, at: Point | null) => void;
  /** Tells the user why it did not move. */
  say: (why: string) => void;
}

/** How often the shell is asked again what is under the pointer (ms): WebKitGTK
 * tells the page of the first move outside its window, and then of none
 * until the button is up. */
const LOOK_EVERY = 100;

/** The drags of this window's tabs outside it. */
export class TabDragOut {
  #mover: Mover;
  /** What the shell is to be told next: where the pointer is, or null for
   * the drag gone; undefined: nothing new. */
  #next: Point | null | undefined;
  #telling: Promise<void> | null = null;
  #looking: ReturnType<typeof setInterval> | undefined;
  /** Whether the shell was last told of a place. */
  #shown = false;

  constructor(mover: Mover) {
    this.#mover = mover;
  }

  /** `tab` is dragged at `at`, outside this window; null: no longer. */
  over(tab: TabId, at: Point | null) {
    clearInterval(this.#looking);
    this.#look(tab, at);
    if (at) this.#looking = setInterval(() => this.#look(tab, at), LOOK_EVERY);
  }

  /** One that cannot move (any longer) is shown no place to go. */
  #look(tab: TabId, at: Point | null) {
    const place = at && this.#mover.refusal(tab) === null ? at : null;
    if (place || this.#shown) this.#ask(place);
    this.#shown = place !== null;
  }

  #ask(at: Point | null) {
    this.#next = at;
    this.#telling ??= this.#tell().finally(() => (this.#telling = null));
  }

  /** One at a time and only the latest: the pointer moves faster than the
   * shell is asked. */
  async #tell() {
    while (this.#next !== undefined) {
      const at = this.#next;
      this.#next = undefined;
      await (at ? tabDraggedOver(at) : tabDragLeft()).catch(() => {});
    }
  }

  /** `tab` was dropped at `at`, outside this window. */
  async drop(tab: TabId, at: Point) {
    clearInterval(this.#looking);
    this.#next = undefined;
    await this.#telling;
    const refusal = this.#mover.refusal(tab);
    if (refusal !== null) {
      // Whatever was last on its way: no window shows a place any longer.
      this.#shown = false;
      this.#ask(null);
      this.#mover.say(`The tab did not move: ${refusal}.`);
      return;
    }
    let dropped;
    try {
      dropped = await dropTab(tab, at);
    } catch (reason) {
      this.#mover.say(`The tab did not move: ${reason}`);
      return;
    }
    if (dropped.kind === "stays") return;
    const into = dropped.kind === "into" ? dropped.window : null;
    this.#mover.move(tab, into, dropped.at);
  }
}
