// The shared connections to jump hosts as the window shows them (#125): the
// status line's count, the question before they are closed, the setting,
// and "Log in now" of a job's pre-flight. What is shared and what a close
// ends is the core's (`tests/shared_jumps.rs`, `shared_jumps_jobs.rs`).

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import ConfirmCloseJumps from "./ConfirmCloseJumps.svelte";
import JobTab from "./JobTab.svelte";
import PreferencesView from "./PreferencesView.svelte";
import StatusLine from "./StatusLine.svelte";
import { addDraft } from "./jobTabs.svelte";
import type { ShownPlan } from "./jobs";
import {
  askToCloseJumps,
  type JobRoute,
  type JumpLoginMessage,
  type SharedJump,
} from "./jumps.svelte";
import { preferences } from "./preferences.svelte";
import {
  fakeShell,
  pastCardHold,
  pending,
  settle,
  type FakeShell,
} from "../test/shell";
import type { Channel } from "@tauri-apps/api/core";
import { rootAt } from "../test/workspace";

const BASTION: SharedJump = {
  id: 3,
  jumpHost: "bastion",
  user: "admin",
  since: new Date(2026, 11, 22, 14, 5).getTime(),
  sessions: 2,
  jobs: 1,
  closing: false,
};

let shell: FakeShell;
let shown: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
});

afterEach(async () => {
  for (const each of shown) await unmount(each);
  shown = [];
});

const find = <T extends HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);
const text = (selector: string) =>
  find(selector)?.textContent?.replace(/\s+/g, " ").trim();
const place = () =>
  document.body.appendChild(document.createElement("div")) as HTMLElement;

describe("the shared connections", () => {
  test("the status line counts them, and closing them asks first, saying what ends", async () => {
    let list = [BASTION];
    shell.answer("shared_jumps_list", () => list);
    shell.answer("shared_jumps_in_use", () => ({
      connections: 1,
      sessions: 2,
      jobs: 1,
    }));
    shell.answer("shared_jumps_close", () => {
      list = [];
      return { connections: 1, sessions: 2, jobs: 1 };
    });
    let done = 0;
    shown = [
      mount(StatusLine, {
        target: place(),
        props: { vault: null, session: null },
      }),
      mount(ConfirmCloseJumps, {
        target: place(),
        props: { ondone: () => done++ },
      }),
    ];
    await settle();
    const item = () => find<HTMLButtonElement>("[data-status-shared-jumps]");
    expect(item()?.textContent?.trim()).toBe("1 shared connection");
    expect(item()?.title).toContain("bastion as admin, logged in at");

    // Cancel, which has the keys, closes nothing.
    item()!.click();
    await settle();
    expect(document.activeElement).toBe(find("[data-close-jumps=cancel]"));
    const question = text("[data-confirm-close-jumps]");
    expect(question).toContain("Close 1 shared connection?");
    expect(question).toContain("2 tabs and tunnels go over it");
    expect(question).toContain("1 running job uses it");
    expect(question).toContain("fail");
    find("[data-close-jumps=cancel]")!.click();
    await settle();
    expect(find("[data-confirm-close-jumps]")).toBeNull();
    expect(shell.called("shared_jumps_close")).toHaveLength(0);
    expect(done).toBe(1);

    item()!.click();
    await settle();
    find("[data-close-jumps=close]")!.click();
    await settle();
    expect(shell.called("shared_jumps_close")).toHaveLength(1);
    expect(find("[data-confirm-close-jumps]")).toBeNull();
    // The core says so: the count goes.
    await shell.emit("shared-jumps-changed", null);
    await settle();
    expect(item()).toBeNull();
  });

  test("with none open, the question says so and offers no close", async () => {
    shell.answer("shared_jumps_list", () => []);
    shell.answer("shared_jumps_in_use", () => ({
      connections: 0,
      sessions: 0,
      jobs: 0,
    }));
    shown = [
      mount(ConfirmCloseJumps, { target: place(), props: { ondone() {} } }),
    ];
    await askToCloseJumps();
    await settle();
    expect(text("#close-jumps-title")).toBe(
      "No connection to a jump host is shared now",
    );
    expect(find("[data-close-jumps=close]")).toBeNull();
  });

  test("Preferences sets how long they are kept, or never shares", async () => {
    shell.answer("preferences_save", (args) => args.preferences);
    shown = [mount(PreferencesView, { target: place() })];
    await settle();
    const select = find<HTMLSelectElement>("[name=preference-shared-jumps]")!;
    expect(select.value).toBe("5");
    const choose = async (value: string) => {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await settle();
      const { shareJumpHosts, jumpHostGraceMinutes } = preferences.current;
      return { shareJumpHosts, jumpHostGraceMinutes };
    };
    expect(await choose("0")).toEqual({
      shareJumpHosts: true,
      jumpHostGraceMinutes: 0,
    });
    // Not sharing leaves the time as it was.
    expect(await choose("never")).toEqual({
      shareJumpHosts: false,
      jumpHostGraceMinutes: 0,
    });
    expect(await choose("30")).toEqual({
      shareJumpHosts: true,
      jumpHostGraceMinutes: 30,
    });
    expect(shell.called("preferences_save")).toHaveLength(3);
  });
});

