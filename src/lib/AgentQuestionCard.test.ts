// The question about a program outside every job (#95): it names the
// program by the file the system says, what it asks for and the
// workspace; only a click answers it, and the answer reaches the shell.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import AgentQuestionCard from "./AgentQuestionCard.svelte";
import { AGENT_QUESTION_EVENT, type AgentQuestion } from "./credentials";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

function question(changes: Partial<AgentQuestion>): AgentQuestion {
  return {
    id: 1,
    program: "C:\\Users\\me\\AppData\\Local\\Temp\\grabber.exe",
    process: 4242,
    scope: "ws",
    kind: "profile",
    name: "lab",
    atMs: Date.now(),
    ...changes,
  };
}

const cards = () => [...document.querySelectorAll("[data-agent-question]")];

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

test("a question names the program's file, its process and what it asks for", async () => {
  await start();
  await shell.emit(AGENT_QUESTION_EVENT, question({}));
  await settle();
  flushSync();
  expect(cards()).toHaveLength(1);
  expect(
    document.querySelector("[data-agent-question-program]")?.textContent,
  ).toBe("C:\\Users\\me\\AppData\\Local\\Temp\\grabber.exe");
  const text = cards()[0].textContent?.replace(/\s+/g, " ") ?? "";
  expect(text).toContain("Process 4242.");
  expect(text).toContain("credential profile lab of the open workspace");
  // Nothing in it is focused: a key press cannot answer it.
  expect(cards()[0].contains(document.activeElement)).toBe(false);
});

test("the questions already waiting are shown when the window opens", async () => {
  await start([question({ id: 7, name: "core" })]);
  expect(cards()).toHaveLength(1);
});

test("allowing and refusing reach the shell and take the card away", async () => {
  await start([
    question({ id: 1 }),
    question({ id: 2, program: "/usr/bin/x" }),
  ]);
  (
    document.querySelector(
      '[data-agent-question="1"] [data-agent-question-allow]',
    ) as HTMLButtonElement
  ).click();
  (
    document.querySelector(
      '[data-agent-question="2"] [data-agent-question-refuse]',
    ) as HTMLButtonElement
  ).click();
  await settle();
  flushSync();
  expect(cards()).toHaveLength(0);
  expect(shell.called("credential_agent_answer").map((c) => c.args)).toEqual([
    { id: 1, allow: true },
    { id: 2, allow: false },
  ]);
});

test("the same question again makes no second card", async () => {
  await start([question({})]);
  await shell.emit(AGENT_QUESTION_EVENT, question({}));
  await settle();
  flushSync();
  expect(cards()).toHaveLength(1);
});
