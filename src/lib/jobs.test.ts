import { describe, expect, it } from "vitest";
import { versionTime } from "./jobs";

describe("versionTime", () => {
  it("shows a UTC name in local time", () => {
    const utc = new Date(Date.UTC(2026, 10, 1, 5, 30, 0));
    const pad = (n: number) => String(n).padStart(2, "0");
    const local =
      `${utc.getFullYear()}-${pad(utc.getMonth() + 1)}-${pad(utc.getDate())} ` +
      `${pad(utc.getHours())}:${pad(utc.getMinutes())}:00`;
    expect(versionTime("2026-11-01_05-30-00Z")).toBe(local);
    expect(versionTime("2026-11-01_05-30-00Z_3")).toBe(`${local} (3)`);
  });

  it("shows an older, local name as it is", () => {
    expect(versionTime("2020-01-02_03-04-05")).toBe("2020-01-02 03:04:05");
    expect(versionTime("2020-01-02_03-04-05_2")).toBe(
      "2020-01-02 03:04:05 (2)",
    );
    expect(versionTime("odd")).toBe("odd");
  });
});
