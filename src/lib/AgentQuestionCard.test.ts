// The question about a program outside every job (#95): it names the
// program by the file the system says (invisible and direction-changing
// characters written out), the program that started it, what it asks for
// and the workspace; it says what a yes covers; only a click answers it,
// and the answer reaches the shell. A question whose time passed goes.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import AgentDecisions from "./AgentDecisions.svelte";
import AgentQuestionCard from "./AgentQuestionCard.svelte";
import {
  AGENT_QUESTION_CLOSED_EVENT,
  AGENT_QUESTION_EVENT,
  type AgentDecision,
  type AgentQuestion,
} from "./credentials";
import {
  fakeShell,
  pastCardHold,
  pending,
  settle,
  type FakeShell,
} from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

const CLI = "C:\\Users\\me\\AppData\\Local\\enodix\\enodix-cli.exe";
const PYTHON = "C:\\Python312\\python.exe";

function question(changes: Partial<AgentQuestion>): AgentQuestion {
  return {
    id: 1,
    program: CLI,
    process: 4242,
    caller: PYTHON,
    callerProcess: 4100,
    scope: "ws",
    kind: "profile",
    name: "lab",
    atMs: Date.now(),
    ...changes,
  };
}

const cards = () => [...document.querySelectorAll("[data-agent-question]")];
const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";

async function start(waiting: AgentQuestion[] = []) {
  shell = fakeShell();
  shell.answer("credential_agent_questions", () => waiting);
  shell.answer("credential_agent_answer", () => true);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(AgentQuestionCard, { target });
  await settle();
  flushSync();
}

beforeEach(() => {
  document.body.innerHTML = "";
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

test("a question names the asking program, what the system says started it, and what it asks for", async () => {
  await start();
  await shell.emit(AGENT_QUESTION_EVENT, question({}));
  await settle();
  flushSync();
  expect(cards()).toHaveLength(1);
  expect(text("[data-agent-question-program]")).toBe(`${CLI} (process 4242)`);
  expect(text("[data-agent-question-caller]")).toBe(`${PYTHON} (process 4100)`);
  const all = cards()[0].textContent?.replace(/\s+/g, " ") ?? "";
  expect(all).toContain("credential profile lab of the open workspace");
  // Shown as what the system reports, not trusted.
  expect(all).toContain("Started by, as the system reports it");
  // What a yes covers: a key, kept by a script, never by a run by hand.
  const covers = text("[data-agent-question-covers]").replace(/\s+/g, " ");
  expect(covers).toContain("hands it a key that answers its later requests");
  expect(covers).toContain("run by hand asks each time");
  expect(covers).toContain("the app closes, or 8 hours pass");
  expect(text("[data-agent-question-allow]")).toBe("Allow");
  // Nothing in it is focused: a key press cannot answer it.
  expect(cards()[0].contains(document.activeElement)).toBe(false);
});

test("a path with direction-changing characters shows them written out", async () => {
  // A folder named U+202E "lacoL" U+202C reads as "Local" on screen.
  const spoofed = "C:\\Users\\me\\AppData\\\u202elacoL\u202c\\enodix-cli.exe";
  await start([question({ program: spoofed, caller: spoofed })]);
  const shown = text("[data-agent-question-program]");
  expect(shown).toContain("\\u{202E}lacoL\\u{202C}");
  expect(shown).not.toContain("\u202e");
});

test("with no starting program known, none is named", async () => {
  await start([question({ caller: null, callerProcess: null })]);
  expect(document.querySelector("[data-agent-question-caller]")).toBeNull();
  expect(text("[data-agent-question-allow]")).toBe("Allow");
});

test("the questions already waiting are shown when the window opens", async () => {
  await start([question({ id: 7, name: "core" })]);
  expect(cards()).toHaveLength(1);
});

test("allowing and refusing reach the shell and take the card away", async () => {
  await start([
    question({ id: 1 }),
    question({ id: 2, program: "/usr/bin/x", caller: "/usr/bin/x" }),
  ]);
  // One at a time, the oldest first: over each other, a click would answer
  // one that was not read.
  expect(cards()).toHaveLength(1);
  expect(text("[data-agent-question-count]")).toBe("(1 of 2)");
  const button = (id: number, answer: string) =>
    document.querySelector<HTMLButtonElement>(
      `[data-agent-question="${id}"] [data-agent-question-${answer}]`,
    )!;
  await pastCardHold();
  button(1, "allow").click();
  await settle();
  flushSync();
  // The second click of a double click lands on the next card.
  expect(document.querySelector("[data-agent-question-count]")).toBeNull();
  expect(button(2, "allow").disabled).toBe(true);
  button(2, "allow").click();
  await pastCardHold();
  button(2, "refuse").click();
  await settle();
  flushSync();
  expect(cards()).toHaveLength(0);
  expect(shell.called("credential_agent_answer").map((c) => c.args)).toEqual([
    { id: 1, allow: true },
    { id: 2, allow: false },
  ]);
});

test("a question asked while the window reads those waiting is kept", async () => {
  shell = fakeShell();
  const waiting = pending<AgentQuestion[]>();
  shell.answer("credential_agent_questions", () => waiting.promise);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(AgentQuestionCard, { target });
  await settle();
  await shell.emit(AGENT_QUESTION_EVENT, question({ id: 9 }));
  waiting.resolve([]);
  await settle();
  flushSync();
  expect(cards()).toHaveLength(1);
});

test("a question that closed unanswered goes from the screen", async () => {
  await start([question({ id: 3 })]);
  await shell.emit(AGENT_QUESTION_CLOSED_EVENT, 3);
  await settle();
  flushSync();
  expect(cards()).toHaveLength(0);
});

test("the same question again makes no second card", async () => {
  await start([question({})]);
  await shell.emit(AGENT_QUESTION_EVENT, question({}));
  await settle();
  flushSync();
  expect(cards()).toHaveLength(1);
});

test("a yes that holds can be taken back", async () => {
  shell = fakeShell();
  let held: AgentDecision[] = [
    {
      id: 5,
      program: CLI,
      process: 4242,
      caller: PYTHON,
      scope: "lab-ws",
      atMs: Date.now(),
      untilMs: Date.now() + 8 * 3600 * 1000,
    },
  ];
  shell.answer("credential_agent_decisions", () => held);
  shell.answer("credential_agent_forget", () => {
    held = [];
    return true;
  });
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(AgentDecisions, { target });
  await settle();
  flushSync();
  expect(text("[data-agent-decision]")).toContain("enodix-cli.exe");
  expect(text("[data-agent-decision]")).toContain(
    "allowed, process 4242, started by python.exe, until",
  );
  (
    document.querySelector("[data-agent-decision-forget]") as HTMLButtonElement
  ).click();
  await settle();
  flushSync();
  expect(shell.called("credential_agent_forget").map((c) => c.args)).toEqual([
    { id: 5 },
  ]);
  expect(document.querySelector("[data-agent-decision]")).toBeNull();
});
