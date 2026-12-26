// Files dragged out of the Files tab to the desktop or another program (#167):
// the shell's part (`drag_out.rs`), and when a press on a name becomes a drag.

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Added, FolderStarted, TransferUpdate } from "./files";

/** What is dragged: files of the folder shown, or one folder of it. */
export type Dragged =
  | {
      kind: "files";
      files: { name: string; size: number | null; modified: number | null }[];
    }
  | { kind: "folder"; name: string };

/** How a drag ended. */
export type DragEnd =
  /** Given up, or let go where nothing takes files. */
  | { kind: "nowhere" }
  /** Dropped in this folder of this computer: download it there. */
  | { kind: "into"; folder: string }
  /** Dropped where this computer cannot write to by path. */
  | { kind: "elsewhere" }
  /** Taken by a program that asks for the files itself: the news tells. */
  | { kind: "handed" };

/** What happens with files another program took. */
export type DragNews =
  | { kind: "files"; added: Added[] }
  | { kind: "folder"; name: string; started: FolderStarted }
  | { kind: "failed"; reason: string }
  /** The program is done with them and asked for none. */
  | { kind: "unused" };

/** Whether files can be dragged out of the app on this desktop. */
export const canDragOut = () => invoke<boolean>("files_can_drag_out");

/** Drags `what` of `folder` on the device out of the window, while the button
 * is down. Nothing is fetched before it is dropped. */
export function dragOut(
  id: number,
  folder: string,
  what: Dragged,
  news: (news: DragNews) => void,
  update: (update: TransferUpdate) => void,
): Promise<DragEnd> {
  const onNews = new Channel<DragNews>();
  onNews.onmessage = news;
  const onUpdate = new Channel<TransferUpdate>();
  onUpdate.onmessage = update;
  return invoke<DragEnd>("files_drag_out", {
    id,
    folder,
    what,
    onNews,
    onUpdate,
  });
}

/** Stops the folder dragged out of the tab last, while it has no run to cancel
 * yet; the news then says that it failed. */
export const stopDragOut = (id: number) =>
  invoke<boolean>("files_stop_drag_out", { id });

/** How far the pointer moves, with the button down, before a press is a drag. */
const PULL_THRESHOLD = 6;

/** Runs `pulled` once if the mouse pressed by `press` moves away before the
 * button is let go. Not with pointer events: a page that missed the release of
 * a drag before takes the next press for a second button, and says no
 * `pointerdown`. */
export function onPull(press: MouseEvent, pulled: () => void) {
  const stop = () => {
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", stop);
  };
  const move = (event: MouseEvent) => {
    // Let go outside the window, unseen.
    if ((event.buttons & 1) === 0) return stop();
    const x = event.clientX - press.clientX;
    const y = event.clientY - press.clientY;
    if (Math.hypot(x, y) < PULL_THRESHOLD) return;
    stop();
    pulled();
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", stop);
}
