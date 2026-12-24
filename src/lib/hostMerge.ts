// A host's unsaved edits put on top of the host as it is on disk by now
// (#521). A git pull can change the host while it is edited: what only the
// pull changed is taken, what only the user changed is kept, and what both
// changed is a clash, for the user to settle. Lists are compared entry by
// entry (a custom field, a web link or a forward by its name, a tag or a
// button by itself), so that an edit to one never undoes the others.

import type { CustomField, ForwardSetting, Host, WebLink } from "./workspace";

/** Something both sides changed, each to another value. */
export interface HostClash {
  /** Tells it from the host's other clashes. */
  id: string;
  /** What it is, as the editor calls it ("Custom field asn"). */
  label: string;
  /** Both values in words. */
  mine: string;
  theirs: string;
}

/** Edits put on top of what is saved. */
export interface Rebased {
  /** The host as saved, but for the clashes: those stay as they were when
   * the edit was made, so that they are still found. */
  base: Host;
  /** The host with the edits. A clash has the user's value. */
  edited: Host;
  clashes: HostClash[];
}

interface List {
  label: string;
  /** What tells an entry from the others. */
  name: (entry: unknown) => string;
  value: (entry: unknown) => string;
}

const itself = (entry: unknown) => String(entry);

const LISTS: Partial<Record<string, List>> = {
  tags: { label: "Tag", name: itself, value: itself },
  custom: {
    label: "Custom field",
    name: (entry) => (entry as CustomField).key,
    value: (entry) => (entry as CustomField).value,
  },
  "settings.web_links": {
    label: "Web link",
    name: (entry) => (entry as WebLink).name,
    value: (entry) => (entry as WebLink).url,
  },
  "settings.forwards": {
    label: "Port forward",
    name: (entry) => (entry as ForwardSetting).name,
    value: (entry) => (entry as ForwardSetting).forward,
  },
  "settings.buttons": { label: "Button", name: itself, value: itself },
};

/** The parts of a host that hold others, not one value. */
const GROUPS = ["settings", "settings.serial"];

/** Empty text and null mean the same to a host's file. */
export function same(a: unknown, b: unknown): boolean {
  const plain = (value: unknown) =>
    value === "" || value === undefined ? null : value;
  return JSON.stringify(plain(a)) === JSON.stringify(plain(b));
}

type Parts = Record<string, unknown>;

/** Where each value of `host` is: `address`, `settings.port`, ... */
function places(host: unknown, within = ""): string[] {
  return Object.entries(host as Parts).flatMap(([key, value]) => {
    const place = within + key;
    if (GROUPS.includes(place) && value) return places(value, `${place}.`);
    return place === "id" ? [] : [place];
  });
}

function at(host: Host, place: string): unknown {
  return place
    .split(".")
    .reduce<unknown>((part, key) => (part as Parts | null)?.[key], host);
}

function put(host: Host, place: string, value: unknown) {
  const keys = place.split(".");
  const last = keys.pop()!;
  let part = host as unknown as Parts;
  for (const key of keys) part = (part[key] ??= {}) as Parts;
  part[last] = value;
}

/** `entries` with `entry` as the one called `name` (undefined: without it).
 * A new one goes where it stands in `like`: before what follows it there. */
function withEntry(
  list: List,
  entries: unknown[],
  name: string,
  entry: unknown,
  like: unknown[],
): unknown[] {
  const place = entries.findIndex((other) => list.name(other) === name);
  const spliced = (at: number, gone: number, ...put: unknown[]) => [
    ...entries.slice(0, at),
    ...put,
    ...entries.slice(at + gone),
  ];
  if (place >= 0)
    return entry === undefined ? spliced(place, 1) : spliced(place, 1, entry);
  if (entry === undefined) return entries;
  const after = like.slice(1 + like.findIndex((e) => list.name(e) === name));
  const next = entries.findIndex((other) =>
    after.some((e) => list.name(e) === list.name(other)),
  );
  return spliced(next < 0 ? entries.length : next, 0, entry);
}

const SPELLED: Partial<Record<string, string>> = {
  tls_ca_file: "TLS CA file",
  telnet_tls: "Telnet over TLS",
  "serial.port": "Serial port",
};

