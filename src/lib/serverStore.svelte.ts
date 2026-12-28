// What the temporary servers (#137) have in common for the interface: the
// core runs the server and keeps its log; this keeps every window's view of
// it, asked again whenever the shell says it changed.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ServerEnd } from "./serve";

/** The shell's commands and event for one server: whole names, as
 * `windowCommands.test.ts` finds what a window calls by them. The commands
 * only some windows call stay in the server's own file. */
interface Names {
  status: string;
  stop: string;
  changed: string;
}

export function serverStore<Status extends { ended: null | ServerEnd }>(
  names: Names,
) {
  /** The server, running or the last one stopped; null: none yet. */
  const server = $state<{ status: Status | null }>({ status: null });

  let started: Promise<void> | null = null;

  /** Asks for the server's state again (the panel, as it opens). */
  async function refresh(): Promise<void> {
    try {
      server.status = await invoke<Status | null>(names.status);
    } catch {
      // Kept as it was: the next change asks again.
    }
  }

  return {
    server,
    refresh,

    /** Follows the server; once per window. */
    follow(): Promise<void> {
      started ??= (async () => {
        await listen(names.changed, () => void refresh());
        await refresh();
      })();
      return started;
    },

    async stop(): Promise<void> {
      const status = await invoke<Status | null>(names.stop);
      if (status) server.status = status;
    },

    /** Whether `status` is of a server that listens now. */
    listening: (status: Status | null): status is Status =>
      status !== null && status.ended === null,
  };
}
