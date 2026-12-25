// The Port forwards tab's IPC (#126): a host's port forwards on a
// connection of their own, with no terminal, in the core
// (`enodix_core::session::ForwardConnections`). Its events arrive on a
// Channel. The tab closes it with `closeHostForwards`; the shell closes
// what is left with the window.

import { Channel, invoke } from "@tauri-apps/api/core";
import type { AddressChange } from "./credentials";
import type { ForwardStatus } from "./forwards.svelte";
import type {
  HostKeyDecision,
  HostKeyQuestion,
  LoginPrompt,
  RemoteForwardDecision,
  RemoteForwardQuestion,
} from "./session";
import type { TypedLogin } from "./tabLogin";
import { hostSavesDone } from "./hostSaves";
import type { WorkspaceRoot } from "./madeFor";

export type ForwardConnectionEvent =
  /** Whether to open one of the forwards (`decideHostForward`). */
  | { kind: "forward"; question: RemoteForwardQuestion }
  | { kind: "hostKey"; question: HostKeyQuestion }
  | { kind: "prompt"; prompt: LoginPrompt }
  /** Something the login tells the user that ends nothing. */
  | { kind: "notice"; text: string }
  /** What the login waits for (a touch of the security key), null once
   * that is over. */
  | { kind: "waiting"; text: string | null }
  /** Every forward as it is now, those not open included. */
  | { kind: "forwards"; forwards: ForwardStatus[] }
  /** `kept`: the core kept the login typed for it, to connect again. */
  | { kind: "connected"; kept: boolean }
  /** `kept`: as above; false once a device may have refused it. */
  | { kind: "failed"; reason: string; kept: boolean }
  /** The connection ended; none of its forwards listens any more. `kept`:
   * as above, also when it never said it was connected. */
  | { kind: "lost"; reason: string; forwards: ForwardStatus[]; kept: boolean };

/** The forwards a connection to `host` would open, none open yet: the
 * workspace's and the user's own. Empty when it has none. */
export async function plannedForwards(workspace: WorkspaceRoot, host: string) {
  await hostSavesDone();
  return invoke<ForwardStatus[]>("host_forwards_planned", { workspace, host });
}

/** Connects to `host` and opens its forwards, in place of the tab's
 * connection `before`: with the typed `credentials`, else the ones the core
 * kept from `before`, else the host's stored profile. Returns its id.
 * Refused as a terminal's reconnect is (`reconnectFailure`): kept ones go
 * to a new address only once it is among `confirmed`. */
export async function openHostForwards(
  workspace: WorkspaceRoot,
  host: string,
  credentials: TypedLogin | null,
  before: number | null,
  confirmed: AddressChange[],
  onevent: (event: ForwardConnectionEvent) => void,
) {
  await hostSavesDone();
  return invoke<number>("host_forwards_open", {
    workspace,
    host,
    credentials,
    before,
    confirmed,
    onEvent: new Channel<ForwardConnectionEvent>(onevent),
  });
}

/** Answers the login prompt `question` (its `id`). */
export const answerHostForwards = (
  id: number,
  question: number,
  answers: string[],
) => invoke<void>("host_forwards_answer", { id, question, answers });

/** Decides the host-key question `question` (its `id`). */
export const decideHostForwardsKey = (
  id: number,
  question: number,
  decision: HostKeyDecision,
) => invoke<void>("host_forwards_decide_host_key", { id, question, decision });

/** Answers whether to open the forward `question` asked about: its id and
 * the forward it showed (#350). */
export const decideHostForward = (
  id: number,
  question: RemoteForwardQuestion,
  decision: RemoteForwardDecision,
) =>
  invoke<void>("host_forwards_decide", {
    id,
    question: question.id,
    spec: question.spec,
    decision,
  });

/** Gives up the login. */
export const cancelHostForwards = (id: number) =>
  invoke<void>("host_forwards_cancel", { id });

/** Opens the stopped or failed forward `name` over the open connection. */
export const startHostForward = (id: number, name: string) =>
  invoke<void>("host_forwards_start", { id, name });

/** Stops the forward `name`; the connection goes on. */
export const stopHostForward = (id: number, name: string) =>
  invoke<boolean>("host_forwards_stop", { id, name });

/** Closes the connection and every port it opened. */
export const closeHostForwards = (id: number) =>
  invoke<void>("host_forwards_close", { id });
