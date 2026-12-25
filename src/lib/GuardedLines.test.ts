// The question names each line that can take a device down (#120): in the
// steps question, and in a paste to several sessions with the sessions it
// goes to.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test } from "vitest";
import PasteConfirm from "./PasteConfirm.svelte";
import StepsConfirm from "./StepsConfirm.svelte";
import { guardedLines, type GuardHit } from "./paste";

let component: ReturnType<typeof mount> | null = null;

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

const ERASE: GuardHit = {
  number: 2,
  line: "erase flash:",
  command: "era[se] fla[sh:]",
  source: "platform",
};

test("the steps question names the line and focuses Cancel", () => {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(StepsConfirm, {
    target,
    props: {
      snippet: "wipe",
      preview: ["1. Send show clock", "2. Send erase flash:"],
      count: 2,
      target: "r1",
      environment: null,
      guarded: [{ ...ERASE, sessions: [] }],
      onrun: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  const line = target.querySelector("[data-guarded-line='2']");
  expect(line?.textContent).toContain("erase flash:");
  expect(line?.textContent).toContain("era[se] fla[sh:]");
  expect(line?.getAttribute("data-guarded-source")).toBe("platform");
  expect(document.activeElement?.getAttribute("data-steps")).toBe("cancel");
});

test("a line whose command does not say what it does is shown with it (#541)", () => {
  const target = document.body.appendChild(document.createElement("div"));
  const note = "This replaces the list of allowed VLANs.";
  component = mount(StepsConfirm, {
    target,
    props: {
      snippet: "trunk",
      preview: ["1. Send switchport trunk allowed vlan 10", "2. Send reload"],
      count: 2,
      target: "sw1",
      environment: null,
      guarded: [
        {
          number: 1,
          line: "switchport trunk allowed vlan 10",
          command: "sw[itchport] tr[unk] al[lowed] vl[an] <number>",
          source: "platform",
          note,
          sessions: [],
        },
        { ...ERASE, sessions: [] },
      ],
      onrun: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  const notes = target.querySelectorAll("[data-guarded-note]");
  expect(notes).toHaveLength(1);
  expect(notes[0].textContent).toBe(note);
  expect(notes[0].closest("[data-guarded-line='1']")).not.toBeNull();
});

test("a line keeps what it does when only a later session's guard says it (#541)", () => {
  const [line] = guardedLines([
    { name: "r1", guarded: [ERASE] },
    { name: "r2", guarded: [{ ...ERASE, note: "Erases it." }] },
  ]);
  expect(line.sessions).toEqual(["r1", "r2"]);
  expect(line.note).toBe("Erases it.");
});

test("steps with no such line name none and focus Run", () => {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(StepsConfirm, {
    target,
    props: {
      snippet: "look",
      preview: ["1. Send show clock"],
      count: 1,
      target: "r1",
      environment: null,
      onrun: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  expect(target.querySelector("[data-guarded]")).toBeNull();
  expect(document.activeElement?.getAttribute("data-steps")).toBe("run");
});

test("a paste to several sessions names each line once, with its sessions", () => {
  const lines = guardedLines([
    { name: "r1", guarded: [ERASE] },
    { name: "r2", guarded: [] },
    {
      name: "r3",
      guarded: [
        { ...ERASE },
        {
          number: 3,
          line: "nuke",
          command: "nuke",
          source: "workspace",
        },
      ],
    },
  ]);
  expect(lines.map((line) => [line.number, line.sessions])).toEqual([
    [2, ["r1", "r3"]],
    [3, ["r3"]],
  ]);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(PasteConfirm, {
    target,
    props: {
      text: "show clock\nerase flash:\nnuke\n",
      lineCount: 3,
      target: "r1",
      environment: null,
      lineDelayMs: 0,
      members: [
        { name: "r1", environment: null, lineDelayMs: 0, text: null },
        { name: "r2", environment: null, lineDelayMs: 0, text: null },
        { name: "r3", environment: null, lineDelayMs: 0, text: null },
      ],
      scope: "shown",
      guarded: lines,
      onsend: () => {},
      oncancel: () => {},
    },
  });
  flushSync();
  expect(
    target.querySelector("[data-guarded]")?.getAttribute("data-guarded"),
  ).toBe("2");
  expect(
    target.querySelector("[data-guarded-line='2']")?.textContent,
  ).toContain("to r1, r3");
  expect(
    target.querySelector("[data-guarded-line='3']")?.textContent,
  ).toContain("added by the workspace");
  expect(document.activeElement?.getAttribute("data-paste")).toBe("cancel");
});
