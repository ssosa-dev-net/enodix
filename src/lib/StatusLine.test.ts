// Where what is typed goes, as the status line says it (#705).
import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import StatusLine from "./StatusLine.svelte";
import { groupView } from "./groupState.svelte";
import type { GroupLink } from "./layout";
import { fakeShell } from "../test/shell";

let shown: ReturnType<typeof mount> | null = null;
let terminal: HTMLTextAreaElement;
let field: HTMLInputElement;

beforeEach(() => {
  fakeShell("main");
  document.body.innerHTML =
    '<div class="xterm"><textarea></textarea></div><input />';
  terminal = document.querySelector("textarea")!;
  field = document.querySelector("input")!;
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  groupView.overview = null;
  document.body.innerHTML = "";
});

function show(member = false, connected = true) {
  shown = mount(StatusLine, {
    target: document.body,
    props: {
      vault: null,
      session: { name: "r1", cols: 80, rows: 24, connected, member },
      layout: { groupSize: member ? 3 : 0, groupRevision: 1 },
    },
  });
  flushSync();
}

const says = () => {
  flushSync();
  return document.querySelector("[data-status-session]")!.textContent!.trim();
};

const members = (...links: [GroupLink, boolean][]) => ({
  revision: 1,
  sessions: links.length,
  production: links.filter(([, production]) => production).length,
  members: links.map(([link, production], index) => ({
    window: 0,
    tab: index,
    session: index,
    name: `r${index}`,
    production,
    link,
  })),
});

test("the session is named as where typing goes only while a terminal has the keys", () => {
  field.focus();
  show();
  expect(says()).toBe("r1");
  terminal.focus();
  expect(says()).toBe("Typing goes to r1");
  field.focus();
  expect(says()).toBe("r1");
});

test("nothing typed goes to a session that is not connected", () => {
  terminal.focus();
  show(false, false);
  expect(says()).toBe("r1");
});

test("in a group it counts the connected ones, and never leaves production out", () => {
  terminal.focus();
  show(true);
  expect(says()).toBe("Typing goes to 3 sessions, production not known yet");
  groupView.overview = members(
    ["connected", false],
    ["connected", true],
    ["closed", true],
  );
  expect(says()).toBe("Typing goes to 2 sessions, 1 production");
});