describe("a job behind a jump host that asks", () => {
  const route = (changes: Partial<JobRoute>): JobRoute => ({
    jumpHosts: ["outer", "bastion"],
    open: null,
    hosts: 0,
    skipped: 2,
    canLogIn: true,
    ...changes,
  });
  const host = (id: string) => ({
    id: `${id}.yaml`,
    name: id,
    address: "192.0.2.1",
    environment: null,
    platform: "cisco_ios",
  });
  const plan = (id: number, open: boolean, changes: Partial<JobRoute> = {}) =>
    ({
      id,
      digest: `digest-${id}`,
      step: { kind: "snippet", name: "Show", answers: {}, carryOn: false },
      hosts: open ? [host("r1"), host("r2")] : [],
      skipped: open
        ? []
        : ["r1", "r2"].map((name) => ({
            id: `${name}.yaml`,
            name,
            reason: { kind: "jumpHostLogin" },
            message: "its jump host bastion has to be logged in to",
          })),
      production: [],
      missingVariables: [],
      defaultParallel: 10,
      settings: {},
      unapprovedPlatforms: [],
      routes: [
        open
          ? route({ open: BASTION, hosts: 2, skipped: 0, canLogIn: false })
          : route(changes),
      ],
    }) as unknown as ShownPlan;

  function openTab(planned: ShownPlan) {
    const subject = addDraft({
      workspace: rootAt("/ws"),
      kind: "snippet",
      target: { kind: "folder", path: "" },
      label: "lab",
      planned,
    });
    const tab = mount(JobTab, {
      target: place(),
      props: { subject, onclose: () => {} },
    });
    shown.push(tab);
    return tab;
  }

  /** What the login under way says to the page. */
  let say: (message: JumpLoginMessage) => Promise<void>;
  beforeEach(() => {
    shell.answer("job_jumps_log_in", (args) => {
      const channel = args.onEvent as Channel<JumpLoginMessage>;
      say = async (message) => {
        channel.onmessage(message);
        await settle();
      };
      return 9;
    });
  });

  const logIn = () => find<HTMLButtonElement>("[data-job-jump-login=bastion]");
  const start = () => find<HTMLButtonElement>("[data-job=start]")!;

  test("Log in now asks its questions in the tab, then its hosts count", async () => {
    shell.answer("job_plan", () => plan(2, true));
    openTab(plan(1, false));
    await settle();
    expect(text("[data-job-route=bastion]")).toContain(
      "2 hosts are left out: the login to the jump host bastion (through outer) asks something",
    );
    expect(start().disabled).toBe(true);
    logIn()!.click();
    await settle();
    expect(shell.called("job_jumps_log_in")[0].args).toMatchObject({
      plan: 1,
      route: 0,
    });
    expect(logIn()!.disabled).toBe(true);

    await say({
      kind: "hostKey",
      question: {
        id: 1,
        host: "192.0.2.9",
        port: 22,
        key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
        stored: [],
      } as never,
    });
    await pastCardHold();
    find("[data-decision=trustOnce]")!.click();
    await settle();
    expect(shell.called("job_jumps_decide_host_key")[0].args).toEqual({
      login: 9,
      question: 1,
      decision: "trustOnce",
    });
    expect(find("[data-host-key]")).toBeNull();

    await say({
      kind: "prompt",
      prompt: {
        id: 2,
        name: "",
        instructions: "",
        questions: [{ text: "Code:", echo: false }],
        device: { host: "192.0.2.9", jumpHost: "bastion" },
      },
    });
    const field = find<HTMLInputElement>("[name=answer-0]")!;
    field.value = "123456";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    find("[data-login-send]")!.click();
    await settle();
    expect(shell.called("job_jumps_answer")[0].args).toEqual({
      login: 9,
      question: 2,
      answers: ["123456"],
    });
    expect(find("[data-login-prompt]")).toBeNull();

    // Logged in: planned again, over the connection that is there now.
    await say({ kind: "loggedIn" });
    expect(shell.called("job_plan")).toHaveLength(1);
    expect(find("[data-job-jump-logging-in]")).toBeNull();
    expect(text("[data-route-open]")).toContain("2 hosts of this job go over");
    expect(start().disabled).toBe(false);
  });

  test("a login that fails says why, and giving it up says nothing", async () => {
    openTab(plan(1, false));
    await settle();
    logIn()!.click();
    await settle();
    await say({ kind: "failed", reason: "wrong password", cancelled: false });
    expect(text("[data-job-jump-failure]")).toBe(
      "Could not log in to bastion: wrong password",
    );
    // Again: the reason before goes, and Cancel ends it in the core.
    logIn()!.click();
    await settle();
    expect(find("[data-job-jump-failure]")).toBeNull();
    find("[data-job-jump-cancel]")!.click();
    await settle();
    expect(shell.called("job_jumps_cancel").map((call) => call.args)).toEqual([
      { login: 9 },
    ]);
    await say({ kind: "failed", reason: "given up", cancelled: true });
    expect(find("[data-job-jump-failure]")).toBeNull();
    expect(logIn()!.disabled).toBe(false);
    expect(shell.called("job_plan")).toHaveLength(0);
  });

  test("a jump host with a security key: what the login waits for shows until it is touched", async () => {
    shell.answer("job_plan", () => plan(2, true));
    openTab(plan(1, false));
    await settle();
    expect(text("[data-job-route=bastion]")).toContain("needs a touch");
    logIn()!.click();
    await settle();
    const line = () => text("[data-job-jump-logging-in] p");
    expect(line()).toBe("Logging in to bastion\u2026");
    await say({
      kind: "waiting",
      text: "touch the security key of id_sk for bastion",
    });
    expect(line()).toBe(
      "Logging in to bastion\u2026 Touch the security key of id_sk for bastion.",
    );
    expect(find("[data-job-jump-failure]")).toBeNull();
    // Touched: the login goes on, and can still ask for a code.
    await say({ kind: "waiting", text: null });
    expect(line()).toBe("Logging in to bastion\u2026");
    await say({ kind: "loggedIn" });
    expect(shell.called("job_plan")).toHaveLength(1);
    expect(start().disabled).toBe(false);
  });

  test("a touch not given says so, and nothing goes on waiting", async () => {
    openTab(plan(1, false));
    await settle();
    logIn()!.click();
    await settle();
    await say({ kind: "waiting", text: "touch the security key" });
    await say({ kind: "failed", reason: "not touched", cancelled: false });
    expect(find("[data-job-jump-logging-in]")).toBeNull();
    expect(text("[data-job-jump-failure]")).toBe(
      "Could not log in to bastion: not touched",
    );
    // The next login does not begin with the last one's wait.
    logIn()!.click();
    await settle();
    expect(text("[data-job-jump-logging-in] p")).toBe(
      "Logging in to bastion\u2026",
    );
  });

  test("a login that opens during another planning plans once more after it", async () => {
    const first = pending<ShownPlan>();
    const answers = [first.promise, plan(3, true)];
    shell.answer("job_plan", () => answers.shift());
    openTab(plan(1, false));
    await settle();
    logIn()!.click();
    await settle();
    const quiet = find<HTMLInputElement>("[name=job-quiet-timeout]")!;
    quiet.value = "60";
    quiet.dispatchEvent(new Event("input", { bubbles: true }));
    quiet.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    await say({ kind: "loggedIn" });
    first.resolve(plan(2, false));
    await settle();
    expect(shell.called("job_plan")).toHaveLength(2);
    expect(find("[data-route-open]")).not.toBeNull();
  });

  test("closing the tab ends the login, even one whose number is not known yet", async () => {
    const number = pending<number>();
    shell.answer("job_jumps_log_in", () => number.promise);
    const tab = openTab(plan(1, false));
    await settle();
    logIn()!.click();
    await settle();
    shown = [];
    await unmount(tab);
    number.resolve(12);
    await settle();
    expect(shell.called("job_jumps_cancel").map((call) => call.args)).toEqual([
      { login: 12 },
    ]);
  });

  test("a jump host with a stored login can be logged in to as well: it may ask for a code", async () => {
    const planned = plan(1, true);
    planned.routes = [route({ hosts: 2, skipped: 0 })];
    openTab(planned);
    await settle();
    expect(text("[data-job-route=bastion]")).toContain(
      "2 hosts go through the jump host bastion (through outer): the job logs in to it with its stored login",
    );
    expect(logIn()!.disabled).toBe(false);
    expect(start().disabled).toBe(false);
  });

  test("with sharing off there is no login to offer", async () => {
    openTab(plan(1, false, { canLogIn: false }));
    await settle();
    expect(logIn()).toBeNull();
    expect(text("[data-job-route=bastion]")).toContain("not shared now");
  });
});
