// A script job driving open sessions (#161): the grant card names the job
// and the sessions offered, ticks none for the user, and sends only the
// sessions ticked; the send card shows the text whole and the guarded
// lines; both take no answer for a moment after they appear; what scripts
// hold is listed with Take back, and follows the shell's changes.

import { timeOfDay } from "./when";
import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import ScriptSessionCards from "./ScriptSessionCards.svelte";
import {
  SCRIPT_GRANTS_EVENT,
  SCRIPT_QUESTION_CLOSED_EVENT,
  SCRIPT_QUESTION_EVENT,
  type RunGrants,
  type ScriptQuestion,
} from "./scriptSessions";
import { CARD_HOLD_MS } from "./cardHold.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
let held: RunGrants[] = [];
/** When the asking run started: 9:05:07 this morning. */
const STARTED = new Date(2026, 11, 20, 9, 5, 7).getTime();

function grant(changes: Partial<ScriptQuestion> = {}): ScriptQuestion {
  return {
    id: 1,
    run: 4,
    job: "scripts/drive.py",
    runStartedMs: STARTED,
    atMs: Date.now(),
    kind: "grant",
    asked: ["r1"],
    sessions: [
      {
        session: 10,
        name: "r1",
        title: "admin@r1",
        environment: null,
        inGroup: false,
      },
      {
        session: 11,
        name: "r1",
        title: "admin@r1 (2)",
        environment: "production",
        inGroup: true,
      },
    ],
    ...changes,
  } as ScriptQuestion;
}

function send(changes: Partial<ScriptQuestion> = {}): ScriptQuestion {
  return {
    id: 2,
    run: 4,
    job: "scripts/drive.py",
    runStartedMs: STARTED,
    atMs: Date.now(),
    kind: "send",
    session: 11,
    name: "r1",
    environment: "production",
    lines: 2,
    shown: "show version\nreload",
    guarded: [
      { number: 2, line: "reload", command: "reload", source: "everywhere" },
    ],
    continued: false,
    ...changes,
  } as ScriptQuestion;
}

const text = (selector: string) =>
  document.querySelector(selector)?.textContent?.replace(/\s+/g, " ").trim() ??
  "";
const button = (selector: string) =>
  document.querySelector(selector) as HTMLButtonElement;

async function start(waiting: ScriptQuestion[] = []) {
  shell = fakeShell();
  shell.answer("script_session_questions", () => waiting);
  shell.answer("script_session_answer", () => true);
  shell.answer("script_session_grants", () => held);
  shell.answer("script_session_revoke", (args) => {
    held = held
      .map((run) => ({
        ...run,
        sessions: run.sessions.filter(
          (session) =>
            args.session !== null && session.session !== args.session,
        ),
      }))
      .filter((run) => run.sessions.length > 0);
    return true;
  });
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(ScriptSessionCards, { target });
  await settle();
  flushSync();
}

async function pastHold() {
  await new Promise<void>((resolve) => setTimeout(resolve, CARD_HOLD_MS + 50));
  await settle();
  flushSync();
}

/** A click as the user makes it: the press, then the click. */
function press(element: HTMLElement) {
  element.dispatchEvent(
    new MouseEvent("mousedown", { bubbles: true, detail: 1 }),
  );
  element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
}

beforeEach(() => {
  document.body.innerHTML = "";
  held = [];
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
});

test("a grant names the job and the sessions, ticks none, and sends only those ticked", async () => {
  await start();
  await shell.emit(SCRIPT_QUESTION_EVENT, grant());
  await settle();
  flushSync();
  expect(text("[data-script-question-job]")).toContain(
    `The script job scripts/drive.py (run started ${timeOfDay(new Date(STARTED))}) asks for the open sessions of r1`,
  );
  expect(
    document.querySelectorAll("[data-script-offered] input:checked"),
  ).toHaveLength(0);
  expect(text('[data-script-offered="11"]')).toContain("production");
  expect(
    document.querySelector("[data-script-offered-in-group]"),
  ).not.toBeNull();
  expect(text("[data-script-question-covers]")).toContain(
    "Typing in a session takes it back",
  );
  // Nothing in it is focused, and a yes needs a session.
  const card = document.querySelector("[data-script-question]")!;
  expect(card.contains(document.activeElement)).toBe(false);
  await pastHold();
  expect(button("[data-script-question-allow]").disabled).toBe(true);
  (
    document.querySelector(
      '[data-script-offered="10"] input',
    ) as HTMLInputElement
  ).click();
  flushSync();
  expect(text("[data-script-question-allow]")).toBe("Let it drive 1 session");
  press(button("[data-script-question-allow]"));
  await settle();
  flushSync();
  expect(document.querySelector("[data-script-question]")).toBeNull();
  expect(shell.called("script_session_answer").map((c) => c.args)).toEqual([
    { id: 1, allow: true, sessions: [10] },
  ]);
});

