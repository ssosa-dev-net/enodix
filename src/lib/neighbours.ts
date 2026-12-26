// The neighbour list (#684): what is connected to which port, as the hosts
// told over LLDP and CDP, beside the workspace's hosts. The search is a job
// (`openNeighbourSearch`). Nothing here changes the workspace but
// `addNeighbours`, which writes what its plan showed and no more.

import { invoke } from "@tauri-apps/api/core";
import type { WorkspaceRoot } from "./madeFor";
import type { Edited } from "./workspace";

export type Discovery = "lldp" | "cdp";

/** A host whose neighbours were asked for. */
export interface ListedHost {
  id: string;
  name: string;
  /** When it last told of its neighbours (RFC 3339); null: never yet. */
  answered: string | null;
  neighbours: number;
  /** What it did not answer, and why. */
  notes: string[];
  /** The last search, if it failed: what is listed is older. */
  failed: { at: string; reason: string } | null;
}

/** One end of a cable, as the host at that end told of it. */
export interface Link {
  host: string;
  localPort: string;
  /** The `Device.key` of what is at the other end. */
  device: string;
  port: string | null;
  portDescription: string | null;
  heard: Discovery[];
}

/** A host that a device may be. */
export interface Likely {
  id: string;
  name: string;
  evidence: ("serial" | "address" | "name")[];
  /** What speaks against it, in words. */
  against: string[];
}

export type Standing =
  | { kind: "known"; host: Likely }
  | { kind: "uncertain"; hosts: Likely[] }
  | { kind: "missing" };

/** What is at the other end, as it says of itself: nothing proves it. */
export interface Device {
  key: string;
  name: string | null;
  chassis: string | null;
  serial: string | null;
  hardware: string | null;
  description: string | null;
  addresses: string[];
  capabilities: string[];
  /** A platform of the workspace that its description points to. */
  platform: string | null;
  standing: Standing;
}

export interface NeighbourList {
  hosts: ListedHost[];
  links: Link[];
  devices: Device[];
}

/** A device to add as a host, with what the user made of it. */
export interface NewHost {
  name: string;
  address: string;
  /** null: the folder's platform, if it has one. */
  platform: string | null;
}

/** What adding would write; nothing is written yet. */
export interface AddPlan {
  folder: string;
  /** The profile the hosts would have from the folder. */
  credentialProfile: string | null;
  hosts: {
    name: string;
    address: string;
    platform: string | null;
    file: string;
    /** Why it cannot be added. */
    problem: string | null;
    warnings: string[];
  }[];
  digest: string;
}

export interface AddReport {
  hosts: { name: string; id: string | null; error: string | null }[];
  reloadError: string | null;
}

/** What the open workspace's hosts told of. */
export function neighbourList(workspace: WorkspaceRoot) {
  return invoke<NeighbourList>("neighbours_list", { workspace });
}

/** Forgets it all; the workspace stays as it is. */
export function clearNeighbours(workspace: WorkspaceRoot) {
  return invoke<void>("neighbours_clear", { workspace });
}

/** What adding `devices` to `folder` would write. */
export function planNeighbours(
  workspace: WorkspaceRoot,
  folder: string,
  devices: NewHost[],
) {
  return invoke<AddPlan>("neighbours_add_plan", {
    workspace,
    folder,
    devices,
  });
}

/** Writes them, as the plan with the digest `shown` said. */
export function addNeighbours(
  workspace: WorkspaceRoot,
  folder: string,
  devices: NewHost[],
  shown: string,
) {
  return invoke<Edited<AddReport>>("neighbours_add", {
    workspace,
    folder,
    devices,
    shown,
  });
}

/** What a device is called in the list: its name, or what else it tells. */
export function deviceName(device: Device): string {
  return device.name ?? device.addresses[0] ?? device.chassis ?? "unnamed";
}

/** What a device starts as in the form: its name without the domain. */
export function asNewHost(device: Device): NewHost {
  const name = device.name ?? "";
  // An address as a name has no domain to leave out.
  const short = /^[\d.]+$|:/.test(name) ? name : name.split(".")[0];
  return {
    name: short,
    address: device.addresses[0] ?? "",
    platform: device.platform,
  };
}
