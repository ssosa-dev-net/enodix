// Locking the vault while the app runs (#96): the status line's Lock and
// Unlock, the card that asks for the master password over the window, and
// the input the idle lock counts (only that there was some, now and then),
// and the preference to lock when the computer locks or sleeps.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import StatusLine from "./StatusLine.svelte";
import VaultSection from "./VaultSection.svelte";
import VaultUnlockCard from "./VaultUnlockCard.svelte";
import { preferences, type Preferences } from "./preferences.svelte";
import { followUserInput, INPUT_REPORT_MS } from "./userInput";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";
import type { VaultStatus } from "./vault";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
  vi.restoreAllMocks();
});

function statusLine(vault: VaultStatus) {
  const onlock = vi.fn();
  const onunlock = vi.fn();
  shown = mount(StatusLine, {
    target,
    props: { vault, session: null, onlock, onunlock },
  });
  flushSync();
  return { onlock, onunlock };
}

const lock = () => target.querySelector<HTMLButtonElement>("[data-vault-lock]");
const unlock = () =>
  target.querySelector<HTMLButtonElement>("[data-vault-unlock]");

test("an unlocked vault has Lock in the status line", () => {
  const { onlock, onunlock } = statusLine("unlocked");
  expect(unlock()).toBeNull();
  lock()!.click();
  expect(onlock).toHaveBeenCalledOnce();
  expect(onunlock).not.toHaveBeenCalled();
});

test("a locked vault has Unlock in the status line", () => {
  const { onunlock } = statusLine("locked");
  expect(lock()).toBeNull();
  unlock()!.click();
  expect(onunlock).toHaveBeenCalledOnce();
});

test("with the vault off there is nothing to lock", () => {
  statusLine("off");
  expect(lock()).toBeNull();
  expect(unlock()).toBeNull();
});

test("the card unlocks with the master password, and Escape leaves it locked", async () => {
  shell.answer("vault_unlock", () => undefined);
  const onunlocked = vi.fn();
  const oncancel = vi.fn();
  shown = mount(VaultUnlockCard, {
    target,
    props: {
      reason: "Stored logins wait.",
      window: true,
      onunlocked,
      oncancel,
    },
  });
  flushSync();
  const input = target.querySelector<HTMLInputElement>("input")!;
  expect(document.activeElement).toBe(input);

  input.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  expect(oncancel).toHaveBeenCalledOnce();

  input.value = "the master";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
  target
    .querySelector<HTMLButtonElement>('[data-vault-unlock-card="unlock"]')!
    .click();
  await settle();
  expect(shell.called("vault_unlock").map((call) => call.args)).toEqual([
    { password: "the master" },
  ]);
  expect(onunlocked).toHaveBeenCalledOnce();
});

test("input is reported now and then, never what it was", async () => {
  let now = 1_000_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  followUserInput();
  followUserInput();
  await settle();
  // A window opening is no input.
  expect(shell.called("vault_user_input")).toHaveLength(0);

  window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
  await settle();
  expect(shell.called("vault_user_input")).toHaveLength(1);
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "b" }));
  window.dispatchEvent(new PointerEvent("pointerdown"));
  expect(shell.called("vault_user_input")).toHaveLength(1);

  await settle();
  expect(shell.called("vault_user_input")).toHaveLength(1);

  now += INPUT_REPORT_MS;
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "c" }));
  await settle();
  expect(shell.called("vault_user_input").map((call) => call.args)).toEqual([
    {},
    {},
  ]);
});

