import { describe, expect, it } from "vitest";
import { otherWays, ownWayBlocked } from "./ways";
import type { EffectiveSettings } from "./workspace";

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
