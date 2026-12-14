// Stored logins that wait for the user's yes (#343): a card lists them by
// profile, says what changed for each, and one yes per profile sends them
// (only what it listed); "Not now" sends nothing. Nothing waiting shows
// nothing.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import LoginsWaitingNotice from "./LoginsWaitingNotice.svelte";
import { addressChangeText, type AddressChange } from "./credentials";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  shell = fakeShell();
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

const fresh: AddressChange = {
  host: "core/evil.yaml",
  name: "evil",
  profile: "prod",
  was: null,
  now: { address: "203.0.113.9", port: 22 },
  sendsSecret: true,
  jumpHost: false,
  way: "ssh",
};

const otherProfile: AddressChange = {
  host: "lab/r1.yaml",
  name: "r1",
  profile: "prod",
  was: { address: "10.0.0.1", port: 22 },
  now: { address: "10.0.0.1", port: 22 },
  sendsSecret: true,
  jumpHost: false,
  way: "ssh",
  profileChanged: true,
  wasProfile: "lab",
};

const toTelnet: AddressChange = {
  host: "lab/sw1.yaml",
  name: "sw1",
  profile: "lab",
  was: { address: "10.0.0.7", port: 22 },
  now: { address: "10.0.0.7", port: 23 },
  sendsSecret: true,
  jumpHost: false,
  way: "telnet",
  wasWay: "ssh",
};

const card = () => target.querySelector("[data-logins-waiting]");

async function show(waiting: AddressChange[]) {
  let now = waiting;
  shell.answer("logins_waiting", () => now);
  shell.answer("logins_accept", (args) => {
    const accepted = args.changes as AddressChange[];
    now = now.filter(
      (change) => !accepted.some((yes) => yes.host === change.host),
    );
    return now;
  });
  shown = mount(LoginsWaitingNotice, {
    target,
    props: { root: "C:\\work\\lab", revision: 1 },
  });
  flushSync();
  await settle();
}

/** Unfolds the card's lists. */
function review() {
  target
    .querySelector<HTMLButtonElement>('[data-logins-waiting-action="review"]')!
    .click();
  flushSync();
}

test("nothing waiting shows nothing", async () => {
  await show([]);
  expect(card()).toBeNull();
});

test("the waiting logins are listed by profile, each saying what changed", async () => {
  await show([fresh, otherProfile, toTelnet]);
  // Folded, the card is one line.
  expect(card()?.textContent).toContain("3 stored logins wait for your yes");
  expect(target.querySelector("[data-logins-waiting-profile]")).toBeNull();
  review();
  const prod = target.querySelector('[data-logins-waiting-profile="prod"]')!;
  expect(prod.textContent).toContain("2 hosts");
  expect(
    prod
      .querySelector('[data-logins-waiting-change="core/evil.yaml"]')
      ?.textContent?.trim(),
  ).toBe(
    "evil at 203.0.113.9 is new on this computer: the login of the profile prod has not gone to it from here before",
  );
  expect(
    prod
      .querySelector('[data-logins-waiting-change="lab/r1.yaml"]')
      ?.textContent?.trim(),
  ).toBe(
    "r1 at 10.0.0.1 logged in with the profile lab and would now be sent the login of the profile prod",
  );
  expect(
    target
      .querySelector('[data-logins-waiting-change="lab/sw1.yaml"]')
      ?.textContent?.trim(),
  ).toBe(
    "sw1 was over SSH at 10.0.0.7 port 22 and is now over telnet at 10.0.0.7 port 23",
  );
});

test("one yes sends what its profile listed, and only that", async () => {
  await show([fresh, otherProfile, toTelnet]);
  review();
  target
    .querySelector<HTMLButtonElement>('[data-logins-waiting-accept="prod"]')!
    .click();
  await settle();
  const sent = shell.called("logins_accept");
  expect(sent).toHaveLength(1);
  expect((sent[0].args.changes as AddressChange[]).map((c) => c.host)).toEqual([
    "core/evil.yaml",
    "lab/r1.yaml",
  ]);
  // What is left folds back to one line.
  expect(card()?.textContent).toContain("1 stored login waits for your yes");
  review();
  expect(
    target.querySelector('[data-logins-waiting-profile="prod"]'),
  ).toBeNull();
  expect(
    target.querySelector('[data-logins-waiting-profile="lab"]'),
  ).not.toBeNull();
});

test("Not now sends nothing", async () => {
  await show([fresh, otherProfile]);
  target
    .querySelector<HTMLButtonElement>('[data-logins-waiting-action="dismiss"]')!
    .click();
  flushSync();
  expect(card()).toBeNull();
  expect(shell.called("logins_accept")).toHaveLength(0);
});

test("TLS turned off and an unrecorded profile read as the core says them", () => {
  expect(
    addressChangeText({
      ...toTelnet,
      wasWay: null,
      was: { address: "10.0.0.7", port: 2992, tls: true },
      now: { address: "10.0.0.7", port: 2992 },
    }),
  ).toBe(
    "sw1 was 10.0.0.7 port 2992 over TLS and is now 10.0.0.7 port 2992 in clear",
  );
  expect(addressChangeText({ ...otherProfile, wasProfile: null })).toBe(
    "r1 at 10.0.0.1 would now be sent the login of the profile prod, and the profile it logged in with before was not recorded on this computer",
  );
  expect(
    addressChangeText({
      ...otherProfile,
      now: { address: "10.0.0.9", port: 22 },
    }),
  ).toBe(
    "r1 was 10.0.0.1 and is now 10.0.0.9; it logged in with the profile lab and would now be sent the login of the profile prod",
  );
});
