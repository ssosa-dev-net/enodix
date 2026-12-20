import { describe, expect, it } from "vitest";
import { firstSent, stepsText } from "./steps";
import type { SnippetSteps } from "./workspace";

const steps: SnippetSteps = {
  steps: [
    {
      send: "show version",
      wait: { kind: "prompt" },
      timeoutSecs: null,
      condition: null,
      capture: [{ name: "version", pattern: "/Version (\\S+)/" }],
    },
    {
      send: "dir {{version}}",
      wait: { kind: "prompt" },
      timeoutSecs: null,
      condition: { kind: "if", pattern: "/Version 15\\./" },
      capture: [],
    },
    {
      send: null,
      wait: { kind: "for", pattern: "done" },
      timeoutSecs: null,
      condition: { kind: "unless", pattern: "% Error" },
    },
  ],
  answers: [{ when: "[confirm]", send: "" }],
  stops: ["% Invalid input"],
  timeoutSecs: 30,
};

describe("stepsText", () => {
  it("shows each step's condition and the values it keeps (#162)", () => {
    expect(stepsText(steps).split("\n")).toEqual([
      "answer [confirm] -> (Enter)",
      "stop at % Invalid input",
      "show version  keep {{version}} from /Version (\\S+)/",
      "dir {{version}}  if /Version 15\\./",
      "wait for done  unless % Error",
    ]);
  });

  it("reads steps written before conditions and kept values", () => {
    const plain: SnippetSteps = {
      steps: [
        { send: "show clock", wait: { kind: "nothing" }, timeoutSecs: 5 },
      ],
      answers: [],
      stops: [],
      timeoutSecs: 30,
    };
    expect(stepsText(plain)).toBe("show clock  (no wait)");
    expect(firstSent(steps)).toBe("show version");
  });
});
