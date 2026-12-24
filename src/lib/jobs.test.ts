import { describe, expect, it, vi } from "vitest";
import { gitOutcomeText, outcomeText, versionTime } from "./jobs";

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

describe("outcomeText", () => {
  const version = "2026-11-01_05-30-00Z";

  it("says what a backup kept", () => {
    expect(outcomeText({ kind: "saved", version })).toBe(
      "Saved as version 2026-11-01 06:30:00",
    );
    expect(outcomeText({ kind: "unchanged", version })).toBe(
      "Unchanged since version 2026-11-01 06:30:00",
    );
  });

  it("says that a version is far smaller than the one before (#512)", () => {
    expect(
      outcomeText({ kind: "saved", version, shrunk: { from: 412, to: 8 } }),
    ).toBe(
      "Saved as version 2026-11-01 06:30:00, far smaller than the version before it: 8 lines, was 412",
    );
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

  it("names the lines the masking check found (#346)", () => {
    expect(
      gitOutcomeText({
        kind: "committed",
        commit: "abc1234",
        hosts: 2,
        files: ["Site/r1.cfg", "Site/r2.cfg"],
        mayHoldSecret: [
          { file: "Site/r1.cfg", lines: [4] },
          { file: "Site/r2.cfg", lines: [2, 9] },
        ],
      }),
    ).toBe(
      "Committed abc1234 to the git store: 2 of 2 hosts changed. May hold a secret (masked by the check, worth a look): Site/r1.cfg line 4; Site/r2.cfg lines 2, 9.",
    );
  });

  it("names the files a link kept from being written (#358)", () => {
    const refused = [
      { file: "Site/r1.cfg", reason: "a link or junction is in its way" },
    ];
    expect(
      gitOutcomeText({
        kind: "committed",
        commit: "abc1234",
        hosts: 2,
        files: ["Site/r2.cfg"],
        refused,
      }),
    ).toBe(
      "Committed abc1234 to the git store: 1 of 2 hosts changed. Not written: Site/r1.cfg (a link or junction is in its way).",
    );
    expect(gitOutcomeText({ kind: "unchanged", hosts: 1, refused })).toBe(
      "Nothing to commit to the git store: 1 host unchanged. Not written: Site/r1.cfg (a link or junction is in its way).",
    );
  });
});
