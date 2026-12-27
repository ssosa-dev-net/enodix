import { describe, expect, it } from "vitest";
import {
  otherWays,
  ownWayBlocked,
  throughJumpHost,
  unreadableWay,
} from "./ways";
import type { EffectiveSettings } from "./workspace";
import { rootAt } from "../test/workspace";

function settings(
  protocol: string,
  port: number | null,
  serialPort: string | null = null,
): EffectiveSettings {
  return {
    protocol: { value: protocol, origin: "host" },
    port: port === null ? null : { value: port, origin: "host" },
    serial: { port: serialPort },
  } as unknown as EffectiveSettings;
}

describe("the host's own way in", () => {
  it("is blocked for a raw host with no port, up front", () => {
    expect(ownWayBlocked("r1.yaml", settings("raw", null))).toContain(
      "no default port",
    );
  });

  it("is open for a raw host with a port, and for the others", () => {
    expect(ownWayBlocked("r1.yaml", settings("raw", 7001))).toBeNull();
    expect(ownWayBlocked("r1.yaml", settings("ssh", null))).toBeNull();
    expect(ownWayBlocked("r1.yaml", null)).toBeNull();
  });

  it("is still blocked for a serial host with no serial port", () => {
    expect(ownWayBlocked("r1.yaml", settings("serial", null))).toContain(
      "serial port",
    );
  });

  it("offers no raw way in besides the host's own", () => {
    expect(
      otherWays("r1.yaml", settings("ssh", null)).map((way) => way.protocol),
    ).toEqual(["telnet"]);
  });

  it("offers the console port only where the host has one", () => {
    const withPort = settings("ssh", null, "COM1");
    expect(otherWays("r1.yaml", withPort).map((way) => way.protocol)).toEqual([
      "telnet",
      "serial",
    ]);
  });
});

describe("which tabs name the host's jump host in their header", () => {
  it("the system ssh tab does, as SSH, telnet and raw (#129)", () => {
    expect(
      throughJumpHost({
        kind: "systemSsh",
        workspace: rootAt("/ws"),
        id: "r1.yaml",
      }),
    ).toBe(true);
    expect(
      throughJumpHost({
        kind: "telnet",
        workspace: rootAt("/ws"),
        id: "r1.yaml",
      }),
    ).toBe(true);
    expect(
      throughJumpHost({ kind: "raw", workspace: rootAt("/ws"), id: "r1.yaml" }),
    ).toBe(true);
    expect(
      throughJumpHost({
        kind: "host",
        workspace: rootAt("/ws"),
        id: "r1.yaml",
        credentials: null,
      }),
    ).toBe(true);
  });

  it("serial and a local shell do not", () => {
    expect(
      throughJumpHost({
        kind: "serial",
        workspace: rootAt("/ws"),
        id: "r1.yaml",
      }),
    ).toBe(false);
    expect(throughJumpHost({ kind: "local", shell: null })).toBe(false);
  });
});

describe("a jump host or proxy that cannot be read (#620)", () => {
  const reached = (protocol: string, fields: Partial<EffectiveSettings>) => ({
    ...settings(protocol, 7001, "COM1"),
    ...fields,
  });
  const site = { kind: "folder", path: "Site" } as const;
  const blocked = (effective: EffectiveSettings) =>
    otherWays("r1.yaml", effective)
      .filter((way) => way.blocked)
      .map((way) => way.protocol);

  it("closes every way in over the network, and says which file", () => {
    for (const protocol of ["ssh", "telnet", "raw"]) {
      const effective = reached(protocol, { unusable_jump_host: site });
      expect(ownWayBlocked("r1.yaml", effective)).toBe(
        "Its jump host cannot be read from Site/_folder.yaml: put that file right first",
      );
      expect(blocked(effective)).not.toContain("serial");
      expect(blocked(effective)).toHaveLength(protocol === "raw" ? 2 : 1);
    }
    const root = { kind: "folder", path: "" } as const;
    expect(
      ownWayBlocked("r1.yaml", reached("ssh", { unusable_proxy: root })),
    ).toBe(
      "Its proxy cannot be read from _folder.yaml: put that file right first",
    );
  });

  it("leaves the serial console", () => {
    const effective = reached("serial", { unusable_proxy: site });
    expect(ownWayBlocked("r1.yaml", effective)).toBeNull();
    expect(blocked(effective)).toEqual(["ssh", "telnet"]);
  });

  it("does not ask for the host's own proxy behind a jump host", () => {
    const jump_host = { value: "gw.yaml", origin: site };
    const effective = reached("ssh", { jump_host, unusable_proxy: site });
    expect(unreadableWay("r1.yaml", effective)).toBeNull();
    expect(ownWayBlocked("r1.yaml", effective)).toBeNull();
    // The jump host itself inherits its own name: it is reached directly.
    expect(ownWayBlocked("GW.yaml", effective)).toContain("Its proxy");
  });
});
