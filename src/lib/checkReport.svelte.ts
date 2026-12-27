// What the workspace's configuration checks find (#710), for everything that
// shows it: the checks' tab, the Backups view and a finished backup. It is
// asked for again when a backup or the workspace changes, once for all of
// them, and not more than one at a time.

import { untrack } from "svelte";
import { runChecks, type CheckReport } from "./checks";
import { inventory } from "./inventory.svelte";
import { liveJobs } from "./jobs.svelte";
import type { WorkspaceRoot } from "./madeFor";

/** The least time between two checks: a backup of many hosts tells of each
 * as it is kept. */
const REST = 500;

const found = $state<{
  /** The workspace it is about. */
  root: WorkspaceRoot | null;
  report: CheckReport | null;
  error: string | null;
  /** Whether it is being asked for again. */
  running: boolean;
}>({ root: null, report: null, error: null, running: false });

/** What the last check asked for was about, so that several who follow it ask
 * once. */
let asked: string | null = null;
let wanted: { root: WorkspaceRoot; key: string } | null = null;

async function check() {
  if (found.running) return;
  found.running = true;
  while (wanted !== null) {
    const { root, key } = wanted;
    wanted = null;
    let report: CheckReport | null = null;
    let error: string | null = null;
    try {
      report = await runChecks(root);
    } catch (reason) {
      error = String(reason);
      // Nothing is known: the next who asks is not told it was asked.
      if (asked === key) asked = null;
    }
    if (inventory.workspace?.root === root)
      Object.assign(found, { root, report, error });
    if (wanted !== null)
      await new Promise((resolve) => setTimeout(resolve, REST));
  }
  found.running = false;
}

/** Keeps the report up to date while the component shows. Call during
 * component setup. */
export function followChecks() {
  $effect(() => {
    const workspace = inventory.workspace;
    const configs = liveJobs.configs;
    if (!workspace) return;
    const key = `${workspace.root}\n${workspace.revision}\n${configs}`;
    untrack(() => {
      if (key === asked) return;
      asked = key;
      wanted = { root: workspace.root, key };
      void check();
    });
  });
  const here = $derived(
    found.root !== null && found.root === inventory.workspace?.root,
  );
  return {
    /** null: not known yet, or it could not be found. */
    get report() {
      return here ? found.report : null;
    },
    get error() {
      return here ? found.error : null;
    },
    get running() {
      return found.running;
    },
  };
}

/** The hosts that fail a rule, each with the rules (`onlyNew`: those that it
 * fails since its last backup). */
export function failing(
  report: CheckReport | null,
  onlyNew = false,
): Map<string, string[]> {
  const hosts = new Map<string, string[]>();
  for (const { rule, results } of report?.rules ?? [])
    for (const { host, outcome, new: isNew } of results)
      if (outcome === "failed" && (isNew || !onlyNew))
        hosts.set(host, [...(hosts.get(host) ?? []), rule]);
  return hosts;
}
