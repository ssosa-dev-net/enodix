import { describe, expect, it } from "vitest";
import { fromText, move, toDraft, toSteps } from "./stepsDraft";
import type { SnippetSteps } from "./workspace";

const steps: SnippetSteps = {
  steps: [
    {
      send: "show version",
      wait: { kind: "prompt" },
      timeoutSecs: 5,
      condition: null,
      capture: [{ name: "ver", pattern: "/Version (\\S+)/" }],
    },
    {
      send: null,
      wait: { kind: "for", pattern: "done" },
      timeoutSecs: null,
      condition: { kind: "unless", pattern: "% Error" },
      capture: [],
    },
  ],
  answers: [{ when: "[confirm]", send: "" }],
  stops: ["% Invalid input"],
  timeoutSecs: 45,
};

describe("the steps editor draft", () => {
  it("gives the steps back as they were read", () => {
    expect(toSteps(toDraft(steps))).toEqual(steps);
  });

  it("keeps a step that sends just Enter, one that sends nothing and one that sends a line apart", () => {
    const given: SnippetSteps = {
      steps: [
        {
          send: "",
          wait: { kind: "for", pattern: "[confirm]" },
          timeoutSecs: null,
        },
        { send: null, wait: { kind: "prompt" }, timeoutSecs: null },
        { send: "y", wait: { kind: "nothing" }, timeoutSecs: null },
      ].map((step) => ({
        ...step,
        condition: null,
        capture: [],
      })) as SnippetSteps["steps"],
      answers: [],
      stops: [],
      timeoutSecs: 30,
    };
    const draft = toDraft(given);
    expect(draft.steps.map((step) => step.sendKind)).toEqual([
      "enter",
      "nothing",
      "line",
    ]);
    expect(toSteps(draft)).toEqual(given);
  });

  it("writes a line left empty as sending nothing, and just Enter as an empty line", () => {
    const draft = toDraft(steps);
    draft.steps[0].send = "";
    draft.steps[0].timeout = "";
    let written = toSteps(draft);
    expect(written.steps[0].send).toBeNull();
    expect(written.steps[0].timeoutSecs).toBeNull();
    draft.steps[0].sendKind = "enter";
    written = toSteps(draft);
    expect(written.steps[0].send).toBe("");
  });

  it("holds a timeout at what the core can hold", () => {
    const draft = toDraft(steps);
    draft.timeout = "99999999999999999999";
    expect(toSteps(draft).timeoutSecs).toBe(4294967295);
  });

  it("writes a timeout that is not a number as 0, for the core to refuse", () => {
    const draft = toDraft(steps);
    draft.timeout = "soon";
    draft.steps[0].timeout = "-3";
    const written = toSteps(draft);
    expect(written.timeoutSecs).toBe(0);
    expect(written.steps[0].timeoutSecs).toBe(0);
  });

  it("turns text into one step a line, a blank line into just Enter", () => {
    const draft = fromText("show clock\n\nshow version\n\n");
    expect(toSteps(draft).steps.map((step) => step.send)).toEqual([
      "show clock",
      "",
      "show version",
    ]);
    expect(toSteps(draft).timeoutSecs).toBe(30);
    expect(toSteps(fromText("")).steps.map((step) => step.send)).toEqual([
      null,
    ]);
  });

  it("moves an item and ignores a move out of range", () => {
    const list = ["a", "b", "c"];
    move(list, 2, 0);
    expect(list).toEqual(["c", "a", "b"]);
    move(list, 0, -1);
    move(list, 2, 3);
    expect(list).toEqual(["c", "a", "b"]);
  });
});
