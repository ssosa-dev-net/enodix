// "Check the free space of every device first" of a file job's pre-flight
// (#686): one check at a time, from Start to what every device said. What is
// done with the answers is the pre-flight's to ask (`JobSpace`).

import { cancelSpaceCheck, checkSpace, type HostSpace } from "./jobs";
import type { ShownPlan, SpaceEvent } from "./jobs";

/** What the check starts as, as the job would. */
export interface SpaceAsk {
  confirmedProduction: string[];
  confirmedGuarded: boolean;
  parallel: number;
  goOnAnyway: boolean;
}

export class SpaceCheck {
  /** What each host said so far, by id; empty before the first check. */
  hosts = $state<Record<string, HostSpace>>({});
  /** What a host's login waits for now. */
  waits = $state<Record<string, string>>({});
  running = $state(false);
  /** Every device said all it will: the user decides. */
  done = $state(false);
  #id: number | null = null;
  /** Counts the checks: what an earlier one still says is dropped. */
  #current = 0;

  /**
   * Asks every device of `plan`. True once each said that the file fits (or
   * is there already); false when one did not, or when it was stopped.
   */
  async run(plan: ShownPlan, ask: SpaceAsk): Promise<boolean> {
    this.stop();
    const mine = this.#current;
    this.running = true;
    let ended!: () => void;
    const finished = new Promise<void>((resolve) => (ended = resolve));
    this.#ended = ended;
    try {
      const id = await checkSpace(plan, ask, (event) => {
        if (mine === this.#current) this.#heard(event);
      });
      // Stopped before its number was known.
      if (mine !== this.#current) void cancelSpaceCheck(id).catch(() => {});
      else this.#id = id;
    } catch (error) {
      if (mine !== this.#current) return false;
      this.stop();
      throw error;
    }
    await finished;
    return (
      mine === this.#current &&
      plan.hosts.every((host) => fits(this.hosts[host.id]))
    );
  }

  /** Ends the check under way and forgets what was said. */
  stop() {
    const id = this.#id;
    this.#current++;
    this.#id = null;
    this.running = false;
    this.done = false;
    this.hosts = {};
    this.waits = {};
    this.#ended?.();
    this.#ended = null;
    if (id !== null) void cancelSpaceCheck(id).catch(() => {});
  }

  #ended: (() => void) | null = null;

  #heard(event: SpaceEvent) {
    if (event.kind === "host") {
      this.hosts[event.host] = event.space;
      delete this.waits[event.host];
    } else if (event.kind === "waitsFor") {
      if (event.what === null) delete this.waits[event.host];
      else this.waits[event.host] = event.what;
    } else {
      this.#id = null;
      this.running = false;
      this.done = true;
      this.#ended?.();
      this.#ended = null;
    }
  }
}

/** Whether nothing the device said is in the way of sending. */
export function fits(space: HostSpace | undefined): boolean {
  return space?.kind === "enough" || space?.kind === "alreadyThere";
}
