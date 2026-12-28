// Stored logins that wait for the user's yes (#343): a card lists them by
// profile, says what changed for each, and one yes per profile, offered
// once its list is open, sends that list as it was opened (never a login
// that came after); "Not now" sends nothing. Nothing waiting shows nothing.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import LoginsWaitingNotice from "./LoginsWaitingNotice.svelte";
import { addressChangeText, type AddressChange } from "./credentials";
import { profiles } from "./profiles.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";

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

/** What the stand-in shell answers as waiting now. */
let now: AddressChange[] = [];

async function show(waiting: AddressChange[]) {
  now = waiting;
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
    props: { root: rootAt("C:\\work\\lab"), revision: 1 },
  });
  flushSync();
  await settle();
}

/** Opens the list of the profile `profile`, as a click on it does. */
function openGroup(profile: string) {
  const details = target.querySelector<HTMLDetailsElement>(
    `[data-logins-waiting-profile="${profile}"] details`,
  )!;
  details.open = true;
  details.dispatchEvent(new Event("toggle"));
  flushSync();
}

const acceptButton = (profile: string) =>
  target.querySelector<HTMLButtonElement>(
    `[data-logins-waiting-accept="${profile}"]`,
  )!;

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
  // Offered once the list is open.
  expect(acceptButton("prod").disabled).toBe(true);
  openGroup("prod");
  expect(acceptButton("prod").disabled).toBe(false);
  acceptButton("prod").click();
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

test("a yes sends the list as it was opened, not a login that came after", async () => {
  await show([fresh]);
  review();
  openGroup("prod");
  // A pull adds another host for the same profile while the list is open.
  now = [fresh, otherProfile];
  profiles.view = { ...profiles.view };
  flushSync();
  await settle();
  expect(card()?.textContent).toContain("2 stored logins wait for your yes");
  const prod = target.querySelector('[data-logins-waiting-profile="prod"]')!;
  expect(
    prod.querySelector('[data-logins-waiting-change="lab/r1.yaml"]'),
  ).toBeNull();
  expect(acceptButton("prod").textContent).toContain("Send it to 1 host");
  acceptButton("prod").click();
  await settle();
  const sent = shell.called("logins_accept");
  expect((sent[0].args.changes as AddressChange[]).map((c) => c.host)).toEqual([
    "core/evil.yaml",
  ]);
  expect(card()?.textContent).toContain("1 stored login waits for your yes");
});

test("a proxy login is grouped apart, and profiles by name whatever the case", async () => {
  const proxy: AddressChange = {
    ...fresh,
    host: "prod",
    name: "prod",
    was: { address: "proxy.example", port: 1080 },
    now: { address: "proxy2.example", port: 1080 },
    way: "proxy",
  };
  await show([fresh, { ...otherProfile, profile: "PROD" }, proxy]);
  review();
  const groups = [
    ...target.querySelectorAll("[data-logins-waiting-profile] summary"),
  ].map((summary) => summary.textContent?.replace(/\s+/g, " ").trim());
  expect(groups).toEqual([
    "The profile prod, 2 hosts",
    "The proxy login prod, 1 host",
  ]);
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

test("a host edited outside since this computer first saw it reads as the core says it", () => {
  const sighted = { ...otherProfile, wasSighted: true };
  expect(
    addressChangeText({
      ...sighted,
      now: { address: "203.0.113.9", port: 22 },
    }),
  ).toBe(
    "r1 was 10.0.0.1 when this computer first saw it and is now 203.0.113.9; it named the profile lab then and would now be sent the login of the profile prod",
  );
  expect(addressChangeText({ ...sighted, wasProfile: null })).toBe(
    "r1 at 10.0.0.1 named no profile when this computer first saw it and would now be sent the login of the profile prod",
  );
});

test("the jump hosts of a telnet login are said when they differ", () => {
  const at = (jumps: string[] | undefined) => ({
    address: "10.0.0.1",
    port: 23,
    jumps,
  });
  const text = (was: string[] | undefined, now: string[] | undefined) =>
    addressChangeText({
      ...toTelnet,
      name: "r1",
      wasWay: null,
      was: at(was),
      now: at(now),
    });
  expect(text([], ["10.0.0.9"])).toBe(
    "r1 was 10.0.0.1 port 23 directly and is now 10.0.0.1 port 23 through the jump host 10.0.0.9",
  );
  expect(text(["10.0.0.9", "10.0.0.8"], [])).toBe(
    "r1 was 10.0.0.1 port 23 through the jump hosts 10.0.0.9, 10.0.0.8 and is now 10.0.0.1 port 23 directly",
  );
  expect(text(undefined, ["10.0.0.9"])).toBe("");
});

test("a host that moved with no question asked says why it asks now", () => {
  expect(
    addressChangeText({
      ...otherProfile,
      profileChanged: false,
      firstSecret: true,
    }),
  ).toBe(
    "r1 at 10.0.0.1 was not confirmed when it moved there, as its login sent no secret then, and would now be sent one of the profile prod",
  );
});
