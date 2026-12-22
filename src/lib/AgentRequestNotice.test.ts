// The notice of credential requests from outside the app's jobs (#95):
// the shell reports each new request the agent keeps; the card shows the
// ones from outside every job (a stolen token included), and what was
// given stays on it until dismissed, however many refusals follow.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import AgentRequestNotice from "./AgentRequestNotice.svelte";
import {
  AGENT_REQUEST_EVENT,
  askedFor,
  outcome,
  type AgentRequest,
} from "./credentials";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;

function request(changes: Partial<AgentRequest>): AgentRequest {
  const refused = changes.refused ?? null;
  return {
    atMs: Date.now(),
    kind: "profile",
    scope: "ws",
    name: "lab",
    program: "C:\\Tools\\grabber.exe",
    process: 4242,
    job: null,
    outside: true,
    refused: null,
    found: refused === null,
    count: 1,
    uses: [],
    ...changes,
  };
}

const card = () => document.querySelector("[data-agent-notice]");
const items = (kind: string) =>
  [...document.querySelectorAll(`[data-agent-notice-item="${kind}"]`)].map(
    (item) => item.textContent?.replace(/\s+/g, " ").trim() ?? "",
  );

async function hear(...requests: AgentRequest[]) {
  for (const each of requests) await shell.emit(AGENT_REQUEST_EVENT, each);
  await settle();
  flushSync();
}

beforeEach(async () => {
  shell = fakeShell();
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(AgentRequestNotice, { target });
  await settle();
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = "";
});

test("a request from outside a job is shown, naming the program and what it got", async () => {
  await hear(
    request({}),
    request({
      kind: "secret",
      name: "netbox-token",
      program: "/usr/bin/curl",
      refused: "only the workspace open in the app is answered",
    }),
  );
  expect(card()).not.toBeNull();
  expect(items("given")).toEqual([
    "grabber.exe asked for the profile lab: given.",
  ]);
  expect(items("refused")).toEqual([
    "One request got nothing, the last: curl asked for the secret netbox-token (refused: only the workspace open in the app is answered).",
  ]);
});

test("a job's own requests are not shown", async () => {
  await hear(
    request({ job: "scripts/backup.py", outside: false }),
    request({
      job: "scripts/backup.py",
      outside: false,
      refused: "not the profile of one of the job's hosts",
    }),
  );
  expect(card()).toBeNull();
});

test("a token shown from outside its job is shown as such", async () => {
  await hear(
    request({
      job: "scripts/backup.py",
      refused: "the asking program is not one of the job's processes",
    }),
  );
  expect(items("stolen")).toEqual([
    "grabber.exe showed the token of the job scripts/backup.py to ask for the profile lab: refused. It is not one of that job's processes.",
  ]);
});

test("a stolen token tried on tunnels is shown as such", async () => {
  await hear(
    request({
      kind: "tunnel",
      name: "Site/r1.yaml",
      job: "scripts/backup.py",
      refused: "the asking program is not one of the job's processes",
    }),
  );
  expect(items("stolen")).toEqual([
    "grabber.exe showed the token of the job scripts/backup.py to ask for tunnels to Site/r1.yaml: refused. It is not one of that job's processes.",
  ]);
});

test("a stolen token tried on an open session is shown as such", async () => {
  const tried = {
    kind: "session" as const,
    job: "scripts/drive.py",
    refused: "the asking program is not one of the job's processes",
  };
  await hear(
    request({ ...tried, name: "Site/r1.yaml" }),
    request({ ...tried, name: "" }),
  );
  expect(items("stolen")).toEqual([
    "grabber.exe showed the token of the job scripts/drive.py to ask for an open session to Site/r1.yaml: refused. It is not one of that job's processes.",
    "grabber.exe showed the token of the job scripts/drive.py to ask for an open session: refused. It is not one of that job's processes.",
  ]);
});

test("the list says what a script did in the session it was let into", () => {
  const used = (uses: AgentRequest["uses"]) => {
    const kind = "session" as const;
    const entry = request({ kind, name: "Site/r1.yaml", outside: false, uses });
    return `${askedFor(entry)}, ${outcome(entry)}`;
  };
  expect(used([])).toBe("an open session to Site/r1.yaml, let in");
  expect(used(["typed"])).toBe(
    "an open session to Site/r1.yaml, let in, it typed there",
  );
  expect(used(["read", "typed"])).toBe(
    "an open session to Site/r1.yaml, let in, it read and typed there",
  );
});

test("the list says what a script's tunnels went through", () => {
  const opened = request({
    kind: "tunnel",
    name: "Site/r1.yaml through bastion.yaml",
    job: "scripts/backup.py",
    outside: false,
  });
  expect(`${askedFor(opened)}, ${outcome(opened)}`).toBe(
    "tunnels to Site/r1.yaml through bastion.yaml, opened",
  );
});

test("refusals that follow never push out what was given", async () => {
  await hear(request({}));
  const flood = Array.from({ length: 50 }, (_, index) =>
    request({ name: `guess-${index}`, refused: "only the workspace open" }),
  );
  await hear(...flood);
  expect(items("given")).toEqual([
    "grabber.exe asked for the profile lab: given.",
  ]);
  expect(items("refused")[0]).toMatch(/^50 requests got nothing, the last: /);
});

test("names that are not there are not called given, nor push out what was", async () => {
  await hear(request({}));
  const flood = Array.from({ length: 300 }, (_, index) =>
    request({ name: `nothing-${index}`, found: false }),
  );
  await hear(...flood);
  expect(items("given")).toEqual([
    "grabber.exe asked for the profile lab: given.",
  ]);
  expect(items("refused")).toEqual([
    "300 requests got nothing, the last: grabber.exe asked for the profile nothing-299 (nothing there).",
  ]);
});

test("dismissing clears the card until the next request", async () => {
  await hear(request({}));
  (
    document.querySelector("[data-agent-notice-dismiss]") as HTMLButtonElement
  ).click();
  flushSync();
  expect(card()).toBeNull();
  await hear(request({ name: "core" }));
  expect(items("given")).toEqual([
    "grabber.exe asked for the profile core: given.",
  ]);
});
