// Who of the multi-send group waits for the next line (#118): a member
// that connected or joined while a line was being typed is skipped until
// the line is over, so that it never gets a line from the middle. The core
// decides (`SessionManager::waiting_for_line`); the shell tells every
// window when the set changes.
import { listen } from "@tauri-apps/api/event";

/** The sessions waiting for the next line, as last heard. */
export const waiting = $state<{ sessions: number[] }>({ sessions: [] });

let started: Promise<void> | null = null;

/** Follows the waiting members; once per window. */
export function followMultiSend(): Promise<void> {
  started ??= (async () => {
    await listen<number[]>("multi-send-waiting", (event) => {
      waiting.sessions = event.payload;
    });
  })();
  return started;
}

/** Whether the session `id` waits for the next line of the group. */
export function waitsForLine(id: number | null): boolean {
  return id !== null && waiting.sessions.includes(id);
}
