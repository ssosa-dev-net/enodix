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
  | { kind: "failed"; reason: string };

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

/** How far the pointer moves, with the button down, before a press is a drag. */
const PULL_THRESHOLD = 6;

/** Runs `pulled` once if the pointer pressed by `press` moves away before the
 * button is let go. */
export function onPull(press: PointerEvent, pulled: () => void) {
  const stop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", stop);
    window.removeEventListener("pointercancel", stop);
  };
  const move = (event: PointerEvent) => {
    if (event.pointerId !== press.pointerId) return;
    // Let go outside the window, unseen.
    if ((event.buttons & 1) === 0) return stop();
    const x = event.clientX - press.clientX;
    const y = event.clientY - press.clientY;
    if (Math.hypot(x, y) < PULL_THRESHOLD) return;
    stop();
    pulled();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", stop);
  window.addEventListener("pointercancel", stop);
}
