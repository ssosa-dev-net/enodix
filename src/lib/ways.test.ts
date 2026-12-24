import { describe, expect, it } from "vitest";
import { otherWays, ownWayBlocked, throughJumpHost } from "./ways";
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
    expect(ownWayBlocked(settings("raw", null))).toContain("no default port");
  });

  it("is open for a raw host with a port, and for the others", () => {
    expect(ownWayBlocked(settings("raw", 7001))).toBeNull();
    expect(ownWayBlocked(settings("ssh", null))).toBeNull();
    expect(ownWayBlocked(null)).toBeNull();
  });

  it("is still blocked for a serial host with no serial port", () => {
    expect(ownWayBlocked(settings("serial", null))).toContain("serial port");
  });

  it("offers no raw way in besides the host's own", () => {
    expect(otherWays(settings("ssh", null)).map((way) => way.protocol)).toEqual(
      ["telnet", "serial"],
    );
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
