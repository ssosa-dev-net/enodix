// The card that says a secret manager is being asked (#177): shown only
// once a lookup has taken a moment, gone when it is over, and with a way to
// stop it.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import SecretLookupsNotice from "./SecretLookupsNotice.svelte";
import { SECRET_LOOKUPS_EVENT, type WaitingLookup } from "./secretManagers";
import { fakeShell, type FakeShell } from "../test/shell";

let shell: FakeShell;
let shown: ReturnType<typeof mount> | null = null;

const lookup = (changes: Partial<WaitingLookup>): WaitingLookup => ({
  id: 1,
  manager: "one_password",
  title: "1Password",
  what: "password",
  profile: "lab",
  started: true,
  ...changes,
});

const card = () => document.querySelector("[data-secret-lookups]");
const lines = () =>
  [...document.querySelectorAll("[data-secret-lookup] p")].map((line) =>
    line.textContent!.replace(/\s+/g, " ").trim(),
  );

async function pass(milliseconds: number) {
  await vi.advanceTimersByTimeAsync(milliseconds);
  flushSync();
}

async function hear(...waiting: WaitingLookup[]) {
  await shell.emit(SECRET_LOOKUPS_EVENT, waiting);
  await pass(0);
}

async function show(waiting: WaitingLookup[] = []) {
  shell.answer("secret_lookups_waiting", () => waiting);
  shown = mount(SecretLookupsNotice, { target: document.body });
  await pass(0);
}

beforeEach(() => {
  vi.useFakeTimers();
  shell = fakeShell();
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  vi.useRealTimers();
});

test("a manager that answers at once shows nothing", async () => {
  await show();
  await hear(lookup({}));
  await pass(300);
  await hear();
  await pass(5000);
  expect(card()).toBeNull();
});

test("one that takes a moment is named, with what it is asked", async () => {
  await show();
  await hear(
    lookup({}),
    lookup({ id: 2, what: "enable_secret", profile: "core", started: false }),
  );
  await pass(1000);
  expect(lines()).toEqual([
    "1Password is asked for the password of the profile lab.",
    "1Password will be asked next for the enable secret of the profile core.",
  ]);
  await hear();
  expect(card()).toBeNull();
});

test("a lookup that ran before the window listened is shown, and stopped", async () => {
  await show([lookup({ id: 7 })]);
  await pass(1000);
  document
    .querySelector<HTMLButtonElement>("[data-secret-lookup-stop]")!
    .click();
  await pass(0);
  expect(shell.called("secret_lookup_stop").at(-1)!.args).toEqual({ id: 7 });
});
