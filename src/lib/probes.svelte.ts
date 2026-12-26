// The network tools (#685): ping, traceroute, the subnet calculator and the
// MAC vendor lookup, all in the core (`enodix_core::nettools`). They share a
// view tab, one per host and one for no host in particular
// (`NetworkTools.svelte`). A ping starts only when the user asks for it.

import { Channel, invoke } from "@tauri-apps/api/core";
import { hostSavesDone } from "./hostSaves";
import type { WorkspaceRoot } from "./madeFor";
import { openView } from "./views";

export type Tool = "ping" | "trace" | "subnet" | "mac";

/** A workspace host as something to ping. */
export interface HostTarget {
  address: string;
  /** Why a ping says little about it: its sessions go another way. Null
   * when they go straight to the address. */
  warning: string | null;
}

export type Family = "any" | "v4" | "v6";

export type ProbeRequest = { target: string; family: Family } &
  /** `count` times; null: until stopped. */
  ({ kind: "ping"; count: number | null } | { kind: "trace" });

/** What came back for one packet. */
export type Answer =
  | { kind: "reply"; from: string; millis: number; ttl: number | null }
  /** Its hops ran out at this router on the way. */
  | { kind: "passed"; from: string; millis: number }
  /** `from` null: this computer said so itself. */
  | { kind: "refused"; from: string | null; what: string }
  | { kind: "silent" };

export interface Tally {
  sent: number;
  received: number;
  lostPercent: number;
  min: number | null;
  average: number | null;
  max: number | null;
}

export type ProbeEvent =
  | { kind: "started"; address: string; note: string | null }
  | { kind: "ping"; number: number; answer: Answer; tally: Tally }
  | { kind: "hop"; hop: number; attempt: number; answer: Answer }
  /** Nothing follows. `failed`: it could not be done at all. */
  | { kind: "finished"; failed: boolean; summary: string };

export interface Subnet {
  version: 4 | 6;
  address: string;
  cidr: string;
  prefix: number;
  network: string;
  mask: string | null;
  wildcard: string | null;
  broadcast: string | null;
  first: string;
  last: string;
  /** In digits: IPv6's are larger than any number here. */
  usable: string;
  total: string;
  purpose: string | null;
}

export interface Split {
  count: string;
  networks: {
    cidr: string;
    first: string;
    last: string;
    broadcast: string | null;
  }[];
  more: boolean;
}

export interface MacAnswer {
  listDate: string;
  addresses: {
    colon: string;
    hyphen: string | null;
    dotted: string | null;
    vendor: string | null;
    note: string | null;
  }[];
  more: boolean;
}

export async function hostTarget(workspace: WorkspaceRoot, host: string) {
  await hostSavesDone();
  return invoke<HostTarget>("probe_host", { workspace, host });
}

/** Starts `request`; its id, to stop it by. */
export const startProbe = (
  request: ProbeRequest,
  onevent: (event: ProbeEvent) => void,
) =>
  invoke<number>("probe_start", {
    request,
    onEvent: new Channel<ProbeEvent>(onevent),
  });

export const stopProbe = (id: number) => invoke<void>("probe_stop", { id });

export const describeSubnet = (text: string) =>
  invoke<Subnet>("subnet_describe", { text });

export const splitSubnet = (text: string, prefix: number) =>
  invoke<Split>("subnet_split", { text, prefix });

export const lookUpMac = (text: string) =>
  invoke<MacAnswer>("mac_look_up", { text });

/** The day of the vendor list the app ships. */
export const macListDate = () => invoke<string>("mac_list_date");

/** What was asked for last: the tab of `host` shows `tool`, and starts it
 * if it is a ping or a traceroute that needs no warning first. */
export const asked = $state<{
  now: { tool: Tool; host: string | null; count: number } | null;
}>({ now: null });

/** Opens `tool` for the workspace host `host`, or for whatever the user
 * types. */
export function openTool(tool: Tool, host: string | null = null) {
  asked.now = { tool, host, count: (asked.now?.count ?? 0) + 1 };
  openView("tools", host);
}

/** Milliseconds as shown: with a decimal while it says something. */
export function shownMillis(millis: number): string {
  if (millis < 0.1) return "<0.1 ms";
  return `${millis < 10 ? millis.toFixed(1) : Math.round(millis)} ms`;
}