test("locking when the computer locks or sleeps is on as it starts and can be turned off", async () => {
  shell.answer("vault_status", () => "unlocked");
  shell.answer("vault_keychain", () => true);
  shell.answer(
    "preferences_save",
    (args) => (args as { preferences: Preferences }).preferences,
  );
  shown = mount(VaultSection, { target });
  await settle();
  flushSync();
  const box = target.querySelector<HTMLInputElement>(
    "[name=vault-lock-with-computer]",
  )!;
  expect(box.checked).toBe(true);
  expect(box.closest("label")!.textContent).toContain(
    "Lock when the computer locks or sleeps",
  );

  box.click();
  await settle();
  expect(
    shell
      .called("preferences_save")
      .map(
        (call) =>
          (call.args as { preferences: Preferences }).preferences
            .vaultLockWithComputer,
      ),
  ).toEqual([false]);
  expect(preferences.current.vaultLockWithComputer).toBe(false);
});

/** The Security section with the vault unlocked and what the shell says
 * it watches of the computer. */
async function securityWith(watch: unknown) {
  shell.answer("vault_status", () => "unlocked");
  shell.answer("vault_keychain", () => true);
  shell.answer("computer_watch_status", () => watch);
  shell.answer(
    "preferences_save",
    (args) => (args as { preferences: Preferences }).preferences,
  );
  shown = mount(VaultSection, { target });
  await settle();
  flushSync();
}

const watchNote = () =>
  target.querySelector<HTMLElement>("[data-computer-watch]");

test("the option says when the computer locking is not heard, and offers the idle lock (#355)", async () => {
  preferences.current.vaultLockWithComputer = true;
  preferences.current.vaultLockMinutes = 0;
  await securityWith({
    locking: false,
    sleeping: true,
    problem: "Windows refused its notifications",
  });
  expect(watchNote()!.dataset.computerWatch).toBe("sleep-only");
  expect(watchNote()!.textContent).toContain(
    "Windows refused its notifications",
  );

  target
    .querySelector<HTMLButtonElement>("[data-computer-watch-idle]")!
    .click();
  await settle();
  flushSync();
  expect(
    shell
      .called("preferences_save")
      .map(
        (call) =>
          (call.args as { preferences: Preferences }).preferences
            .vaultLockMinutes,
      ),
  ).toEqual([15]);
  expect(target.querySelector("[data-computer-watch-idle]")).toBeNull();
  expect(watchNote()!.textContent).toContain("15");
});

test("nothing is said while the computer is watched, and a change is followed (#355)", async () => {
  preferences.current.vaultLockWithComputer = true;
  await securityWith({ locking: true, sleeping: true, problem: null });
  expect(watchNote()).toBeNull();

  await shell.emit("computer-watch-changed", {
    locking: false,
    sleeping: false,
    problem: "no system bus",
  });
  await settle();
  flushSync();
  expect(watchNote()!.dataset.computerWatch).toBe("none");

  // Turned off, the option needs nothing heard.
  target
    .querySelector<HTMLInputElement>("[name=vault-lock-with-computer]")!
    .click();
  await settle();
  flushSync();
  expect(watchNote()).toBeNull();
});

test("a change that comes before the first answer is not undone by it (#355)", async () => {
  preferences.current.vaultLockWithComputer = true;
  const first = pending<unknown>();
  await securityWith(undefined);
  unmount(shown!);
  shown = null;
  shell.answer("computer_watch_status", () => first.promise);
  shown = mount(VaultSection, { target });
  await settle();
  await shell.emit("computer-watch-changed", {
    locking: false,
    sleeping: false,
    problem: "no system bus",
  });
  await settle();
  first.resolve({ locking: true, sleeping: true, problem: null });
  await settle();
  flushSync();
  expect(watchNote()!.dataset.computerWatch).toBe("none");
});

test("a change heard before the first answer is newer than it", async () => {
  const first = pending<VaultStatus>();
  shell.answer("vault_status", () => first.promise);
  shell.answer("vault_keychain", () => true);
  shown = mount(VaultSection, { target });
  await settle();
  await shell.emit("vault-changed", "locked");
  await settle();
  const said = target.textContent;
  first.resolve("unlocked");
  await settle();
  expect(target.textContent).toBe(said);
});