test("a new card takes no answer at first", async () => {
  await start([grant()]);
  expect(document.querySelector("[data-card-held]")).not.toBeNull();
  expect(button("[data-script-question-refuse]").disabled).toBe(true);
  press(button("[data-script-question-refuse]"));
  await settle();
  expect(shell.called("script_session_answer")).toHaveLength(0);
  await pastHold();
  press(button("[data-script-question-refuse]"));
  await settle();
  expect(shell.called("script_session_answer").map((c) => c.args)).toEqual([
    { id: 1, allow: false, sessions: [] },
  ]);
});

test("a send shows the text whole, the guarded line, and the host's production", async () => {
  await start([send({ shown: "show version\nreload\u202e" })]);
  const card = document.querySelector('[data-script-question="send"]')!;
  expect(card.textContent).toContain("a production host");
  expect(text("[data-script-question-job]")).toContain("sends these 2 lines");
  // Invisible and direction-changing characters are written out.
  const shown = document.querySelector(
    "[data-script-question-text]",
  )!.textContent!;
  expect(shown).toContain("show version\nreload");
  expect(shown).not.toContain("\u202e");
  expect(document.querySelector('[data-guarded-line="2"]')).not.toBeNull();
  await pastHold();
  press(button("[data-script-question-allow]"));
  await settle();
  expect(shell.called("script_session_answer").map((c) => c.args)).toEqual([
    { id: 2, allow: true, sessions: [] },
  ]);
});

test("a question that closed unanswered goes", async () => {
  await start([grant({ id: 3 })]);
  await shell.emit(SCRIPT_QUESTION_CLOSED_EVENT, 3);
  await settle();
  flushSync();
  expect(document.querySelector("[data-script-question]")).toBeNull();
});

test("what scripts drive is listed and can be taken back", async () => {
  held = [
    {
      run: 4,
      job: "scripts/drive.py",
      sessions: [
        {
          session: 10,
          name: "r1",
          host: "Site/r1.yaml",
          environment: null,
          ended: null,
        },
        {
          session: 12,
          name: "r2",
          host: "Site/r2.yaml",
          environment: "production",
          ended: null,
        },
        {
          session: 13,
          name: "r3",
          host: null,
          environment: null,
          ended: "the session closed",
        },
      ],
    },
  ];
  await start();
  expect(text("[data-script-grant]")).toContain(
    "The script job scripts/drive.py drives",
  );
  // An ended grant is not listed.
  expect(
    [...document.querySelectorAll("[data-script-grant-session]")].map((each) =>
      each.getAttribute("data-script-grant-session"),
    ),
  ).toEqual(["10", "12"]);
  button('[data-script-grant-revoke="10"]').click();
  await settle();
  flushSync();
  expect(shell.called("script_session_revoke").map((c) => c.args)).toEqual([
    { run: 4, session: 10 },
  ]);
  expect(document.querySelector('[data-script-grant-session="10"]')).toBeNull();

  // A change in the shell (the run ended): the list follows.
  held = [];
  await shell.emit(SCRIPT_GRANTS_EVENT, null);
  await settle();
  flushSync();
  expect(document.querySelector("[data-script-grant]")).toBeNull();
});

test("a session window shows none of it", async () => {
  shell = fakeShell("session-3");
  shell.answer("script_session_questions", () => [grant()]);
  shell.answer("script_session_grants", () => []);
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(ScriptSessionCards, { target });
  await settle();
  flushSync();
  expect(document.querySelector("[data-script-question]")).toBeNull();
  expect(shell.called("script_session_questions")).toHaveLength(0);
});

test("each card says when the asking run started, to tell two runs of a script apart", async () => {
  await start();
  const started = timeOfDay(new Date(STARTED));
  await shell.emit(SCRIPT_QUESTION_EVENT, grant());
  await settle();
  flushSync();
  expect(text("[data-script-question-run]")).toBe(`run started ${started}`);
  await shell.emit(SCRIPT_QUESTION_EVENT, send({ id: 3, run: 5 }));
  await settle();
  flushSync();
  const runs = [...document.querySelectorAll("[data-script-question-run]")];
  expect(runs.map((run) => run.textContent?.trim())).toEqual([
    `run started ${started}`,
    `run started ${started}`,
  ]);
});

test("a send that ends a line the script typed before says the line is on the device already", async () => {
  await start();
  await shell.emit(
    SCRIPT_QUESTION_EVENT,
    send({ lines: 1, shown: "reload\n", continued: true }),
  );
  await settle();
  flushSync();
  expect(text("[data-script-question-text]")).toBe("reload");
  expect(text("[data-script-question-continued]")).toContain(
    "typed on the device's line already, without its Enter",
  );
  await shell.emit(SCRIPT_QUESTION_EVENT, send({ id: 9, run: 6 }));
  await settle();
  flushSync();
  expect(
    document.querySelectorAll("[data-script-question-continued]"),
  ).toHaveLength(1);
});
