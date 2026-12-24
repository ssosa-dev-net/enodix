// The edits of a host on top of what a git pull brought (#521): each entry
// of its lists on its own, and a choice only where both changed the same.

import { describe, expect, test } from "vitest";
import { rebase, settleClash } from "./hostMerge";
import type { Host, Settings } from "./workspace";

type Changes = Partial<Omit<Host, "settings">> & {
  settings?: Partial<Settings>;
};

const custom = (fields: Record<string, string>) =>
  Object.entries(fields).map(([key, value]) => ({ key, value }));

function host({ settings, ...changes }: Changes = {}): Host {
  return {
    id: "r1.yaml",
    name: "r1",
    address: "10.0.0.1",
    site: null,
    tags: ["core"],
    custom: custom({ asn: "65001", loopback: "10.255.0.1" }),
    ...changes,
    settings: {
      port: null,
      web_links: [{ name: "wiki", url: "https://wiki/r1" }],
      forwards: [],
      buttons: ["Clock", "Version"],
      serial: { port: null, baud_rate: null },
      ...settings,
    },
  } as unknown as Host;
}

describe("lists", () => {
  test("what only the pull changed stays, beside what only the user changed", () => {
    const pulled = host({
      site: "Madrid",
      tags: ["core", "from-the-pull"],
      custom: custom({
        asn: "65100",
        loopback: "10.255.0.1",
        circuit: "MAD-7",
      }),
    });
    const edited = host({
      tags: ["core", "edited-here"],
      custom: custom({ asn: "65001", loopback: "10.255.0.9" }),
    });
    const now = rebase(host(), edited, pulled);
    expect(now.clashes).toEqual([]);
    expect(now.base).toEqual(pulled);
    expect(now.edited).toEqual({
      ...pulled,
      tags: ["core", "from-the-pull", "edited-here"],
      custom: custom({
        asn: "65100",
        loopback: "10.255.0.9",
        circuit: "MAD-7",
      }),
    });
  });

  test("links, forwards and buttons go by their names", () => {
    const wiki = { name: "wiki", url: "https://wiki/r1" };
    const nms = { name: "nms", url: "https://nms/r1" };
    const web = { name: "web", forward: "L 8080:localhost:80" };
    const db = { name: "db", forward: "L 5432:localhost:5432" };
    const pulled = host({
      settings: { web_links: [wiki, nms], forwards: [web], buttons: ["Clock"] },
    });
    const edited = host({
      settings: {
        web_links: [{ ...wiki, url: "https://wiki/new" }],
        forwards: [db],
        buttons: ["Clock", "Version", "NTP"],
      },
    });
    const now = rebase(host(), edited, pulled);
    expect(now.clashes).toEqual([]);
    expect(now.edited.settings).toMatchObject({
      web_links: [{ ...wiki, url: "https://wiki/new" }, nms],
      forwards: [web, db],
      buttons: ["Clock", "NTP"],
    });
  });

  test("an entry taken out stays out, on either side", () => {
    const now = rebase(
      host({ tags: ["a", "b", "c"] }),
      host({ tags: ["b", "c"] }),
      host({ tags: ["a", "b", "d"] }),
    );
    expect(now.edited.tags).toEqual(["b", "d"]);
    expect(now.clashes).toEqual([]);
  });

  test("the user's order of the entries is kept with what the pull added", () => {
    const now = rebase(
      host(),
      host({ settings: { buttons: ["Version", "Clock"] } }),
      host({ settings: { buttons: ["Clock", "NTP", "Version"] } }),
    );
    expect(now.edited.settings.buttons).toEqual(["NTP", "Version", "Clock"]);
  });

  test("a list with one name twice is compared as a whole, and loses nothing", () => {
    const twice = [...custom({ asn: "1" }), ...custom({ asn: "2" })];
    const now = rebase(
      host(),
      host({ custom: twice }),
      host({ custom: custom({ asn: "65100" }) }),
    );
    expect(now.edited.custom).toEqual(twice);
    expect(now.clashes.map(({ id }) => id)).toEqual(["custom"]);
  });
});

describe("a clash", () => {
  const base = host();
  const edited = host({
    address: "10.0.0.2",
    custom: custom({ loopback: "10.255.0.1" }),
    settings: { port: 2222, serial: { port: "COM3" } as Settings["serial"] },
  });
  const pulled = host({
    address: "10.0.0.3",
    custom: custom({ asn: "65100", loopback: "10.255.0.1" }),
    settings: {
      port: 830,
      serial: { baud_rate: 9600 } as Settings["serial"],
    },
  });

  test("is what both changed to other values, with yours shown", () => {
    const now = rebase(base, edited, pulled);
    expect(now.clashes).toEqual([
      { id: "address", label: "Address", mine: "10.0.0.2", theirs: "10.0.0.3" },
      {
        id: "custom:asn",
        label: "Custom field asn",
        mine: "removed",
        theirs: "65100",
      },
      { id: "settings.port", label: "Port", mine: "2222", theirs: "830" },
    ]);
    expect(now.edited.address).toBe("10.0.0.2");
    expect(now.edited.custom).toEqual(custom({ loopback: "10.255.0.1" }));
    // The serial line's values are each their own.
    expect(now.edited.settings.serial).toMatchObject({
      port: "COM3",
      baud_rate: 9600,
    });
    // Seen again from where this left off.
    expect(rebase(now.base, now.edited, pulled)).toEqual(now);
  });

  test("the same change on both sides is none", () => {
    expect(rebase(base, pulled, pulled)).toEqual({
      base: pulled,
      edited: pulled,
      clashes: [],
    });
  });

  test("settled is gone, whichever side is kept", () => {
    for (const [keep, address, asn] of [
      ["mine", "10.0.0.2", undefined],
      ["theirs", "10.0.0.3", "65100"],
    ] as const) {
      let now = { base, edited };
      for (const id of ["address", "custom:asn", "settings.port"])
        now = settleClash(now.base, now.edited, pulled, id, keep);
      const after = rebase(now.base, now.edited, pulled);
      expect(after.clashes).toEqual([]);
      expect(after.base).toEqual(pulled);
      expect(after.edited.address).toBe(address);
      const field = after.edited.custom.find(({ key }) => key === "asn");
      expect(field?.value).toBe(asn);
    }
  });
});
