import { describe, expect, it, vi } from "vitest";
import { gitOutcomeText, versionTime } from "./jobs";

// Local time is pinned, so the expected text is a literal.
vi.stubEnv("TZ", "Europe/Madrid");

describe("versionTime", () => {
  it("shows a UTC name in local time", () => {
    // Madrid is UTC+1 on 2026-11-01.
    expect(versionTime("2026-11-01_05-30-00Z")).toBe("2026-11-01 06:30:00");
    expect(versionTime("2026-11-01_05-30-00Z_3")).toBe(
      "2026-11-01 06:30:00 (3)",
    );
  });

  it("shows an older, local name as it is", () => {
    expect(versionTime("2020-01-02_03-04-05")).toBe("2020-01-02 03:04:05");
    expect(versionTime("2020-01-02_03-04-05_2")).toBe(
      "2020-01-02 03:04:05 (2)",
    );
    expect(versionTime("odd")).toBe("odd");
  });
});

describe("gitOutcomeText", () => {
  it("says what was committed, or why not", () => {
    expect(
      gitOutcomeText({
        kind: "committed",
        commit: "abc1234",
        hosts: 3,
        files: ["a.cfg"],
      }),
    ).toBe("Committed abc1234 to the git store: 1 of 3 hosts changed.");
    expect(gitOutcomeText({ kind: "unchanged", hosts: 1 })).toBe(
      "Nothing to commit to the git store: 1 host unchanged.",
    );
    expect(gitOutcomeText({ kind: "failed", reason: "no git" })).toBe(
      "The git store was not updated: no git",
    );
  });
});