/** `settings.jump_host` as `Jump host`. */
function placeLabel(place: string): string {
  const name = place.replace(/^settings\./, "");
  const words = name.replace(".", " ").replaceAll("_", " ");
  return SPELLED[name] ?? words[0].toUpperCase() + words.slice(1);
}

function words(value: unknown): string {
  if (value === null || value === undefined || value === "") return "not set";
  if (typeof value === "boolean") return value ? "yes" : "no";
  return typeof value === "object" ? JSON.stringify(value) : String(value);
}

/** A clash, and how to settle it in either host. */
interface Found extends HostClash {
  settle: (host: Host) => void;
}

function putOnTop(
  base: Host,
  edited: Host,
  saved: Host,
): Omit<Rebased, "clashes"> & { clashes: Found[] } {
  const result = {
    base: structuredClone(saved),
    edited: structuredClone(saved),
    clashes: [] as Found[],
  };

  function mergeList(place: string, list: List, sides: unknown[][]) {
    const [was, mine, theirs] = sides;
    const [inWas, inMine, inTheirs] = sides.map(
      (entries) => new Map(entries.map((entry) => [list.name(entry), entry])),
    );
    // The order is the pull's, unless the user changed it: then it is the
    // user's, also where the pull changed it too. An order is no value of its
    // own to ask about.
    const order = (of: unknown[], other: Map<string, unknown>) =>
      of.map(list.name).filter((name) => other.has(name));
    const reordered = !same(order(was, inMine), order(mine, inWas));
    let merged = reordered ? mine : theirs;
    let ground = theirs;
    for (const name of new Set([was, mine, theirs].flat().map(list.name))) {
      const [b, m, t] = [inWas.get(name), inMine.get(name), inTheirs.get(name)];
      const set = (entries: unknown[], entry: unknown, like: unknown[]) =>
        withEntry(list, entries, name, entry, like);
      if (same(m, b) || same(m, t)) {
        merged = set(merged, t, theirs);
        continue;
      }
      merged = set(merged, m, mine);
      if (same(t, b)) continue;
      ground = set(ground, b, was);
      const value = (entry: unknown) =>
        entry === undefined ? "removed" : words(list.value(entry));
      result.clashes.push({
        id: `${place}:${name}`,
        label: `${list.label} ${name}`,
        mine: value(m),
        theirs: value(t),
        settle(host) {
          const entries = (at(host, place) ?? []) as unknown[];
          put(host, place, set(entries, t, theirs));
        },
      });
    }
    put(result.base, place, ground);
    put(result.edited, place, merged);
  }

  for (const place of new Set(
    [base, edited, saved].flatMap((h) => places(h)),
  )) {
    const [b, m, t] = [base, edited, saved].map((host) => at(host, place));
    if (same(m, b) || same(m, t)) continue;
    if (same(t, b)) {
      put(result.edited, place, m);
      continue;
    }
    const list = LISTS[place];
    const sides = [b, m, t].map((side) => (side ?? []) as unknown[]);
    // Two entries of one name cannot be told apart: the list is one value.
    const apart = (entries: unknown[]) =>
      new Set(entries.map(list!.name)).size === entries.length;
    if (list && sides.every(apart)) {
      mergeList(place, list, sides);
      continue;
    }
    put(result.edited, place, m);
    put(result.base, place, b);
    result.clashes.push({
      id: place,
      label: placeLabel(place),
      mine: words(m),
      theirs: words(t),
      settle: (host) => put(host, place, t),
    });
  }
  return result;
}

/** The edits that made `edited` of `base`, on top of `saved`. */
export function rebase(base: Host, edited: Host, saved: Host): Rebased {
  const { clashes, ...hosts } = putOnTop(base, edited, saved);
  return {
    ...hosts,
    clashes: clashes.map(({ id, label, mine, theirs }) => ({
      id,
      label,
      mine,
      theirs,
    })),
  };
}

/** The same with the clash `id` settled: the user's value kept, as an edit
 * of what is saved, or the saved one taken. */
export function settleClash(
  base: Host,
  edited: Host,
  saved: Host,
  id: string,
  keep: "mine" | "theirs",
): Pick<Rebased, "base" | "edited"> {
  const found = putOnTop(base, edited, saved);
  const clash = found.clashes.find((clash) => clash.id === id);
  clash?.settle(found.base);
  if (keep === "theirs") clash?.settle(found.edited);
  return { base: found.base, edited: found.edited };
}
