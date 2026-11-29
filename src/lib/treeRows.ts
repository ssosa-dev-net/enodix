// The Hosts view's tree as the rows it shows, in order (#146): a folder's
// folders first, each followed by its own rows when it is open, then its
// hosts. The tree draws these rows, and with thousands of them only those
// on screen (`rowWindow`), so that a filter showing every host, a keystroke
// in it or scrolling costs what a screenful costs.

import type { Folder, Host } from "./workspace";

export type TreeRow =
  | { kind: "folder"; folder: Folder; depth: number; open: boolean }
  | { kind: "host"; host: Host; parent: string; depth: number };

/**
 * The rows of `tree` (its own row not among them): folders that
 * `folderShown`, opened as `expanded` says, and hosts that `hostShown`.
 */
export function treeRows(
  tree: Folder,
  expanded: Record<string, boolean>,
  folderShown: (path: string) => boolean,
  hostShown: (id: string) => boolean,
): TreeRow[] {
  const rows: TreeRow[] = [];
  const walk = (folder: Folder, depth: number) => {
    for (const child of folder.folders) {
      if (!folderShown(child.path)) continue;
      const open = !!expanded[child.path];
      rows.push({ kind: "folder", folder: child, depth, open });
      if (open) walk(child, depth + 1);
    }
    for (const host of folder.hosts) {
      if (hostShown(host.id)) {
        rows.push({ kind: "host", host, parent: folder.path, depth });
      }
    }
  };
  walk(tree, 0);
  return rows;
}

/** A row's key and the path its row carries (`data-path`). */
export function rowPath(row: TreeRow): string {
  return row.kind === "folder" ? row.folder.path : row.host.id;
}

/** From this many rows on, only the rows on screen are drawn. Below it
 * every row is in the page, as it always was. */
export const VIRTUAL_FROM = 400;

/** Rows drawn beyond each edge of the screen, so that a quick scroll does
 * not show a gap before the next frame. */
export const OVERSCAN = 12;

/**
 * The rows to draw, `start` to `end` (not included), when the list is
 * scrolled `offset` pixels past its top (negative: its top is still below
 * the top of the view), the view is `height` pixels tall and each row
 * `rowHeight` pixels.
 */
export function rowWindow(
  count: number,
  offset: number,
  height: number,
  rowHeight: number,
  overscan = OVERSCAN,
): { start: number; end: number } {
  if (count === 0 || rowHeight <= 0) return { start: 0, end: 0 };
  const first = Math.floor(Math.max(0, offset) / rowHeight);
  const shown = Math.ceil((height + Math.min(0, offset)) / rowHeight) + 1;
  const start = Math.min(count, Math.max(0, first - overscan));
  const end = Math.min(count, first + Math.max(0, shown) + overscan);
  return { start, end: Math.max(start, end) };
}

/**
 * Where to scroll a view so that row `index` is wholly in it, moving as
 * little as possible ("nearest"); null when it already is. `listTop` is
 * where the list starts in the scrolled content.
 */
export function scrollToRow(
  index: number,
  rowHeight: number,
  listTop: number,
  scrollTop: number,
  height: number,
): number | null {
  const top = listTop + index * rowHeight;
  const bottom = top + rowHeight;
  if (top < scrollTop) return top;
  if (bottom > scrollTop + height) return bottom - height;
  return null;
}
