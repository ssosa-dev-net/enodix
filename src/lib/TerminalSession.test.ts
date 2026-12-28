// A terminal tab (`TerminalSession.svelte`) as the user drives it, mounted
// on the page with the real xterm.js; the shell on the other side of the
// IPC is `src/test/shell.ts`. Two things the core cannot check live here:
// every paste goes through the one paste path, asked first where the core
// says, and the terminal's input is not lost while the session opens.

import { flushSync, mount, unmount } from "svelte";
import { SvelteMap } from "svelte/reactivity";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import ConfirmQuit from "./ConfirmQuit.svelte";
import SnippetVariables from "./SnippetVariables.svelte";
import TerminalSession from "./TerminalSession.svelte";
import { groupView } from "./groupState.svelte";
import { markRawKey } from "./keyBindings";
import { askForKeys } from "./keys";
import type { HandedOn } from "./groupPaste";
import { preferences } from "./preferences.svelte";
import { testRun } from "./smokeRun";
import type { PasteSafety } from "./workspace";
import plans from "../test/paste-plans.json";
import {
  fakeShell,
  opened,
  pastCardHold,
  pending,
  sentText,
  sessionEvents,
  settle,
  type FakeShell,
  type SessionChannels,
} from "../test/shell";
import { CARD_HOLD_MS } from "./cardHold.svelte";
import { rootAt } from "../test/workspace";

const PLANS = plans as {
  text: string;
  key: boolean;
  environment: PasteSafety["environment"];
  encoding: string;
  plan: { lines: string[]; confirm: boolean; shown: string; controls: boolean };
}[];

const ID = 7;
const SAFE: PasteSafety = {
  environment: null,
  lineDelayMs: 0,
  waitPromptSecs: 0,
  encoding: "utf-8",
};
const PRODUCTION: PasteSafety = {
  environment: "production",
  lineDelayMs: 0,
  waitPromptSecs: 0,
  encoding: "utf-8",
};

let shell: FakeShell;
let component: ReturnType<typeof mount> | null = null;
/** How many pastes the fake core planned: each gets its own token. */
let planned = 0;
/** What the clipboard holds, as the webview reads it. */
let clipboard: string;

beforeEach(() => {
  // The screen is read as the smoke test reads it, from the page's handle.
  testRun.smoke = true;
  shell = fakeShell();
  // The core takes the yes for a plan it still has (#116).
  shell.answer("paste_approve", () => true);
  // The core's plan, from `src/test/paste-plans.json`: the Rust test
  // `paste_plan_fixtures` fails when that file is not what the core plans,
  // so this fake cannot drift from the rule. A text it does not have is an
  // error: add it to the cases of that test.
  shell.answer("paste_plan", (args) => {
    const text = args.text as string;
    const safety = args.safety as PasteSafety;
    // A mapped key's plan (#374, #375) is its own case: the core plans the
    // text as the key's (the tests' keymap maps every key asked to it).
    const key = args.key !== undefined && args.key !== null;
    const found = PLANS.find(
      (each) =>
        each.text === text &&
        each.key === key &&
        each.environment === safety.environment &&
        each.encoding === safety.encoding,
    );
    if (!found)
      throw new Error(
        `no planned paste for ${JSON.stringify(text)} on ${safety.environment}: add it to paste_plan_fixtures.rs`,
      );
    planned += 1;
    return {
      ...found.plan,
      lineDelayMs: safety.lineDelayMs,
      waitPromptSecs: safety.waitPromptSecs,
      token: `token-${planned}`,
    };
  });
  clipboard = "";
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      readText: async () => clipboard,
      writeText: async () => {},
    },
  });
});

afterEach(() => {
  if (component) unmount(component);
  component = null;
  preferences.current.rightClickPaste = false;
  preferences.current.bell = "mark";
  groupView.overview = null;
});

/** Exported by the component, as the window calls them. */
interface Terminal {
  sendText(text: string): boolean;
  sessionId(): number | null;
  actions(): {
    id: string;
    shortcut?: string;
    checked?: boolean;
    title?: string;
    run(): void;
  }[];
  typeKeys(chunks: string[]): boolean;
  pasteKeys(text: string, key?: string): boolean;
  pasteLines(
    lines: string[],
    lineDelayMs: number,
    token: string,
    group?: boolean,
    mappedKey?: boolean,
  ): Promise<void>;
  sendBreakKey(): boolean;
  moveRefusal(): string | null;
  handOver(): Promise<{ id: number; snapshot: string } | null>;
}

/**
 * A terminal tab opening a session: the shell's answer to `session_open`
 * waits for `answerOpen` (or `refuseOpen`), as a slow login does; the
 * session's channels are there before it, as in the app.
 */
async function openTab(
  props: {
    groupSize?: number | null;
    ongrouppaste?: (
      text: string,
      key?: string,
    ) => Promise<HandedOn | null> | void;
    safety?: PasteSafety;
    shown?: boolean;
    focused?: boolean;
    onbell?: () => void;
    onactivity?: () => void;
    nextKeyArmed?: boolean;
    transport?: string;
    onrecorded?: (steps: unknown) => void;
    /** The record says local echo is on (#357). */
    localEcho?: boolean;
    /** The record's break sequence (#136). */
    breakSequence?: string;
    onpasswordlogin?: (reason: string) => void;
    /** It is one of several opened in one go, at that time (#488). */
    together?: number;
    /** Where it is on the page. */
    target?: HTMLElement;
  } = {},
) {
  const answer = () => {
    const made = opened(ID);
    return {
      ...made,
      transport: props.transport ?? "ssh",
      record: {
        ...made.record,
        localEcho: props.localEcho,
        breakSequence: props.breakSequence,
      },
    };
  };
  const open = pending<unknown>();
  let channels: SessionChannels | null = null;
  shell.answer("session_open", (args) => {
    channels = args as unknown as SessionChannels;
    return open.promise;
  });
  const target =
    props.target ?? document.body.appendChild(document.createElement("div"));
  const visibility = new SvelteMap([
    ["shown", props.shown ?? true],
    ["focused", props.focused ?? true],
  ]);
  component = mount(TerminalSession, {
    target,
    props: {
      source: {
        kind: "target",
        target: {
          kind: "host",
          workspace: rootAt("/ws"),
          id: "edge-1",
          credentials: null,
        },
        name: "edge-1",
        title: "admin@edge-1",
        together: props.together,
      },
      tab: 1,
      workspace: rootAt("/ws"),
      groupSize: props.groupSize ?? null,
      ongrouppaste: props.ongrouppaste ?? (() => {}),
      onpasswordlogin: props.onpasswordlogin,
      title: "admin@edge-1",
      address: null,
      jumpHost: null,
      role: null,
      safety: props.safety ?? SAFE,
      name: "edge-1",
      get shown() {
        return visibility.get("shown")!;
      },
      get focused() {
        return visibility.get("focused")!;
      },
      onbell: props.onbell,
      onactivity: props.onactivity,
      get nextKeyArmed() {
        return props.nextKeyArmed ?? false;
      },
      ondismiss: () => {},
      onrecorded: props.onrecorded,
    },
  });
  flushSync();
  await settle();
  if (!channels) throw new Error("the tab did not open its session");
  const events = sessionEvents(channels);
  const textarea = target.querySelector("textarea")!;
  return {
    events,
    show() {
      visibility.set("shown", true);
      flushSync();
    },
    /** Another pane becomes the active one. */
    deactivate() {
      visibility.set("focused", false);
      flushSync();
    },
    /** Its pane becomes the active one. */
    activate() {
      visibility.set("focused", true);
      flushSync();
    },
    terminal: component as unknown as Terminal,
    textarea,
    async answerOpen() {
      open.resolve(answer());
      await settle();
    },
    async refuseOpen(reason: string) {
      open.reject(reason);
      await settle();
    },
    /** The session opened and logged in. */
    async connect() {
      open.resolve(answer());
      await settle();
      events.connected();
      await settle();
    },
    /** What the device sends, once the terminal has parsed it. */
    async output(text: string) {
      events.output(text);
      await settle();
    },
    press(init: KeyboardEventInit) {
      textarea.dispatchEvent(
        new KeyboardEvent("keydown", {
          bubbles: true,
          cancelable: true,
          ...init,
        }),
      );
    },
  };
}

/** Each input the session was sent, in order: by `session_write` (before
 * it connected) or `session_input` (with its origin). */
function sent() {
  return shell.calls
    .filter(
      (call) =>
        call.command === "session_write" || call.command === "session_input",
    )
    .map((call) => ({
      id: call.args.id,
      text: sentText(call),
      origin: call.command === "session_write" ? "write" : call.args.origin,
    }));
}

const pasted = () => sent().filter((each) => each.origin === "pasted");
/** How the shell answers a line (#353). */
const SENT = { kind: "sent" };
const STOPPED = { kind: "stopped" };
const answerOf = (sent: boolean) => (sent ? SENT : STOPPED);
const question = () => document.querySelector("[data-paste-confirm]");

async function answerQuestion(button: "send" | "cancel") {
  document
    .querySelector<HTMLButtonElement>(`[data-paste="${button}"]`)!
    .click();
  await settle();
}

describe("input before the session's open is answered", () => {
  test("the terminal's reply to early output is sent once it is", async () => {
    const tab = await openTab();
    // A local shell's ConPTY asks for the cursor position first, and the
    // output reaches the page before `session_open` answers (0.8.0's
    // local shell that stayed empty).
    await tab.output("\x1b[6n");
    expect(sent()).toEqual([]);

    await tab.answerOpen();
    expect(sent()).toEqual([{ id: ID, text: "\x1b[1;1R", origin: "write" }]);
  });

  test("early output is kept and acknowledged once the session is known", async () => {
    const tab = await openTab();
    await tab.output("Microsoft Windows\r\n");
    await tab.output("\x1b[6n");
    expect(shell.called("session_acknowledge")).toEqual([]);

    await tab.answerOpen();
    const acknowledged = shell
      .called("session_acknowledge")
      .map((call) => call.args);
    expect(acknowledged).toEqual([{ id: ID, consumer: 1, bytes: 23 }]);
    // The reply shows the output was parsed in order: the cursor stood
    // on the second line.
    expect(sent()).toEqual([{ id: ID, text: "\x1b[2;1R", origin: "write" }]);
  });

  test("several inputs before it go in the order they were made", async () => {
    const tab = await openTab();
    await tab.output("\x1b[6n");
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await tab.output("\x1b[c");
    await tab.answerOpen();
    expect(sent().map((each) => each.text)).toEqual([
      "\x1b[1;1R",
      "\r",
      "\x1b[?1;2c",
    ]);
  });

  test("an open refused sends none of it", async () => {
    const tab = await openTab();
    await tab.output("\x1b[6n");
    await tab.refuseOpen("connection refused");
    expect(sent()).toEqual([]);
  });

  test("once connected, input goes with its origin", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b[6n");
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    expect(sent()).toEqual([
      { id: ID, text: "\x1b[1;1R", origin: "reply" },
      { id: ID, text: "\r", origin: "typed" },
    ]);
  });
});

/** Every way the user starts a paste of the clipboard into the terminal. */
const CLIPBOARD_PASTES: {
  name: string;
  start: (tab: Awaited<ReturnType<typeof openTab>>) => void;
}[] = [
  {
    name: "Ctrl+V",
    start: (tab) => tab.press({ key: "v", code: "KeyV", ctrlKey: true }),
  },
  {
    name: "Ctrl+Shift+V",
    start: (tab) =>
      tab.press({ key: "V", code: "KeyV", ctrlKey: true, shiftKey: true }),
  },
  {
    name: "Ctrl+V on Dvorak (the key where QWERTY has the period)",
    start: (tab) => tab.press({ key: "v", code: "Period", ctrlKey: true }),
  },
  {
    name: "Ctrl+V on a Russian layout (м)",
    start: (tab) => tab.press({ key: "м", code: "KeyV", ctrlKey: true }),
  },
  {
    name: "Shift+Insert",
    start: (tab) =>
      tab.press({ key: "Insert", code: "Insert", shiftKey: true }),
  },
  {
    name: "a right click, when it pastes",
    start: (tab) => {
      preferences.current.rightClickPaste = true;
      tab.textarea.dispatchEvent(
        new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          button: 2,
        }),
      );
    },
  },
  {
    name: "the browser's own paste (its context menu)",
    start: (tab) => {
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", {
        value: {
          getData: (type: string) => (type === "text/plain" ? clipboard : ""),
        },
      });
      tab.textarea.dispatchEvent(event);
    },
  },
];

const TWO_LINES = "show version\nshow clock\n";
// One line with its line break runs the moment it is pasted (#113).
const RELOAD = "reload\n";
// An escape sequence the card must show, not hide (#114).
const HIDDEN = "show version\x1b[2K\x08\x08\x08";

describe("every paste goes through the paste path", () => {
  for (const { name, start } of CLIPBOARD_PASTES) {
    test(`${name}: asked first, nothing sent before the answer`, async () => {
      const tab = await openTab();
      await tab.connect();
      clipboard = TWO_LINES;
      start(tab);
      await settle();
      expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
        { id: ID, text: TWO_LINES, safety: SAFE },
      ]);
      expect(question()).not.toBeNull();
      expect(pasted()).toEqual([]);

      await answerQuestion("send");
      expect(question()).toBeNull();
      expect(pasted().map((each) => each.text)).toEqual([
        "show version\r",
        "show clock\r",
      ]);
      // One paste, one id: the core takes all of it or none.
      const ids = shell.called("session_input").map((call) => call.args.paste);
      expect(new Set(ids).size).toBe(1);
      expect(ids[0]).not.toBeNull();
      // Every line with the plan's token, approved by the yes (#116).
      const token = shell.called("session_input")[0].args.token;
      expect(token).toMatch(/^token-/);
      expect(
        shell
          .called("session_input")
          .every((call) => call.args.token === token),
      ).toBe(true);
      expect(shell.called("paste_approve").map((call) => call.args)).toEqual([
        { token },
      ]);
    });
  }

  for (const { name, start } of CLIPBOARD_PASTES) {
    test(`${name}: one line with its line break asks on production`, async () => {
      const tab = await openTab({ safety: PRODUCTION });
      await tab.connect();
      clipboard = RELOAD;
      start(tab);
      await settle();
      expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
        { id: ID, text: RELOAD, safety: PRODUCTION },
      ]);
      expect(question()?.getAttribute("data-paste-confirm")).toBe("production");
      expect(pasted()).toEqual([]);
      await answerQuestion("cancel");
      expect(pasted()).toEqual([]);
      // The core forgets the plan: its token is good for nothing (#116).
      expect(shell.called("paste_forget")).toHaveLength(1);
      expect(shell.called("paste_approve")).toEqual([]);
    });

    test(`${name}: control characters are shown as marks, and asked about`, async () => {
      const tab = await openTab();
      await tab.connect();
      clipboard = HIDDEN;
      start(tab);
      await settle();
      expect(question()).not.toBeNull();
      expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
        "show version^[[2K^H^H^H",
      );
      expect(document.querySelector("[data-paste-controls]")).not.toBeNull();
      // Named above the text, from the core's plan (#255).
      expect(
        document.querySelector("[data-paste-control-line='1']")?.textContent,
      ).toContain("Line 1: ^[ (U+001B), ^H (U+0008)");
      expect(pasted()).toEqual([]);
    });
  }

  test("a snippet with text and a line break asks on production", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    expect(tab.terminal.sendText(RELOAD)).toBe(true);
    await settle();
    expect(question()).not.toBeNull();
    expect(pasted()).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual(["reload\r"]);
  });

  test("a line that takes a device down is named in the one question, Cancel focused (#120)", async () => {
    // Not production: the guard asks by the preference (on by default).
    const tab = await openTab();
    await tab.connect();
    expect(tab.terminal.sendText("conf t\nreload\n")).toBe(true);
    await settle();
    expect(question()).not.toBeNull();
    const guarded = document.querySelector("[data-guarded]");
    expect(guarded?.getAttribute("data-guarded")).toBe("1");
    const line = document.querySelector("[data-guarded-line='2']");
    expect(line?.textContent).toContain("reload");
    expect(line?.textContent).toContain("rel[oad]");
    expect(document.activeElement?.getAttribute("data-paste")).toBe("cancel");
    expect(pasted()).toEqual([]);
    await answerQuestion("send");
    // One yes for both reasons: one approval, every line sent.
    expect(shell.called("paste_approve")).toHaveLength(1);
    expect(pasted().map((each) => each.text)).toEqual(["conf t\r", "reload\r"]);
  });

  test("a paste with no such line names none", async () => {
    const tab = await openTab();
    await tab.connect();
    expect(tab.terminal.sendText("conf t\nend\n")).toBe(true);
    await settle();
    expect(question()).not.toBeNull();
    expect(document.querySelector("[data-guarded]")).toBeNull();
    expect(document.activeElement?.getAttribute("data-paste")).toBe("send");
  });

  test("a snippet with control characters shows them as marks", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(HIDDEN);
    await settle();
    expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
      "show version^[[2K^H^H^H",
    );
    expect(pasted()).toEqual([]);
  });

  test("a snippet sent to the tab (by click, palette or key) is asked first too", async () => {
    // The Snippets view, the palette and a snippet's key all end in the
    // tab's `sendText` (App's `sendSnippet`).
    const tab = await openTab();
    await tab.connect();
    expect(tab.terminal.sendText("conf t\nend\n")).toBe(true);
    await settle();
    expect(shell.called("paste_plan")).toHaveLength(1);
    expect(question()).not.toBeNull();
    expect(pasted()).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual(["conf t\r", "end\r"]);
  });

  test("answered Cancel, nothing is sent", async () => {
    const tab = await openTab();
    await tab.connect();
    clipboard = TWO_LINES;
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    await answerQuestion("cancel");
    expect(question()).toBeNull();
    expect(pasted()).toEqual([]);
  });

  test("a session that closes while asked gets nothing", async () => {
    const tab = await openTab();
    await tab.connect();
    clipboard = TWO_LINES;
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    tab.events.closed();
    await settle();
    expect(question()).toBeNull();
    expect(pasted()).toEqual([]);
  });

  test("a line with no line break goes straight out, even on production", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    clipboard = "show version";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(question()).toBeNull();
    expect(pasted().map((each) => each.text)).toEqual(["show version"]);
  });

  test("a paste the core cannot plan is not sent", async () => {
    const tab = await openTab();
    await tab.connect();
    shell.answer("paste_plan", () => {
      throw "the preferences cannot be read";
    });
    clipboard = TWO_LINES;
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(question()).toBeNull();
    expect(pasted()).toEqual([]);
  });

  test("Dvorak's Ctrl+K, where QWERTY has V, does not paste", async () => {
    const tab = await openTab();
    await tab.connect();
    clipboard = TWO_LINES;
    tab.press({ key: "k", code: "KeyV", ctrlKey: true, keyCode: 75 });
    await settle();
    expect(shell.called("paste_plan")).toEqual([]);
    // It reached the device as the control character it is.
    expect(sent()).toEqual([{ id: ID, text: "\x0b", origin: "typed" }]);
  });

  test("in the multi-send group a paste is the group's, not sent here", async () => {
    const groupPastes: string[] = [];
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: (text) => void groupPastes.push(text),
    });
    await tab.connect();
    clipboard = TWO_LINES;
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(groupPastes).toEqual([TWO_LINES]);
    expect(shell.called("paste_plan")).toEqual([]);
    expect(pasted()).toEqual([]);
  });

  test("a snippet begun outside the group stays the tab's", async () => {
    const groupPastes: string[] = [];
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: (text) => void groupPastes.push(text),
    });
    await tab.connect();
    tab.terminal.sendText("show run\n");
    await settle();
    expect(groupPastes).toEqual([]);
    expect(pasted().map((each) => each.text)).toEqual(["show run\r"]);
  });
});

describe("what a connecting session waits for (#413)", () => {
  const status = () => document.querySelector<HTMLElement>("[role=status]")!;

  test("the status line says it until the session goes on", async () => {
    const tab = await openTab({ transport: "local" });
    await tab.answerOpen();
    expect(status().textContent).toBe("Connecting…");
    expect(status().dataset.sessionWaiting).toBeUndefined();

    tab.events.waiting("asking ssh which algorithms it supports");
    await settle();
    expect(status().textContent).toBe(
      "Connecting: asking ssh which algorithms it supports…",
    );
    expect(status().dataset.sessionWaiting).toBe(
      "asking ssh which algorithms it supports",
    );

    // The wait over, it says only that it connects (a host-key question
    // or a login may follow before it is connected).
    tab.events.waiting(null);
    await settle();
    expect(status().textContent).toBe("Connecting…");
    expect(status().dataset.sessionWaiting).toBeUndefined();

    tab.events.connected();
    await settle();
    expect(status().textContent).toBe("Connected");
    expect(status().dataset.sessionWaiting).toBeUndefined();
  });
});

describe("a login with a security key's file (#124)", () => {
  test("the status line says to touch the key", async () => {
    const tab = await openTab();
    await tab.answerOpen();
    tab.events.waiting("touch your security key (id_ed25519_sk) for 10.0.0.7");
    await settle();
    expect(document.querySelector("[role=status]")!.textContent).toBe(
      "Connecting: touch your security key (id_ed25519_sk) for 10.0.0.7…",
    );
  });

  test("a key that did not sign offers a password, in words that fit it", async () => {
    const asked: string[] = [];
    const tab = await openTab({
      onpasswordlogin: (reason) => void asked.push(reason),
    });
    await tab.answerOpen();
    const reason =
      "cannot use the security key file C:/keys/id_ed25519_sk: the request was cancelled";
    tab.events.closed(reason, true);
    await settle();
    const card = document.querySelector<HTMLElement>(
      "[data-password-fallback]",
    )!;
    expect(card.querySelector("h2")!.textContent).toBe(
      "Could not log in with the key",
    );
    expect(card.textContent).toContain(`${reason}.`);
    expect(card.textContent).not.toContain("SSH agent");
    card.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
    expect(asked).toEqual([reason]);
  });
});

describe("the backup on login's question (#89)", () => {
  const question = {
    id: 7,
    name: "edge-1",
    commands: ["enable", "terminal length 0", "show running-config"],
    enableSecretOf: "lab",
    platform: {
      definition: {
        name: "mine",
        otherNames: [],
        prompt: "[>#]",
        disablePaging: "terminal length 0",
        privilegeCommand: "enable",
        privilegePrompt: "(?i)password:\\s*$",
        showConfig: "show running-config",
        ignoredLines: null,
        errorPatterns: null,
        pagerPattern: null,
        quietTimeout: null,
        commandTimeout: null,
        checksumCommand: null,
        checksumAlgorithm: null,
        fileFolder: null,
        guardedCommands: null,
      },
      source: "workspace",
      digest: "ab".repeat(32),
    },
    platformApproved: false,
  };
  const marker = () =>
    document.querySelector<HTMLElement>("[data-login-backup]");
  const bar = () => document.querySelector("[data-login-backup-question]");

  test("it names what it would send and the definition, and the answer goes to the shell", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.events.backup({ kind: "asking", question });
    await settle();

    expect(marker()?.dataset.loginBackup).toBe("asking");
    expect(marker()?.textContent?.trim()).toBe("Back up?");
    const commands = [
      ...document.querySelectorAll("[data-login-backup-command]"),
    ].map((command) => command.textContent);
    expect(commands).toEqual(question.commands);
    expect(bar()?.textContent).toContain("enable secret of lab");
    // Not approved: the whole definition is shown.
    expect(document.querySelector("[data-login-backup-unapproved]")).not.toBe(
      null,
    );
    expect(
      document
        .querySelector("[data-platform-review=mine] [data-platform-source]")
        ?.getAttribute("data-platform-source"),
    ).toBe("workspace");
    expect(bar()?.textContent).toContain("(?i)password:\\s*$");
    expect(shell.called("session_decide_login_backup")).toEqual([]);

    document
      .querySelector<HTMLButtonElement>("[data-login-backup-decision=always]")!
      .click();
    await settle();
    expect(
      shell.called("session_decide_login_backup").map((call) => call.args),
    ).toEqual([{ id: ID, question: 7, decision: "always" }]);

    tab.events.backup({ kind: "started" });
    await settle();
    expect(bar()).toBe(null);
    expect(marker()?.textContent?.trim()).toBe("Backing up");
  });

  test("the profile named for the enable secret is written out like the rest", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.events.backup({
      kind: "asking",
      question: { ...question, enableSecretOf: "la\u202Eb" },
    });
    await settle();
    expect(bar()?.textContent).toContain("enable secret of la\\u{202E}b");
    expect(bar()?.textContent).not.toContain("\u202E");
  });

  test("an answer that cannot be kept is said in a bar, and the backup still starts", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.events.backup({ kind: "asking", question });
    await settle();
    document
      .querySelector<HTMLButtonElement>("[data-login-backup-decision=always]")!
      .click();
    await settle();
    tab.events.backup({
      kind: "notKept",
      reason:
        "your answer could not be kept on this computer (approvals.json: denied), so the next connection asks again",
    });
    tab.events.backup({ kind: "started" });
    await settle();
    const notKept = () =>
      document.querySelector("[data-login-backup-not-kept]");
    expect(notKept()?.textContent).toContain("runs this once");
    expect(notKept()?.textContent).toContain("approvals.json: denied");
    expect(marker()?.textContent?.trim()).toBe("Backing up");
    document
      .querySelector<HTMLButtonElement>("[data-login-backup-not-kept-dismiss]")!
      .click();
    await settle();
    expect(notKept()).toBe(null);
  });

  test("Not now is sent as such and the header says it was not backed up", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.events.backup({
      kind: "asking",
      question: { ...question, platformApproved: true, enableSecretOf: null },
    });
    await settle();
    expect(document.querySelector("[data-login-backup-unapproved]")).toBe(null);
    expect(bar()?.textContent).not.toContain("enable secret");
    document
      .querySelector<HTMLButtonElement>("[data-login-backup-decision=notNow]")!
      .click();
    await settle();
    expect(
      shell.called("session_decide_login_backup").map((call) => call.args),
    ).toEqual([{ id: ID, question: 7, decision: "notNow" }]);
    tab.events.backup({ kind: "declined" });
    await settle();
    expect(bar()).toBe(null);
    expect(marker()?.textContent?.trim()).toBe("Not backed up");
  });
});

// Attacks found by the review of the paste question: what the card shows
// is what is sent, whatever the text holds.
describe("the card shows what is sent", () => {
  const plan = (lines: string[], shown: string, controls = true) => ({
    lines,
    confirm: true,
    lineDelayMs: 0,
    shown,
    controls,
    markerRemoved: true,
    unencodable: "",
    unencodableShown: "",
    guarded: [],
  });

  for (const { name, start } of CLIPBOARD_PASTES) {
    test(`${name}: the core's text is drawn as text and its lines are sent`, async () => {
      const shown = '<img src=x onerror="window.__xss=1">^[[201~?';
      shell.answer("paste_plan", () => plan(["ok\n", "reload\n"], shown));
      const tab = await openTab({ safety: PRODUCTION });
      await tab.connect();
      clipboard = "ok\x1b[201~\nreload\n";
      start(tab);
      await settle();
      const card = question()!;
      expect(card.querySelector("img")).toBeNull();
      expect(card.querySelector("[data-paste-text]")!.textContent).toBe(shown);
      expect(card.querySelector("[data-paste-controls]")).not.toBeNull();
      expect(pasted()).toEqual([]);
      await answerQuestion("send");
      expect(pasted().map((each) => each.text)).toEqual(["ok\r", "reload\r"]);
    });

    test(`${name}: a carriage return inside the text is drawn as a mark`, async () => {
      const tab = await openTab();
      await tab.connect();
      clipboard = "show ver\rreload";
      start(tab);
      await settle();
      expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
        "show ver^M\nreload",
      );
      expect(document.querySelector("[data-paste-controls]")).not.toBeNull();
      expect(pasted()).toEqual([]);
    });

    test(`${name}: a bidirectional control is drawn as a mark`, async () => {
      const tab = await openTab();
      await tab.connect();
      clipboard = "show ver\u202esion";
      start(tab);
      await settle();
      expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
        "show ver\\u{202e}sion",
      );
      expect(pasted()).toEqual([]);
    });
  }

  test("bracketed paste on: each line is bracketed once, no marker inside", async () => {
    shell.answer("paste_plan", () => plan(["ok\n", "reload\n"], "x"));
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    await tab.output("\x1b[?2004h");
    clipboard = "ok\x1b[201~\nreload\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual([
      "\x1b[200~ok\r\x1b[201~",
      "\x1b[200~reload\r\x1b[201~",
    ]);
  });

  test("a plan the core refuses sends nothing", async () => {
    shell.answer("paste_plan", () => {
      throw new Error("no plan");
    });
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    clipboard = "reload\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(pasted()).toEqual([]);
  });

  test("Cancel on a single production line sends nothing and has the focus", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    clipboard = "reload\r";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(question()).not.toBeNull();
    expect(document.activeElement?.getAttribute("data-paste")).toBe("cancel");
    // The trailing carriage return is marked too.
    expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
      "reload^M\n",
    );
    await answerQuestion("cancel");
    expect(pasted()).toEqual([]);
  });

  test("in the multi-send group the tab plans nothing itself", async () => {
    const groupPastes: string[] = [];
    const tab = await openTab({
      safety: PRODUCTION,
      groupSize: 2,
      ongrouppaste: (text) => void groupPastes.push(text),
    });
    await tab.connect();
    clipboard = "reload\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(groupPastes).toEqual(["reload\n"]);
    expect(shell.called("paste_plan")).toEqual([]);
    expect(pasted()).toEqual([]);
  });
});

describe("text the system enters into the terminal (#187)", () => {
  /** As an input method, dictation or clipboard history delivers it. */
  const enter = (data: string) =>
    document.querySelector("textarea")?.dispatchEvent(
      new InputEvent("input", {
        bubbles: true,
        cancelable: true,
        data,
        inputType: "insertText",
      }),
    );

  test("several lines are a paste: planned, asked about, never sent as typed", async () => {
    const tab = await openTab();
    await tab.connect();
    enter("show version\nshow clock\n");
    await settle();
    expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
      { id: ID, text: "show version\nshow clock\n", safety: SAFE },
    ]);
    expect(question()).not.toBeNull();
    expect(
      shell
        .called("session_input")
        .filter((call) => call.args.origin === "typed"),
    ).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual([
      "show version\r",
      "show clock\r",
    ]);
  });

  test("a composed word with no line break types as before", async () => {
    const tab = await openTab();
    await tab.connect();
    enter("café");
    await settle();
    expect(shell.called("paste_plan")).toEqual([]);
    // And it was sent, as typed.
    expect(
      sent()
        .filter((each) => each.origin === "typed")
        .map((each) => each.text),
    ).toEqual(["café"]);
  });
});

// The review of #215: entered text through every route the browser has.
describe("entered text, as the review tried it (#187)", () => {
  const area = () => document.querySelector("textarea")!;
  const enter = (data: string, inputType = "insertText") =>
    area().dispatchEvent(
      new InputEvent("input", {
        bubbles: true,
        cancelable: true,
        data,
        inputType,
      }),
    );
  const typed = () =>
    sent()
      .filter((each) => each.origin === "typed")
      .map((each) => each.text);
  const compose = async (update: string, end: string) => {
    const box = area();
    box.dispatchEvent(new CompositionEvent("compositionstart", { data: "" }));
    box.value = update;
    box.dispatchEvent(
      new CompositionEvent("compositionupdate", { data: update }),
    );
    box.value = end;
    box.dispatchEvent(new CompositionEvent("compositionend", { data: end }));
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
  };

  test("a word, an emoji and an accented letter are typed with no plan", async () => {
    const tab = await openTab();
    await tab.connect();
    enter("café");
    enter("😀");
    enter("é");
    await settle();
    expect(shell.called("paste_plan")).toEqual([]);
    expect(typed()).toEqual(["café", "😀", "é"]);
  });

  test("an IME composition commits as typed with no plan", async () => {
    const tab = await openTab();
    await tab.connect();
    await compose("にほんご", "日本語");
    expect(shell.called("paste_plan")).toEqual([]);
    expect(typed()).toEqual(["日本語"]);
  });

  test("a dead key sequence is typed", async () => {
    const tab = await openTab();
    await tab.connect();
    await compose("´", "é");
    expect(shell.called("paste_plan")).toEqual([]);
    expect(typed()).toEqual(["é"]);
  });

  test("a composition that commits several lines is a paste, asked about", async () => {
    const tab = await openTab();
    await tab.connect();
    await compose("x", "show version\nshow clock\n");
    expect(shell.called("paste_plan").map((call) => call.args.text)).toEqual([
      "show version\nshow clock\n",
    ]);
    expect(question()).not.toBeNull();
    expect(typed()).toEqual([]);
  });

  test("a line break only at the very end is a paste, not typed", async () => {
    const tab = await openTab();
    await tab.connect();
    enter("show run\n");
    await settle();
    expect(shell.called("paste_plan")).toHaveLength(1);
    expect(typed()).toEqual([]);
  });
});

// Ctrl+Shift+6 is Cisco's escape (Ctrl-^): xterm.js sends nothing for it
// (#99), so the terminal sends the byte itself, as typed input.
describe("Ctrl+Shift+6 sends the Ctrl-^ byte", () => {
  const presses: { name: string; init: KeyboardEventInit }[] = [
    {
      name: "Ctrl+6",
      init: { key: "6", code: "Digit6", ctrlKey: true, keyCode: 54 },
    },
    {
      name: "Ctrl+Shift+6 (a layout that prints ^)",
      init: {
        key: "^",
        code: "Digit6",
        ctrlKey: true,
        shiftKey: true,
        keyCode: 54,
      },
    },
    {
      name: "Ctrl+Shift+6 (a layout that prints another character)",
      init: {
        key: "&",
        code: "Digit6",
        ctrlKey: true,
        shiftKey: true,
        keyCode: 54,
      },
    },
    {
      name: "Ctrl and the key that prints ^ (not the 6 key)",
      init: { key: "^", code: "Backquote", ctrlKey: true, keyCode: 220 },
    },
  ];
  for (const { name, init } of presses) {
    test(`${name}: one byte, as typed`, async () => {
      const tab = await openTab();
      await tab.connect();
      tab.press(init);
      expect(sent()).toEqual([{ id: ID, text: "\x1e", origin: "typed" }]);
    });
  }

  test("a held key sends one byte", async () => {
    const tab = await openTab();
    await tab.connect();
    const init = {
      key: "^",
      code: "Digit6",
      ctrlKey: true,
      shiftKey: true,
    };
    tab.press(init);
    tab.press({ ...init, repeat: true });
    tab.press({ ...init, repeat: true });
    expect(sent().map((each) => each.text)).toEqual(["\x1e"]);
  });

  test("Alt or the Windows key with it is not this key", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.press({
      key: "^",
      code: "Digit6",
      ctrlKey: true,
      shiftKey: true,
      altKey: true,
    });
    tab.press({
      key: "^",
      code: "Digit6",
      ctrlKey: true,
      shiftKey: true,
      metaKey: true,
    });
    expect(sent().map((each) => each.text)).not.toContain("\x1e");
  });

  test("before the session is open the byte waits and goes in order", async () => {
    const tab = await openTab();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    tab.press({
      key: "^",
      code: "Digit6",
      ctrlKey: true,
      shiftKey: true,
    });
    await tab.answerOpen();
    expect(sent().map((each) => each.text)).toEqual(["a", "\x1e"]);
  });
});

// The keypad, once the device turned application keypad mode on (#109):
// xterm.js sends plain characters, so the terminal sends xterm's keypad
// sequences itself, as typed input; the core gives each session's
// terminal type its own bytes.
describe("the keypad in application keypad mode", () => {
  const numpad5 = { key: "5", code: "Numpad5", keyCode: 101 };

  test("sends the keypad's sequences, as typed, while the mode is on", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b=");
    tab.press(numpad5);
    tab.press({ key: "Enter", code: "NumpadEnter", keyCode: 13 });
    tab.press({ key: "+", code: "NumpadAdd", keyCode: 107 });
    await settle();
    expect(sent()).toEqual([
      { id: ID, text: "\x1bOu", origin: "typed" },
      { id: ID, text: "\x1bOM", origin: "typed" },
      { id: ID, text: "\x1bOk", origin: "typed" },
    ]);
  });

  test("a held key repeats", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b=");
    tab.press(numpad5);
    tab.press({ ...numpad5, repeat: true });
    await settle();
    expect(sent().map((each) => each.text)).toEqual(["\x1bOu", "\x1bOu"]);
  });

  test("is xterm.js's own behaviour while the mode is off", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.press(numpad5);
    expect(sent().map((each) => each.text)).not.toContain("\x1bOu");
    await tab.output("\x1b=");
    await tab.output("\x1b>");
    tab.press({ key: "Enter", code: "NumpadEnter", keyCode: 13 });
    expect(sent().map((each) => each.text)).not.toContain("\x1bOM");
  });

  test("the navigation keys of the keypad (NumLock off) are left to xterm.js", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b=");
    tab.press({ key: "Home", code: "Numpad7", keyCode: 36 });
    expect(sent().map((each) => each.text)).toEqual(["\x1b[H"]);
  });
});

// Small faults of terminal input (#112).
describe("terminal input faults", () => {
  const screen = (tab: Awaited<ReturnType<typeof openTab>>) => {
    void tab;
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          buffer: {
            active: {
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
    const lines: string[] = [];
    for (let i = 0; i < xterm.buffer.active.length; i++)
      lines.push(xterm.buffer.active.getLine(i)!.translateToString(true));
    return lines.join("\n");
  };

  test.for([true, false])(
    "the page has the smoke test's handles only in a test run (%s)",
    async (smoke) => {
      testRun.smoke = smoke;
      await openTab();
      const terminal = document.querySelector(".terminal")!;
      for (const handle of ["xterm", "highlights", "input"])
        expect(handle in terminal, handle).toBe(smoke);
    },
  );

  test("Alt+click does not move the device's cursor", async () => {
    await openTab();
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: { options: { altClickMovesCursor: boolean } };
      }
    ).xterm;
    // xterm.js would send arrow keys to the device for an Alt+click.
    expect(xterm.options.altClickMovesCursor).toBe(false);
  });

  const LATIN1: PasteSafety = {
    environment: null,
    lineDelayMs: 0,
    waitPromptSecs: 0,
    encoding: "iso-8859-1",
  };

  test("a paste the host's encoding cannot hold is refused, naming the characters", async () => {
    const tab = await openTab({ safety: LATIN1 });
    await tab.connect();
    clipboard = "description café € 日\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(pasted()).toEqual([]);
    expect(question()).toBeNull();
    const shown = screen(tab);
    expect(shown).toContain("Paste not sent");
    expect(shown).toContain("€ (U+20AC) 日 (U+65E5)");
    expect(shown).not.toContain("é");
  });

  test("the refused characters are named by code, and the note starts a line", async () => {
    const CP437: PasteSafety = { ...LATIN1, encoding: "cp437" };
    const tab = await openTab({ safety: CP437 });
    await tab.connect();
    await tab.output("router# ");
    // A zero-width space, a right-to-left override and a C1 control that
    // xterm.js would take as OSC: none may be drawn or written.
    clipboard = "x​‮\u009dy\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(pasted()).toEqual([]);
    const text = screen(tab);
    const note = text.split("\n").find((line) => line.includes("Paste not"));
    // On a line of its own, from the left edge (the screen is 80 columns,
    // so the end of the note wraps).
    expect(note).toMatch(
      /^Paste not sent: the host's encoding cannot hold U\+200B U\+202E U\+009D;/,
    );
    expect(text).toContain("router#");
    expect(text).not.toMatch(/[​‮\u009d]/);
  });

  test("a paste the encoding can hold is sent as before", async () => {
    const tab = await openTab({ safety: LATIN1 });
    await tab.connect();
    clipboard = "show run\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(pasted().length).toBeGreaterThan(0);
  });

  test("a paste into a closed session says it was not sent", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.events.closed();
    await settle();
    clipboard = "show run\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(pasted()).toEqual([]);
    expect(screen(tab)).toContain("Paste not sent: the session is closed");
  });

  test("a paste asked about when the session closes says it was not sent", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    clipboard = "reload\n";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();
    expect(question()).not.toBeNull();
    await tab.events.closed();
    await settle();
    expect(question()).toBeNull();
    expect(pasted()).toEqual([]);
    expect(screen(tab)).toContain("Paste not sent: the session closed");
  });
});

// #220: what the user types reaches the device in order, whenever the shell
// happens to be quick or slow with a call. The stand-in shell takes longer
// over earlier calls (the way concurrent requests can finish out of order),
// and records what it handled in the order it finished.
describe("input keeps its order", () => {
  const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

  /** Every input and write handled, in the order the shell finished. */
  function slowShell() {
    const handled: string[] = [];
    let calls = 0;
    const handle = (args: Record<string, unknown>) => {
      // Earlier calls are slower: 8 ms, 7 ms, ... 0 ms.
      const delay = Math.max(0, 8 - calls++);
      return wait(delay).then(() => {
        handled.push(sentText({ command: "session_input", args }));
      });
    };
    shell.answer("session_input", handle);
    shell.answer("session_write", handle);
    return handled;
  }

  const type = (tab: Awaited<ReturnType<typeof openTab>>, text: string) => {
    for (const char of text)
      tab.press({
        key: char,
        code: `Key${char.toUpperCase()}`,
        keyCode: char.toUpperCase().charCodeAt(0),
      });
  };

  test("keys typed while the session opens arrive in order", async () => {
    const handled = slowShell();
    const tab = await openTab();
    type(tab, "lines");
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await tab.answerOpen();
    await wait(150);
    expect(handled.join("")).toBe("lines\r");
  });

  test("keys typed once the session is connected arrive in order", async () => {
    const handled = slowShell();
    const tab = await openTab();
    await tab.connect();
    type(tab, "lines");
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await wait(150);
    expect(handled.join("")).toBe("lines\r");
  });

  test("replies and typed keys share one order", async () => {
    const handled = slowShell();
    const tab = await openTab();
    await tab.connect();
    type(tab, "ab");
    // The device asks for the cursor position: the terminal's reply goes
    // out between the keys typed before and after it.
    await tab.output("\x1b[6n");
    type(tab, "cd");
    await wait(150);
    expect(handled.join("")).toBe("ab\x1b[1;1Rcd");
  });
});

describe("queued input and what would end its connection", () => {
  const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
  // A text the stand-in shell has a plan for: two lines.
  const LINES = "show version\nshow clock\n";

  /** A shell that takes 150 ms for each input, so a paste with no line
   * delay is still queued when the test looks. */
  function slowShell() {
    const handled: string[] = [];
    shell.answer("session_input", (args) =>
      wait(150).then(() => {
        handled.push(sentText({ command: "session_input", args }));
      }),
    );
    return handled;
  }

  // A paste waits for each line's answer before the next (#353): while
  // its lines are being sent the paste is in flight, and a move is
  // refused; once it is over, nothing of it is queued.
  test("a move is refused while a paste is being sent, and goes once it is over", async () => {
    const handled = slowShell();
    shell.answer("session_release", () => 0);
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(LINES);
    await settle();
    await answerQuestion("send");
    expect(handled.length).toBeLessThan(2);
    expect(tab.terminal.moveRefusal()).toBe(
      "Not while a paste is still being sent",
    );
    expect(await tab.terminal.handOver()).toBeNull();
    expect(shell.called("session_release")).toEqual([]);
    await wait(600);
    expect(handled).toHaveLength(2);
    expect(await tab.terminal.handOver()).not.toBeNull();
    expect(shell.called("session_release")).toHaveLength(1);
  });

  test("a move waits for the typed input still queued", async () => {
    const handled = slowShell();
    shell.answer("session_release", () => 0);
    const tab = await openTab();
    await tab.connect();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    tab.press({ key: "b", code: "KeyB", keyCode: 66 });
    await settle();
    const docking = tab.terminal.handOver();
    await settle();
    expect(shell.called("session_release")).toEqual([]);
    await docking;
    // The release was after the last key, so nothing queued is left here.
    const order = shell.calls.map((call) => call.command);
    expect(order.lastIndexOf("session_input")).toBeLessThan(
      order.indexOf("session_release"),
    );
    expect(handled).toEqual(["a", "b"]);
  });

  test("a pasted line queued behind typed input keeps its token and its place", async () => {
    slowShell();
    const tab = await openTab();
    await tab.connect();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    tab.terminal.sendText(LINES);
    await settle();
    await answerQuestion("send");
    await wait(700);
    // Typed once the paste is over (a key during it would stop it).
    tab.press({ key: "b", code: "KeyB", keyCode: 66 });
    await wait(300);
    const inputs = shell.called("session_input").map((call) => call.args);
    expect(inputs.map((args) => args.origin)).toEqual([
      "typed",
      "pasted",
      "pasted",
      "typed",
    ]);
    const tokens = inputs.filter((args) => args.origin === "pasted");
    expect(tokens).toHaveLength(2);
    // The plan's token goes with each queued line, the same for both.
    expect(typeof tokens[0].token).toBe("string");
    expect(tokens[0].token).toBe(tokens[1].token);
    expect(inputs[0].token).toBeNull();
  });

  test("a second press while a move waits is ignored, and the wait is shown", async () => {
    slowShell();
    shell.answer("session_release", () => 0);
    const tab = await openTab();
    await tab.connect();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    await settle();
    const first = tab.terminal.handOver();
    await settle();
    expect(tab.terminal.moveRefusal()).toBe(
      "Already moving once its input is sent",
    );
    expect(document.querySelector(".status")?.textContent).toContain(
      "moving once its input is sent",
    );
    // The second press gives nothing, nor does it release the session.
    expect(await tab.terminal.handOver()).toBeNull();
    expect(await first).not.toBeNull();
    expect(shell.called("session_release")).toHaveLength(1);
    expect(document.querySelector(".status")?.textContent).not.toContain(
      "moving",
    );
  });

  /** A shell that never answers an input: the queue never drains. */
  async function stuckTab() {
    // (Answered at the end of the test: a queue is kept per session id.)
    shell.answer(
      "session_input",
      () => new Promise<void>((resolve) => unstick.push(resolve)),
    );
    shell.answer("session_release", () => 0);
    const tab = await openTab();
    await tab.connect();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    await settle();
    return tab;
  }
  const unstick: (() => void)[] = [];
  afterEach(async () => {
    // A call answered starts the next: answer those too.
    for (let round = 0; round < 5; round++) {
      unstick.splice(0).forEach((resolve) => resolve());
      await settle();
    }
  });
  const ended = () =>
    document.querySelector("[data-move-ended]")?.textContent ?? "";

  test("a move whose input does not drain ends with its reason", async () => {
    const tab = await stuckTab();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const moving = tab.terminal.handOver();
      await vi.advanceTimersByTimeAsync(10_000);
      expect(await moving).toBeNull();
    } finally {
      vi.useRealTimers();
    }
    await settle();
    expect(ended()).toContain("not sent within 10 seconds");
    expect(shell.called("session_release")).toEqual([]);
    // Free to try again.
    expect(tab.terminal.moveRefusal()).toBeNull();
  });

  test("a move ends with its reason when the session closes first", async () => {
    const tab = await stuckTab();
    const moving = tab.terminal.handOver();
    await settle();
    tab.events.closed();
    expect(await moving).toBeNull();
    await settle();
    expect(ended()).toContain("session closed");
    expect(shell.called("session_release")).toEqual([]);
  });

  test("closing a tab waits for the line queued before it, and sends no more of the paste", async () => {
    const handled = slowShell();
    shell.answer("session_discard", () => {});
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(LINES);
    await settle();
    await answerQuestion("send");
    unmount(component!);
    component = null;
    await wait(60);
    expect(shell.called("session_discard")).toEqual([]);
    await wait(600);
    // The line on its way went; the paste ended with the tab (#353).
    expect(handled).toEqual(["show version\r"]);
    expect(shell.called("session_discard")).toHaveLength(1);
    const order = shell.calls.map((call) => call.command);
    expect(order.lastIndexOf("session_input")).toBeLessThan(
      order.indexOf("session_discard"),
    );
  });

  test("a reconnect never sends the old connection's queued lines to the new one", async () => {
    slowShell();
    shell.answer("session_reconnect", () => ({ consumer: 2, note: null }));
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(LINES);
    await settle();
    await answerQuestion("send");
    tab.events.closed();
    // The line on its way is answered, and the paste ends there.
    await wait(200);
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await wait(600);
    const order = shell.calls.map((call) => call.command);
    const at = order.indexOf("session_reconnect");
    expect(at).toBeGreaterThan(-1);
    expect(order.slice(at)).not.toContain("session_input");
    // The lines that were not sent are said, not lost silently.
    expect(document.body.textContent).toContain(
      "Lines from 2 on were not sent.",
    );
    // Some of the lines were sent before it: not all.
    expect(
      order.slice(0, at).filter((c) => c === "session_input").length,
    ).toBeLessThan(2);
  });
});

describe("the login's questions are answered by their id (#98)", () => {
  test("the host-key decision and the login answers name the question they answer", async () => {
    const tab = await openTab();
    await tab.answerOpen();

    tab.events.hostKey({
      id: 7,
      host: "192.0.2.1",
      port: 22,
      key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
      stored: [],
      certificate: null,
    });
    await pastCardHold();
    document
      .querySelector<HTMLButtonElement>('[data-decision="trustOnce"]')!
      .click();
    await settle();
    expect(
      shell.called("session_decide_host_key").map((call) => call.args),
    ).toEqual([{ id: ID, question: 7, decision: "trustOnce" }]);
    // Answered: the card is gone, so a second click has nothing to press.
    expect(document.querySelector("[data-host-key]")).toBeNull();

    tab.events.prompt({
      id: 8,
      name: "",
      instructions: "",
      questions: [{ text: "Verification code: ", echo: true }],
    });
    await settle();
    const form = document.querySelector<HTMLFormElement>(
      "[data-login-prompt]",
    )!;
    const input = form.querySelector("input")!;
    input.value = "123456";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    form.requestSubmit();
    await settle();
    expect(shell.called("session_answer").map((call) => call.args)).toEqual([
      { id: ID, question: 8, answers: ["123456"] },
    ]);
  });

  describe("which come by themselves leave the keyboard where it is used (#653)", () => {
    const PASSWORD = {
      id: 9,
      name: "",
      instructions: "",
      questions: [{ text: "Password: ", echo: false }],
    };
    const field = () =>
      document.querySelector<HTMLInputElement>("[data-login-prompt] input")!;
    const pane = (tab: string) => {
      const slot = document.body.appendChild(document.createElement("div"));
      slot.className = "slot";
      slot.dataset.tab = tab;
      return slot;
    };
    afterEach(() => {
      document.body.innerHTML = "";
    });

    test("in another pane; the question has it once its own is active", async () => {
      const other = pane("2").appendChild(document.createElement("textarea"));
      const tab = await openTab({ target: pane("1"), focused: false });
      await tab.answerOpen();
      other.focus();

      tab.events.prompt(PASSWORD);
      await settle();
      expect(field()).not.toBeNull();
      expect(document.activeElement).toBe(other);

      askForKeys();
      tab.activate();
      await settle();
      expect(document.activeElement).toBe(field());
      field().form!.requestSubmit();
      await settle();
      expect(document.activeElement).toBe(tab.textarea);
    });

    test("in another tab's card, until its own pane is active", async () => {
      const tab = await openTab({ target: pane("1"), focused: false });
      await tab.answerOpen();
      const card = pane("2");
      card.innerHTML = "<div role=dialog><button>Trust and remember";
      const trust = card.querySelector("button")!;
      trust.focus();
      tab.events.prompt({
        ...PASSWORD,
        questions: [{ text: "Username: ", echo: true }, ...PASSWORD.questions],
      });
      await settle();
      expect(document.activeElement).toBe(trust);

      askForKeys();
      tab.activate();
      await settle();
      expect(document.activeElement).toBe(field());

      // Left at the password: that has it as the user comes back.
      const [, password] = field().form!.querySelectorAll("input");
      password.focus();
      trust.focus();
      tab.deactivate();
      askForKeys();
      tab.activate();
      await settle();
      expect(document.activeElement).toBe(password);

      // Answered, and back once more: the terminal's.
      field().form!.requestSubmit();
      trust.focus();
      tab.deactivate();
      askForKeys();
      tab.activate();
      await settle();
      expect(document.activeElement).toBe(tab.textarea);
    });

    test("a snippet's variables, left for another pane, have it again", async () => {
      const target = pane("1");
      const other = pane("2").appendChild(document.createElement("textarea"));
      const tab = await openTab({ target });
      await tab.connect();
      // The window draws them, over the terminal.
      const asked = mount(SnippetVariables, {
        target,
        props: {
          snippet: "vlan",
          target: "r1",
          names: ["id", "name"],
          onsend() {},
          oncancel() {},
        },
      });
      flushSync();
      const [id, called] =
        target.querySelectorAll<HTMLInputElement>("form input");
      expect(document.activeElement).toBe(id);
      const comeBack = () => {
        other.focus();
        tab.deactivate();
        askForKeys();
        tab.activate();
        return document.activeElement;
      };
      expect(comeBack()).toBe(id);
      called.focus();
      expect(comeBack()).toBe(called);

      // The device asks for a login under them (#656).
      tab.events.prompt(PASSWORD);
      await settle();
      expect(field()).not.toBeNull();
      expect(document.activeElement).toBe(called);
      expect(comeBack()).toBe(called);

      // Answered: the login's, and then the terminal's.
      await unmount(asked);
      expect(comeBack()).toBe(field());
      field().form!.requestSubmit();
      await settle();
      expect(comeBack()).toBe(tab.textarea);
    });

    test("in a dialog; the question has it once that is closed", async () => {
      const tab = await openTab({ target: pane("1") });
      await tab.answerOpen();
      tab.textarea.focus();
      const over = mount(ConfirmQuit, {
        target: document.body,
        props: {
          product: "app",
          live: 1,
          elsewhere: 0,
          onquit() {},
          oncancel() {},
        },
      });
      flushSync();
      const cancel = document.activeElement as HTMLElement;
      expect(cancel.dataset.quit).toBe("cancel");

      tab.events.prompt(PASSWORD);
      await settle();
      expect(document.activeElement).toBe(cancel);

      await unmount(over);
      await settle();
      expect(document.activeElement).toBe(field());
    });
  });

  test("a key's passphrase is asked hidden, with the tries and what to keep (#121)", async () => {
    const tab = await openTab();
    await tab.answerOpen();

    tab.events.prompt({
      id: 21,
      name: "Key passphrase",
      instructions:
        "Wrong passphrase. The private key id_ed25519 is encrypted. Try 2 of 3; Cancel stops.",
      questions: [
        { text: "Passphrase: ", echo: false },
        { text: "Keep: ", echo: true },
      ],
      passphrase: {
        keyFile: "id_ed25519",
        attempt: 2,
        attempts: 3,
        wrong: true,
      },
      device: null,
    });
    await settle();
    const form = document.querySelector<HTMLFormElement>(
      "[data-passphrase-prompt]",
    )!;
    expect(form.textContent).toContain("Try 2 of 3; Cancel stops.");
    // One field, hidden as typed; the second question is not shown.
    const fields = form.querySelectorAll<HTMLInputElement>(
      "input:not([type=checkbox])",
    );
    expect(fields).toHaveLength(1);
    expect(fields[0].type).toBe("password");
    fields[0].value = "open sesame";
    fields[0].dispatchEvent(new Event("input", { bubbles: true }));
    form.querySelector<HTMLInputElement>("[data-passphrase-save]")!.click();
    await settle();
    form.requestSubmit();
    await settle();

    expect(shell.called("session_answer").map((call) => call.args)).toEqual([
      { id: ID, question: 21, answers: ["open sesame", "profile"] },
    ]);
  });

  test("a passphrase is used once unless a box is ticked (#121)", async () => {
    const tab = await openTab();
    await tab.answerOpen();
    const ask = (id: number) =>
      tab.events.prompt({
        id,
        name: "Key passphrase",
        instructions: "",
        questions: [
          { text: "Passphrase: ", echo: false },
          { text: "Keep: ", echo: true },
        ],
        passphrase: { keyFile: "k", attempt: 1, attempts: 3, wrong: false },
        device: null,
      });
    const send = async (remember: boolean) => {
      const form = document.querySelector<HTMLFormElement>(
        "[data-login-prompt]",
      )!;
      const input = form.querySelector<HTMLInputElement>(
        "input:not([type=checkbox])",
      )!;
      input.value = "pw";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      if (remember) {
        form
          .querySelector<HTMLInputElement>("[data-passphrase-remember]")!
          .click();
      }
      await settle();
      form.requestSubmit();
      await settle();
    };
    ask(31);
    await settle();
    await send(false);
    ask(32);
    await settle();
    await send(true);

    expect(shell.called("session_answer").map((call) => call.args)).toEqual([
      { id: ID, question: 31, answers: ["pw", ""] },
      { id: ID, question: 32, answers: ["pw", "session"] },
    ]);
  });

  test("a wrong passphrase asks again with the boxes as they were (#121)", async () => {
    const tab = await openTab();
    await tab.answerOpen();
    const ask = (id: number, attempt: number) =>
      tab.events.prompt({
        id,
        name: "Key passphrase",
        instructions: "",
        questions: [
          { text: "Passphrase: ", echo: false },
          { text: "Keep: ", echo: true },
        ],
        passphrase: {
          keyFile: "retry-key",
          attempt,
          attempts: 3,
          wrong: attempt > 1,
        },
        device: null,
      });
    const form = () =>
      document.querySelector<HTMLFormElement>("[data-login-prompt]")!;
    ask(41, 1);
    await settle();
    const first = form();
    first.querySelector<HTMLInputElement>("[data-passphrase-save]")!.click();
    await settle();
    first.requestSubmit();
    await settle();

    ask(42, 2);
    await settle();
    const second = form();
    expect(
      second.querySelector<HTMLInputElement>("[data-passphrase-save]")!.checked,
    ).toBe(true);
    expect(
      second.querySelector<HTMLInputElement>("[data-passphrase-remember]")!
        .checked,
    ).toBe(true);
    second.requestSubmit();
    await settle();
    expect(
      shell.called("session_answer").map((call) => call.args.answers),
    ).toEqual([
      ["", "profile"],
      ["", "profile"],
    ]);
  });

  test("what a reconnect notes shows control characters, and never acts on them", async () => {
    shell.answer("session_reconnect", () => ({
      consumer: 2,
      note: "--- r1\u{1b}[2J is elsewhere now ---",
    }));
    const tab = await openTab();
    await tab.connect();
    tab.events.closed();
    await settle();
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await vi.waitFor(() => {
      const { active } = (
        document.querySelector(".terminal") as unknown as {
          xterm: {
            buffer: {
              active: {
                length: number;
                getLine(i: number): { translateToString(t: boolean): string };
              };
            };
          };
        }
      ).xterm.buffer;
      const lines = Array.from({ length: active.length }, (_, i) =>
        active.getLine(i)!.translateToString(true),
      );
      expect(lines.join("")).toContain("r1\\u{001B}[2J is elsewhere now");
    });
  });

  test("after a reconnect, the card sends the new connection's question id", async () => {
    let channels: SessionChannels | null = null;
    shell.answer("session_reconnect", (args) => {
      channels = args as unknown as SessionChannels;
      return { consumer: 2, note: null };
    });
    const tab = await openTab();
    await tab.answerOpen();
    const key = {
      host: "192.0.2.1",
      port: 22,
      key: { algorithm: "ssh-ed25519", fingerprint: "SHA256:abc" },
      stored: [],
      certificate: null,
    };
    tab.events.hostKey({ id: 7, ...key });
    await settle();
    tab.events.closed("the host key was not trusted");
    await settle();
    // The old connection's card is gone with it.
    expect(document.querySelector("[data-host-key]")).toBeNull();

    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await settle();
    if (!channels) throw new Error("the tab did not reconnect");
    sessionEvents(channels).hostKey({ id: 12, ...key });
    await pastCardHold();
    document
      .querySelector<HTMLButtonElement>('[data-decision="trustOnce"]')!
      .click();
    await settle();
    expect(
      shell.called("session_decide_host_key").map((call) => call.args),
    ).toEqual([{ id: ID, question: 12, decision: "trustOnce" }]);
  });
});

describe("the forwarding questions are answered by their id (#350)", () => {
  const remote = (id: number, forward: string, spec: string) => ({
    id,
    name: "r1",
    host: "192.0.2.1",
    port: 22,
    through: [],
    forward,
    spec,
    kind: "remote" as const,
    listenAddress: "127.0.0.1",
    listenPort: 8080,
    listenLoopback: true,
    toHost: "127.0.0.1",
    toAddresses: ["127.0.0.1"],
    toPort: 3000,
    toLoopback: true,
  });
  const button = (decision: string) =>
    document.querySelector<HTMLButtonElement>(`[data-decision="${decision}"]`);

  test("a double-click on one card's button never answers the card that follows it", async () => {
    const tab = await openTab();
    await tab.answerOpen();

    tab.events.agentForwarding({
      id: 30,
      name: "r1",
      host: "192.0.2.1",
      port: 22,
      through: [],
    });
    await pastCardHold();
    button("alwaysForward")!.click();
    await settle();
    expect(
      shell.called("session_decide_agent_forwarding").map((call) => call.args),
    ).toEqual([{ id: ID, question: 30, decision: "alwaysForward" }]);

    tab.events.remoteForward(remote(31, "web", "R 8080:127.0.0.1:3000"));
    await settle();
    // The double-click's second click, on the same place of the new card.
    button("alwaysOpen")?.click();
    await settle();
    expect(shell.called("session_decide_remote_forward")).toEqual([]);
    await pastCardHold();
    button("alwaysOpen")!.click();
    await settle();

    // The next forward's card at once, as the core asks: again a click
    // right away lands nowhere.
    tab.events.remoteForward(remote(32, "share", "R *:9445:192.0.2.10:445"));
    await settle();
    button("alwaysOpen")?.click();
    await settle();
    await pastCardHold();
    button("doNotOpen")!.click();
    await settle();
    expect(
      shell.called("session_decide_remote_forward").map((call) => call.args),
    ).toEqual([
      {
        id: ID,
        question: 31,
        spec: "R 8080:127.0.0.1:3000",
        decision: "alwaysOpen",
      },
      {
        id: ID,
        question: 32,
        spec: "R *:9445:192.0.2.10:445",
        decision: "doNotOpen",
      },
    ]);
    expect(document.querySelector("[data-remote-question]")).toBeNull();
  });
});

// #102: a terminal not shown parses its output without drawing it, and
// acknowledges it once parsed, so the core keeps reading (and logging) the
// session for as long as it runs; the scrollback bounds what it keeps.
describe("a tab that is not shown", () => {
  /** The tab's xterm.js terminal (the smoke test reads it the same way). */
  const xtermOf = () =>
    (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          rows: number;
          options: { scrollback: number };
          modes: { bracketedPasteMode: boolean };
          buffer: {
            active: {
              type: string;
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
  const lastLines = (count: number) => {
    const buffer = xtermOf().buffer.active;
    const lines: string[] = [];
    for (let i = 0; i < buffer.length; i++)
      lines.push(buffer.getLine(i)!.translateToString(true));
    while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
    return lines.slice(-count);
  };
  const acknowledged = () =>
    shell
      .called("session_acknowledge")
      .reduce((sum, call) => sum + (call.args.bytes as number), 0);

  test("keeps acknowledging its output past any held amount, as it parses it", async () => {
    const tab = await openTab({ shown: false });
    await tab.connect();
    // 3 MiB in 64 KiB batches, as the core delivers them: the old held
    // output stopped being acknowledged at 1 MiB.
    let sent = 0;
    let n = 0;
    while (sent < 3 << 20) {
      let batch = "";
      while (batch.length < 64 * 1024) batch += `line ${++n}\r\n`;
      tab.events.output(batch);
      sent += batch.length;
    }
    await vi.waitFor(() => expect(acknowledged()).toBe(sent), {
      timeout: 20_000,
    });
    // Parsed while hidden: the end is in the terminal, and only the
    // scrollback's worth of it.
    expect(lastLines(2)).toEqual([`line ${n - 1}`, `line ${n}`]);
    const terminal = xtermOf();
    expect(terminal.buffer.active.length).toBeLessThanOrEqual(
      terminal.options.scrollback + terminal.rows,
    );
  }, 30_000);

  test("asks nothing of the core for highlights while hidden, and once when shown", async () => {
    const tab = await openTab({ shown: false });
    await tab.connect();
    await tab.output("error: something failed\r\n".repeat(200));
    await new Promise((r) => setTimeout(r, 100));
    expect(shell.called("highlight_lines")).toEqual([]);
    tab.show();
    await vi.waitFor(() =>
      expect(shell.called("highlight_lines").length).toBeGreaterThan(0),
    );
  });

  test("its modes and alternate screen follow the output while hidden", async () => {
    const tab = await openTab({ shown: false });
    await tab.connect();
    // A full-screen program starts while the tab is not shown.
    await tab.output("\x1b[?1049h\x1b[?2004h\x1b[31mtop\x1b[0m");
    await vi.waitFor(() =>
      expect(xtermOf().buffer.active.type).toBe("alternate"),
    );
    expect(xtermOf().modes.bracketedPasteMode).toBe(true);
    // A device's question is answered at once, not when the tab is shown.
    await tab.output("\x1b[6n");
    await vi.waitFor(() =>
      expect(sent()).toEqual([{ id: ID, text: "\x1b[1;4R", origin: "reply" }]),
    );
  });
});

describe("what a tab tells the page (#106)", () => {
  test("output is activity, and a bell in it rings, even in a tab that is not shown", async () => {
    const onactivity = vi.fn();
    const onbell = vi.fn();
    // Not shown: the bell is read from the raw bytes, not from a drawing.
    const tab = await openTab({ shown: false, onactivity, onbell });
    await tab.connect();

    await tab.output("plain output\r\n");
    expect(onactivity).toHaveBeenCalled();
    expect(onbell).not.toHaveBeenCalled();

    await tab.output("ding\x07\r\n");
    expect(onbell).toHaveBeenCalledTimes(1);
  });

  test("the BEL that ends a window title is not a bell", async () => {
    const onbell = vi.fn();
    const tab = await openTab({ onbell });
    await tab.connect();

    await tab.output("\x1b]0;edge-1\x07edge-1# ");

    expect(onbell).not.toHaveBeenCalled();
  });

  test("with the bell turned off nothing is scanned or told", async () => {
    preferences.current.bell = "off";
    const onbell = vi.fn();
    const onactivity = vi.fn();
    const tab = await openTab({ onbell, onactivity });
    await tab.connect();

    await tab.output("ding\x07\r\n");

    expect(onbell).not.toHaveBeenCalled();
    // Output still marks a tab: only the bell is switched off.
    expect(onactivity).toHaveBeenCalled();
  });
});

// #98: the shell holds a pasted line until the device has room for it. A
// close, a Disconnect or a tab closed must not wait behind that line: the
// stand-in shell below holds every pasted line as the shell does for a
// device that never reads, until it is told the session is being closed
// (`session_paste_stop`): then it answers the line waiting (it is in the
// session, on its way), and every pasted line after it as not sent
// (`stopped`).
describe("a paste the device does not take does not hold a close back", () => {
  /** Holds each pasted line until `session_paste_stop`. */
  function deviceNotReading() {
    const held: Array<(sent: boolean) => void> = [];
    let stopping = false;
    shell.answer("session_input", (args) => {
      if (args.origin !== "pasted") return SENT;
      if (stopping) return STOPPED;
      return new Promise<boolean>((done) => held.push(done)).then(answerOf);
    });
    shell.answer("session_paste_stop", () => {
      stopping = true;
      held.splice(0).forEach((done) => done(true));
    });
  }

  const shown = () => {
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          buffer: {
            active: {
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
    const lines: string[] = [];
    for (let i = 0; i < xterm.buffer.active.length; i++)
      lines.push(xterm.buffer.active.getLine(i)!.translateToString(true));
    return lines.join("\n");
  };

  async function pasteHeld() {
    deviceNotReading();
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(TWO_LINES);
    await settle();
    await answerQuestion("send");
    // The first line is held by the shell; the second waits behind it.
    expect(pasted().map((each) => each.text)).toEqual(["show version\r"]);
    return tab;
  }

  test("Disconnect closes at once, and says the lines it did not send", async () => {
    await pasteHeld();
    document.querySelector<HTMLButtonElement>("[data-session-menu]")!.click();
    await settle();
    document
      .querySelector<HTMLButtonElement>('[data-session-action="disconnect"]')!
      .click();
    await settle();
    // The shell was told first, then the input queued before the close
    // went (and was not sent), then the close.
    const order = shell.calls.map((call) => call.command);
    expect(order.indexOf("session_paste_stop")).toBeGreaterThan(-1);
    expect(shell.called("session_close")).toHaveLength(1);
    expect(order.lastIndexOf("session_input")).toBeLessThan(
      order.indexOf("session_close"),
    );
    // The line held was on its way; the paste handed over no more.
    expect(pasted().map((each) => each.text)).toEqual(["show version\r"]);
    expect(shown()).toContain("Paste stopped: 1 of 2 lines were sent.");
  });

  test("closing the tab discards the session at once", async () => {
    await pasteHeld();
    unmount(component!);
    component = null;
    await settle();
    expect(shell.called("session_paste_stop")).toHaveLength(1);
    expect(shell.called("session_discard")).toHaveLength(1);
  });

  test("without a paste held, a close still goes after the input before it", async () => {
    let finish: () => void = () => {};
    shell.answer(
      "session_input",
      () => new Promise<void>((done) => (finish = done)),
    );
    const tab = await openTab();
    await tab.connect();
    tab.press({ key: "a", code: "KeyA", keyCode: 65 });
    await settle();
    document.querySelector<HTMLButtonElement>("[data-session-menu]")!.click();
    await settle();
    document
      .querySelector<HTMLButtonElement>('[data-session-action="disconnect"]')!
      .click();
    await settle();
    // A typed key in flight: the close waits for it, as before (#220).
    expect(shell.called("session_close")).toHaveLength(0);
    finish();
    await settle();
    expect(shell.called("session_close")).toHaveLength(1);
  });

  // Two requests to the shell can be handled out of the order they were
  // made in: a stop handled after the close outlived it, and refused every
  // pasted line once the session reconnected (#353 follow-up). The close
  // goes only once the stop is answered.
  test("the close goes only once the shell has taken the stop", async () => {
    const stopped = pending<void>();
    shell.answer("session_paste_stop", () => stopped.promise);
    const tab = await openTab();
    await tab.connect();
    document.querySelector<HTMLButtonElement>("[data-session-menu]")!.click();
    await settle();
    document
      .querySelector<HTMLButtonElement>('[data-session-action="disconnect"]')!
      .click();
    await settle();
    expect(shell.called("session_paste_stop")).toHaveLength(1);
    expect(shell.called("session_close")).toHaveLength(0);
    stopped.resolve();
    await settle();
    expect(shell.called("session_close")).toHaveLength(1);
  });
});

// #494: a reconnect waits for the edits made before it, and the shell keeps
// the closed connection until then. A Disconnect meanwhile closed only that
// one, and the session connected all the same.
test("a session closed while its reconnect waits does not stay connected", async () => {
  const answered = pending<{ consumer: number; note: null }>();
  let channels: SessionChannels | null = null;
  shell.answer("session_reconnect", (args) => {
    channels = args as unknown as SessionChannels;
    return answered.promise;
  });
  const tab = await openTab();
  await tab.connect();
  tab.events.closed("the connection was lost");
  await settle();
  tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
  await settle();
  document.querySelector<HTMLButtonElement>("[data-session-menu]")!.click();
  await settle();
  document
    .querySelector<HTMLButtonElement>('[data-session-action="disconnect"]')!
    .click();
  await settle();
  const before = shell.called("session_close").length;

  // The new connection's first state can arrive before the answer does.
  sessionEvents(channels!).connecting();
  await settle();
  answered.resolve({ consumer: 2, note: null });
  await settle();
  expect(shell.called("session_close")).toHaveLength(before + 1);
});

describe("the multi-send frame (#117)", () => {
  const overview = (production: number) => ({
    revision: 1,
    sessions: 3,
    production,
    members: [],
  });
  const frame = () => document.querySelector("[data-group-frame] .group-frame");
  const warning = () => document.querySelector("[data-group-warning]");

  test("a member's terminal has a frame, and another terminal has none", async () => {
    await openTab({ groupSize: null });
    expect(frame()).toBeNull();
    unmount(component!);
    component = null;
    document.body.innerHTML = "";

    await openTab({ groupSize: 3 });
    expect(frame()).not.toBeNull();
  });

  test("the terminal being typed in says when the group holds a production device", async () => {
    groupView.overview = overview(2);
    await openTab({ groupSize: 3 });
    flushSync();

    expect(warning()?.textContent?.replace(/\s+/g, " ")).toMatch(
      /2 production devices/,
    );
  });

  test("it says nothing when the group holds none, or when the tab is no member", async () => {
    groupView.overview = overview(0);
    await openTab({ groupSize: 3 });
    flushSync();
    expect(warning()).toBeNull();
    unmount(component!);
    component = null;
    document.body.innerHTML = "";

    groupView.overview = overview(2);
    await openTab({ groupSize: null });
    flushSync();
    expect(warning()).toBeNull();
  });
});

describe("the multi-send warning is the focused member's (#117)", () => {
  test("a member that is not the one typed in does not warn", async () => {
    groupView.overview = {
      revision: 1,
      sessions: 3,
      production: 1,
      members: [],
    };
    await openTab({ groupSize: 3, focused: false });
    flushSync();

    expect(document.querySelector("[data-group-warning]")).toBeNull();
    expect(document.querySelector(".group-frame")).not.toBeNull();
  });
});

// The hex view of what the session received (#108).
describe("the hex view", () => {
  const dumpText = () =>
    document.querySelector<HTMLElement>("[data-hex-dump]")?.textContent ?? "";
  const press = (id: string) =>
    document.querySelector<HTMLElement>(`[data-hex-${id}]`)!.click();

  const openHex = (tab: Awaited<ReturnType<typeof openTab>>) => {
    tab.terminal
      .actions()
      .find((each) => each.id === "hex-view")!
      .run();
    flushSync();
  };
  const shownText = () => {
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          buffer: {
            active: {
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
    let all = "";
    for (let i = 0; i < xterm.buffer.active.length; i++)
      all += xterm.buffer.active.getLine(i).translateToString(true) + "\n";
    return all;
  };
  const acknowledgedBytes = () =>
    shell
      .called("session_acknowledge")
      .reduce((sum, call) => sum + (call.args as { bytes: number }).bytes, 0);
  const settle = async () => {
    await new Promise((resolve) => setTimeout(resolve, 300));
    flushSync();
  };

  test("shows the bytes received from then on, not those from before", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("before\r\n");
    expect(
      tab.terminal.actions().find((each) => each.id === "hex-view")?.checked,
    ).toBe(false);
    openHex(tab);
    expect(
      tab.terminal.actions().find((each) => each.id === "hex-view")?.checked,
    ).toBe(true);
    await tab.output("hello\x1b[1m!\r\n");
    await settle();

    expect(dumpText()).toContain(
      "00000000  68 65 6c 6c 6f 1b 5b 31  6d 21 0d 0a",
    );
    expect(dumpText()).toContain("|hello.[1m!..|");
    expect(dumpText()).not.toContain("62 65 66 6f 72 65");
    expect(document.querySelector("[data-hex-note]")?.textContent).toContain(
      "64 KiB",
    );
    expect(sent()).toEqual([]);
  });

  test("Pause stops capturing, Clear forgets, and the terminal is unchanged", async () => {
    const tab = await openTab();
    await tab.connect();
    openHex(tab);
    const acknowledgedBefore = acknowledgedBytes();
    await tab.output("one");
    press("pause");
    flushSync();
    await tab.output("two");
    press("pause");
    flushSync();
    await tab.output("three");
    await settle();

    const dump = dumpText().replace(/\s/g, "");
    expect(dump).toContain("6f6e65");
    expect(dump).toContain("7468726565");
    expect(dump).not.toContain("74776f");
    expect(shownText()).toContain("onetwothree");
    expect(acknowledgedBytes() - acknowledgedBefore).toBe(11);

    press("copy");
    press("clear");
    await tab.output("x");
    await settle();
    expect(dumpText()).toContain("00000000  78");
    expect(dumpText()).not.toContain("74 77");
    expect(sent()).toEqual([]);
  });

  test("closing while paused and reopening captures again", async () => {
    const tab = await openTab();
    await tab.connect();
    openHex(tab);
    press("pause");
    flushSync();
    press("close");
    flushSync();
    expect(document.querySelector("[data-hex-view]")).toBeNull();
    openHex(tab);
    expect(document.querySelector("[data-hex-paused]")).toBeNull();
    await tab.output("again");
    await settle();
    expect(dumpText()).toContain("61 67 61 69 6e");
  });
});

// Select all, clear and save, from the session's menu and by key (#105).
describe("the scrollback actions", () => {
  const lines = (count: number, word = "line") =>
    Array.from({ length: count }, (_, index) => `${word} ${index + 1}`).join(
      "\r\n",
    );
  const copied: string[] = [];
  const copyAll = (tab: Awaited<ReturnType<typeof openTab>>) => {
    tab.press({ key: "A", code: "KeyA", ctrlKey: true, shiftKey: true });
    tab.press({ key: "C", code: "KeyC", ctrlKey: true, shiftKey: true });
    return copied.at(-1) ?? "";
  };
  beforeEach(() => {
    copied.length = 0;
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          copied.push(text);
        },
      },
    });
  });

  test("the menu offers the three, with their keys", async () => {
    const tab = await openTab();
    await tab.connect();
    const offered = tab.terminal
      .actions()
      .filter((each) =>
        ["select-all", "clear-scrollback", "save-scrollback"].includes(each.id),
      );
    expect(offered.map((each) => [each.id, each.shortcut])).toEqual([
      ["select-all", "Ctrl+Shift+A"],
      ["clear-scrollback", "Ctrl+Shift+K"],
      ["save-scrollback", "Ctrl+Shift+X"],
    ]);
  });

  test("Ctrl+Shift+A selects the scrollback too, and nothing reaches the device", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output(lines(60));

    const text = copyAll(tab);

    expect(text).toContain("line 1\n");
    expect(text).toContain("line 60");
    expect(sent()).toEqual([]);
  });

  test("Clear scrollback empties what is above the screen, by key and by menu", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output(lines(60));
    tab.press({ key: "K", code: "KeyK", ctrlKey: true, shiftKey: true });
    const afterKey = copyAll(tab);
    expect(afterKey).not.toContain("line 1\n");
    expect(afterKey).toContain("line 60");

    await tab.output(`\r\n${lines(60, "again")}`);
    tab.terminal
      .actions()
      .find((each) => each.id === "clear-scrollback")!
      .run();
    const afterMenu = copyAll(tab);
    expect(afterMenu).not.toContain("again 1\n");
    expect(afterMenu).toContain("again 60");
    expect(sent()).toEqual([]);
  });

  test("a held Ctrl+Shift+X saves once", async () => {
    shell.answer("plugin:dialog|save", () => "C:\\logs\\edge-1.txt");
    shell.answer("scrollback_save", () => null);
    const tab = await openTab();
    await tab.connect();
    await tab.output(lines(10));
    const key = { key: "X", code: "KeyX", ctrlKey: true, shiftKey: true };
    tab.press(key);
    tab.press({ ...key, repeat: true });
    tab.press({ ...key, repeat: true });
    await settle();
    expect(shell.called("scrollback_save")).toHaveLength(1);
  });

  test("Save scrollback writes the lines, wrapped ones joined, where the dialog says", async () => {
    shell.answer("plugin:dialog|save", () => "C:\\logs\\edge-1.txt");
    shell.answer("scrollback_save", () => null);
    const tab = await openTab();
    await tab.connect();
    await tab.output(`${"x".repeat(200)}\r\nshow clock\r\n`);

    tab.press({ key: "X", code: "KeyX", ctrlKey: true, shiftKey: true });
    await settle();

    const saved = shell.called("scrollback_save");
    expect(saved).toHaveLength(1);
    expect(saved[0].args).toEqual({
      path: "C:\\logs\\edge-1.txt",
      text: `${"x".repeat(200)}\nshow clock`,
    });
    const dialog = shell.called("plugin:dialog|save");
    expect(dialog[0].args.options).toMatchObject({
      defaultPath: "admin@edge-1.txt",
    });
  });

  test("a closed dialog saves nothing", async () => {
    shell.answer("plugin:dialog|save", () => null);
    const tab = await openTab();
    await tab.connect();
    await tab.output("show clock\r\n");

    tab.press({ key: "X", code: "KeyX", ctrlKey: true, shiftKey: true });
    await settle();

    expect(shell.called("scrollback_save")).toEqual([]);
  });

  test("a file that cannot be written is said on the terminal", async () => {
    shell.answer("plugin:dialog|save", () => "C:\\nowhere\\edge-1.txt");
    shell.answer("scrollback_save", () => {
      throw "the folder of C:\\nowhere\\edge-1.txt does not exist";
    });
    const tab = await openTab();
    await tab.connect();

    tab.press({ key: "X", code: "KeyX", ctrlKey: true, shiftKey: true });
    await settle();

    await vi.waitFor(() =>
      expect(document.body.textContent).toContain("Scrollback not saved"),
    );
  });
});

// A paste in flight (#115): a bar with its progress and a Stop, typing
// stops it, and a host can make it wait for the device's prompt.
describe("a paste in flight", () => {
  const THREE = ["conf t\n", "hostname r1\n", "end\n"];
  const bar = () => document.querySelector<HTMLElement>("[data-paste-run]");
  const ended = () => document.querySelector<HTMLElement>("[data-paste-ended]");

  /** What the terminal shows, line by line. */
  function screenText() {
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          buffer: {
            active: {
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
    const lines: string[] = [];
    for (let i = 0; i < xterm.buffer.active.length; i++)
      lines.push(xterm.buffer.active.getLine(i)!.translateToString(true));
    return lines.join(String.fromCharCode(10));
  }

  /** The core's plan of THREE with the given wait for the prompt. */
  function planWith(waitPromptSecs: number) {
    shell.answer("paste_plan", () => ({
      lines: THREE,
      confirm: false,
      lineDelayMs: 0,
      waitPromptSecs,
      shown: THREE.join(""),
      controls: false,
      markerRemoved: false,
      unencodable: "",
      unencodableShown: "",
      guarded: [],
      token: "token-wait",
    }));
  }

  /** The core waiting for the prompt after each line: each wait stays
   * open until the test answers it; ending the paste cancels it. */
  function waiting() {
    const open: ((answer: unknown) => void)[] = [];
    shell.answer("paste_wait_begin", () => true);
    shell.answer(
      "paste_wait_line",
      () =>
        new Promise((resolve) => {
          open.push(resolve);
        }),
    );
    shell.answer("paste_wait_end", () => {
      open.splice(0).forEach((resolve) => resolve({ kind: "cancelled" }));
    });
    return {
      answer: async (answer: unknown) => {
        open.shift()!(answer);
        await settle();
      },
    };
  }

  async function pasteThree(secs: number) {
    planWith(secs);
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(THREE.join(""));
    await settle();
    return tab;
  }

  test("names the paste, counts the lines sent and waits for the prompt before the next", async () => {
    const core = waiting();
    await pasteThree(5);
    // Line 1 went out; the core is asked to wait for the prompt after it.
    expect(pasted().map((each) => each.text)).toEqual(["conf t\r"]);
    expect(shell.called("paste_wait_begin")[0].args).toEqual({ id: ID });
    expect(shell.called("paste_wait_line")[0].args).toEqual({
      id: ID,
      line: 1,
      text: "conf t\n",
    });
    expect(bar()!.dataset.pasteSent).toBe("1");
    expect(bar()!.dataset.pasteTotal).toBe("3");
    expect(bar()!.dataset.pasteWaiting).toBe("true");
    expect(bar()!.textContent).toContain("conf t");
    expect(bar()!.textContent).toContain("1 of 3 lines sent");
    expect(bar()!.textContent).toContain("waiting for the prompt");

    await core.answer({ kind: "ready" });
    expect(pasted()).toHaveLength(2);
    expect(bar()!.dataset.pasteSent).toBe("2");
    await core.answer({ kind: "ready" });
    // Done: the bar is gone and the core's watch is dropped.
    expect(pasted()).toHaveLength(3);
    expect(bar()).toBeNull();
    expect(shell.called("paste_wait_end")).toHaveLength(1);
  });

  test("Stop ends the paste and the rest is not sent", async () => {
    waiting();
    await pasteThree(5);
    expect(bar()).not.toBeNull();
    bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
    await settle();
    expect(pasted()).toHaveLength(1);
    expect(bar()).toBeNull();
    expect(shell.called("paste_wait_end").length).toBeGreaterThan(0);
    expect(screenText()).toContain("Paste stopped: 1 of 3 lines were sent.");
  });

  test("a key typed stops it and is not sent", async () => {
    waiting();
    const tab = await pasteThree(5);
    tab.press({ key: "x", code: "KeyX", keyCode: 88 });
    await settle();
    expect(pasted()).toHaveLength(1);
    expect(bar()).toBeNull();
    expect(sent().filter((each) => each.origin === "typed")).toEqual([]);
    // Typing goes on as before once it is over.
    tab.press({ key: "y", code: "KeyY", keyCode: 89 });
    await settle();
    expect(sent().filter((each) => each.origin === "typed")).toHaveLength(1);
  });

  test("the delay alone stops at a key too", async () => {
    planWith(0);
    shell.answer("paste_plan", () => ({
      lines: THREE,
      confirm: false,
      lineDelayMs: 5000,
      waitPromptSecs: 0,
      shown: THREE.join(""),
      controls: false,
      markerRemoved: false,
      unencodable: "",
      unencodableShown: "",
      guarded: [],
      token: "token-delay",
    }));
    const tab = await openTab();
    await tab.connect();
    tab.terminal.sendText(THREE.join(""));
    await settle();
    expect(pasted()).toHaveLength(1);
    expect(bar()!.dataset.pasteWaiting).toBe("false");
    tab.press({ key: "x", code: "KeyX", keyCode: 88 });
    await settle();
    expect(pasted()).toHaveLength(1);
    expect(bar()).toBeNull();
    // It never asked the core to wait for a prompt.
    expect(shell.called("paste_wait_begin")).toEqual([]);
  });

  test("a prompt that does not come stops the paste and says at which line", async () => {
    const core = waiting();
    await pasteThree(5);
    await core.answer({ kind: "ready" });
    await core.answer({
      kind: "timedOut",
      line: 2,
      seconds: 5,
      message:
        "The device did not show its prompt within 5 s after line 2: the paste stopped there.",
    });
    expect(pasted()).toHaveLength(2);
    expect(bar()).toBeNull();
    expect(ended()!.dataset.pasteEnded).toBe("timedOut");
    // The core no longer waits for its last line (#536).
    expect(shell.called("paste_part_over").map((call) => call.args)).toEqual([
      { token: "token-wait", session: ID },
    ]);
    expect(ended()!.textContent).toContain("after line 2");
    expect(screenText()).toContain("after line 2");
    ended()!.querySelector<HTMLButtonElement>("[data-paste-dismiss]")!.click();
    await settle();
    expect(ended()).toBeNull();
  });

  const members_sent = () =>
    sent().filter((each) => each.origin === "group-paste");

  test("Stop in a group paste stops every member's part, also one not begun", async () => {
    const tab = await openTab({ groupSize: 2 });
    await tab.connect();
    const members = tab.terminal as unknown as {
      pasteLines(l: string[], d: number, t: string): Promise<void>;
    };
    // Two parts of one group paste (the second waits behind the first).
    const first = members.pasteLines(THREE, 5000, "group-1");
    const second = members.pasteLines(THREE, 5000, "group-1");
    await settle();
    expect(members_sent()).toHaveLength(1);
    bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
    await Promise.all([first, second]);
    await settle();
    expect(members_sent()).toHaveLength(1);
    expect(bar()).toBeNull();
  });

  test("a key that stopped the paste other members were still being sent is said here (#536)", async () => {
    // This member has all its lines, so no bar shows: the key goes to the
    // core, which takes it as Stop while another member's part runs.
    const tab = await openTab({ groupSize: 2 });
    await tab.connect();
    const members = tab.terminal as unknown as {
      pasteLines(l: string[], d: number, t: string): Promise<void>;
    };
    await members.pasteLines(THREE, 0, "group-done");
    await settle();
    expect(bar()).toBeNull();
    let running = true;
    shell.answer("session_input", () => {
      const stopped = running;
      running = false;
      return stopped ? STOPPED : SENT;
    });
    const NOTE = "key not sent: it stopped a paste still being sent";
    tab.press({ key: "c", code: "KeyC", keyCode: 67, ctrlKey: true });
    await settle();
    expect(screenText().split(NOTE)).toHaveLength(2);
    // The next key is typing: nothing is said about it.
    tab.press({ key: "c", code: "KeyC", keyCode: 67, ctrlKey: true });
    await settle();
    expect(sent().filter((each) => each.origin === "typed")).toHaveLength(2);
    expect(screenText().split(NOTE)).toHaveLength(2);
  });

  test("a stopped group paste is forgotten here once no part of it is left (#353)", async () => {
    const tab = await openTab({ groupSize: 2 });
    await tab.connect();
    const members = tab.terminal as unknown as {
      pasteLines(l: string[], d: number, t: string): Promise<void>;
    };
    const part = members.pasteLines(THREE, 5000, "group-gone");
    await settle();
    bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
    await part;
    await settle();
    expect(members_sent()).toHaveLength(1);
    // Nothing of it is kept: a part named by the same token later (the
    // stand-in shell reuses it) is not taken for a stopped one here.
    const later = members.pasteLines(["one\n", "two\n"], 0, "group-gone");
    await later;
    await settle();
    expect(members_sent()).toHaveLength(3);
  });

  test("a part of a paste to the sessions shown goes out as this session's own paste, and Stop stops every part (#119)", async () => {
    // Not in the group: its lines are not group lines, and the tab need
    // not be a member.
    const tab = await openTab();
    await tab.connect();
    const parts = tab.terminal as unknown as {
      pasteLines(
        l: string[],
        d: number,
        t: string,
        group: boolean,
      ): Promise<void>;
    };
    const first = parts.pasteLines(THREE, 5000, "shown-1", false);
    const second = parts.pasteLines(THREE, 5000, "shown-1", false);
    await settle();
    expect(members_sent()).toEqual([]);
    expect(pasted()).toHaveLength(1);
    expect(
      shell
        .called("session_input")
        .filter((call) => call.args.origin === "pasted")
        .map((call) => call.args.token),
    ).toEqual(["shown-1"]);
    bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
    await Promise.all([first, second]);
    await settle();
    // The part not begun found the token stopped and sent nothing.
    expect(pasted()).toHaveLength(1);
    expect(bar()).toBeNull();
  });

  test("a host that does not wait for the prompt sends the lines at once", async () => {
    await pasteThree(0);
    expect(pasted()).toHaveLength(3);
    expect(shell.called("paste_wait_begin")).toEqual([]);
    expect(bar()).toBeNull();
  });

  // #353: at the default line delay (0) and no wait for the prompt, on a
  // device that takes lines slowly, the paste stays in flight, shown in
  // the bar, and can be stopped. The stand-in shell holds each pasted line
  // until the test lets it through (the device took it), as the shell
  // holds it until it is handed on; once the paste is stopped
  // (`paste_stop`) it answers the line it holds at once (on its way) and
  // every later one as not sent.
  describe("at the default line delay, on a device that takes lines slowly (#353)", () => {
    // Session ids are reused from test to test, and so is their queue:
    // what a test left held is let go after it.
    const held: Array<(sent: boolean) => void> = [];
    afterEach(async () => {
      held.splice(0).forEach((done) => done(false));
      await settle();
    });

    function slowDevice() {
      let stopped = false;
      shell.answer("session_input", (args) => {
        if (args.origin !== "pasted" && args.origin !== "group-paste")
          return SENT;
        if (stopped) return STOPPED;
        return new Promise<boolean>((done) => held.push(done)).then(answerOf);
      });
      shell.answer("paste_stop", () => {
        stopped = true;
        held.splice(0).forEach((done) => done(true));
      });
      return {
        /** The device takes the line it holds. */
        take: async () => {
          held.shift()!(true);
          await settle();
        },
      };
    }

    test("the bar shows while lines wait, counts what went, and Stop stops the rest in the core", async () => {
      const device = slowDevice();
      await pasteThree(0);
      // One line handed over, held by the device: the rest wait here.
      expect(pasted()).toHaveLength(1);
      expect(bar()).not.toBeNull();
      expect(bar()!.dataset.pasteSent).toBe("0");
      expect(bar()!.dataset.pasteTotal).toBe("3");
      await device.take();
      expect(pasted()).toHaveLength(2);
      expect(bar()!.dataset.pasteSent).toBe("1");
      bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
      await settle();
      // The core was told, with the paste's token; the line on its way
      // counts as sent, and nothing more was handed over.
      expect(shell.called("paste_stop").map((call) => call.args)).toEqual([
        { token: "token-wait" },
      ]);
      expect(pasted()).toHaveLength(2);
      expect(bar()).toBeNull();
      expect(screenText()).toContain("Paste stopped: 2 of 3 lines were sent.");
    });

    test("a key typed stops it in the core and is not sent", async () => {
      slowDevice();
      const tab = await pasteThree(0);
      expect(bar()).not.toBeNull();
      tab.press({ key: "c", code: "KeyC", keyCode: 67, ctrlKey: true });
      await settle();
      // As a key, which stops every other paste a key there does (#536).
      expect(shell.called("paste_stop").map((call) => call.args)).toEqual([
        { token: "token-wait", typedIn: ID },
      ]);
      expect(pasted()).toHaveLength(1);
      expect(bar()).toBeNull();
      expect(sent().filter((each) => each.origin === "typed")).toEqual([]);
      expect(screenText()).toContain("Paste stopped: 1 of 3 lines were sent.");
    });

    test("a stop from another window ends it here at once, also between lines", async () => {
      shell.answer("paste_plan", () => ({
        lines: THREE,
        confirm: false,
        lineDelayMs: 5000,
        waitPromptSecs: 0,
        shown: THREE.join(""),
        controls: false,
        markerRemoved: false,
        unencodable: "",
        unencodableShown: "",
        guarded: [],
        token: "token-elsewhere",
      }));
      const tab = await openTab();
      await tab.connect();
      tab.terminal.sendText(THREE.join(""));
      await settle();
      // Line 1 went; the paste waits out the line delay.
      expect(pasted()).toHaveLength(1);
      expect(bar()!.dataset.pasteSent).toBe("1");
      // Another window stopped the paste: the core says so to every window.
      await shell.emit("paste-stopped", { token: "token-elsewhere" });
      await settle();
      expect(bar()).toBeNull();
      expect(pasted()).toHaveLength(1);
      // Only the window that stopped it tells the core.
      expect(shell.called("paste_stop")).toEqual([]);
      expect(screenText()).toContain("Paste stopped: 1 of 3 lines were sent.");
    });

    test("a line of a paste stopped elsewhere ends the paste there", async () => {
      // Stopped in the core by another window before this one heard.
      shell.answer("session_input", (args) =>
        args.origin === "pasted" ? STOPPED : SENT,
      );
      await pasteThree(0);
      expect(pasted()).toHaveLength(1);
      expect(bar()).toBeNull();
      expect(screenText()).toContain("Paste stopped: 0 of 3 lines were sent.");
    });

    test("a line the core refused ends the paste and says so, not as a stop", async () => {
      let lines = 0;
      shell.answer("session_input", (args) => {
        if (args.origin !== "pasted") return SENT;
        lines += 1;
        return lines === 2
          ? { kind: "refused", reason: "the session holds too much input" }
          : SENT;
      });
      await pasteThree(0);
      expect(pasted()).toHaveLength(2);
      expect(bar()).toBeNull();
      // The terminal wraps it: the whole of it is in the bar.
      expect(screenText()).toContain("Paste ended: line 2 was refused");
      expect(screenText()).not.toContain("Paste stopped");
      // The bar says it until dismissed: nobody pressed Stop.
      expect(ended()!.dataset.pasteEnded).toBe("refused");
      expect(ended()!.textContent).toContain(
        "Paste ended: line 2 was refused (the session holds too much input); 1 of 3 lines were sent.",
      );
    });

    test("closing the tab stops its paste in the core", async () => {
      slowDevice();
      shell.answer("session_discard", () => {});
      await pasteThree(0);
      unmount(component!);
      component = null;
      await settle();
      expect(shell.called("paste_stop").map((call) => call.args)).toEqual([
        { token: "token-wait" },
      ]);
      expect(pasted()).toHaveLength(1);
    });

    test("Disconnect stops the paste in the core", async () => {
      slowDevice();
      shell.answer("session_paste_stop", () => {});
      await pasteThree(0);
      document.querySelector<HTMLButtonElement>("[data-session-menu]")!.click();
      await settle();
      document
        .querySelector<HTMLButtonElement>('[data-session-action="disconnect"]')!
        .click();
      await settle();
      expect(shell.called("paste_stop")).toHaveLength(1);
      expect(shell.called("session_close")).toHaveLength(1);
      expect(pasted()).toHaveLength(1);
      expect(screenText()).toContain("Paste stopped: 1 of 3 lines were sent.");
    });

    test("Stop on a group paste stops it in the core once, for every member", async () => {
      slowDevice();
      const tab = await openTab({ groupSize: 2 });
      await tab.connect();
      const members = tab.terminal as unknown as {
        pasteLines(l: string[], d: number, t: string): Promise<void>;
      };
      const part = members.pasteLines(THREE, 0, "group-9");
      await settle();
      expect(members_sent()).toHaveLength(1);
      bar()!.querySelector<HTMLButtonElement>("[data-paste-stop]")!.click();
      await part;
      await settle();
      expect(shell.called("paste_stop").map((call) => call.args)).toEqual([
        { token: "group-9" },
      ]);
      expect(members_sent()).toHaveLength(1);
      expect(bar()).toBeNull();
    });
  });
});

// #537: the core says whether a session tries again, whichever window shows
// it; a window only counts down what it is told.
describe("the automatic reconnect of a session that moves (#537)", () => {
  const LOST = {
    state: "closed",
    reason: "the connection was lost",
    offersPasswordLogin: false,
    negotiation: null,
    retry: { seconds: 2, attempt: 1, of: 8 },
    gaveUp: false,
  };
  const countdown = () =>
    document
      .querySelector("[data-auto-reconnect]")
      ?.textContent?.replace(/\s+/g, " ")
      .trim();
  const tries = () =>
    shell.called("session_reconnect").map((call) => call.args.automatic);

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    shell.answer("session_reconnect", () => ({ consumer: 2, note: null }));
    shell.answer("session_release", () => 0);
  });
  afterEach(() => void vi.useRealTimers());

  test("the window it moved to counts on and reconnects, and tells the core nothing", async () => {
    shell.answer("session_attach", () => ({
      ...opened(ID),
      offset: 0,
      state: LOST,
      algorithms: null,
      log_failure: null,
      backup: null,
      login_answered: null,
      shared_jumps: [],
    }));
    component = mount(TerminalSession, {
      target: document.body.appendChild(document.createElement("div")),
      props: {
        source: { kind: "adopt", id: ID, snapshot: "" },
        tab: 1,
        workspace: rootAt("/ws"),
        groupSize: null,
        ongrouppaste: () => {},
        title: "admin@edge-1",
        address: null,
        jumpHost: null,
        role: null,
        safety: SAFE,
        name: "edge-1",
        shown: true,
        focused: true,
        ondismiss: () => {},
      },
    });
    flushSync();
    await settle();
    expect(countdown()).toContain("Reconnecting in 2 s (try 1 of 8)");
    vi.advanceTimersByTime(2000);
    await settle();
    expect(tries()).toEqual([true]);
    expect(
      shell.calls.filter((call) =>
        call.command.startsWith("session_auto_reconnect"),
      ),
    ).toEqual([]);
  });

  test("the Reconnect button tries at once and starts the tries again, as Enter does", async () => {
    shell.answer("session_auto_reconnect_restart", () => {});
    const tab = await openTab();
    await tab.connect();
    tab.events.lost(LOST.retry);
    await settle();
    document
      .querySelector<HTMLButtonElement>("[data-session-reconnect]")!
      .click();
    await settle();
    expect(tries()).toEqual([false]);
    expect(shell.called("session_auto_reconnect_restart")).toHaveLength(1);
    expect(countdown()).toBeUndefined();
  });

  test("the window it left does not reconnect it", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.events.lost(LOST.retry);
    await settle();
    expect(countdown()).toContain("Reconnecting in 2 s");
    expect(await tab.terminal.handOver()).not.toBeNull();
    vi.advanceTimersByTime(5000);
    await settle();
    expect(tries()).toEqual([]);
  });
});

// #93: a reconnect by hand whose stored password would go to a new address
// asks in the pane first; only the yes keeps the address and reconnects.
describe("a host whose address changed (#93)", () => {
  const change = {
    host: "r1.yaml",
    name: "r1",
    profile: "lab",
    was: { address: "10.0.0.1", port: 22 },
    now: { address: "203.0.113.9", port: 22 },
    sendsSecret: true,
    jumpHost: false,
  };

  /** A tab whose session closed; its first reconnect is refused until
   * the address is confirmed. */
  async function closedTab() {
    let refused = false;
    shell.answer("session_reconnect", () => {
      if (!refused) {
        refused = true;
        return Promise.reject({
          reason: "r1 was 10.0.0.1 and is now 203.0.113.9",
          advice: "Confirm the new address",
          confirm: { host: "r1.yaml", changes: [change] },
        });
      }
      return { consumer: 2, note: null };
    });
    shell.answer("login_address_accept", () => undefined);
    const tab = await openTab();
    await tab.connect();
    tab.events.closed("the connection was lost");
    await settle();
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await settle();
    return tab;
  }

  const card = () => document.querySelector("[data-address-check]");

  test("Enter asks before the stored password goes there, and the yes reconnects", async () => {
    await closedTab();
    expect(
      shell.called("session_reconnect").map((call) => call.args.automatic),
    ).toEqual([false]);
    expect(card()?.textContent).toContain(
      "r1 was 10.0.0.1 and is now 203.0.113.9",
    );
    // Stop is the safe answer, and has the keys.
    expect(
      (document.activeElement as HTMLElement | null)?.dataset.addressCheck,
    ).toBe("stop");

    document
      .querySelector<HTMLButtonElement>('[data-address-check="go"]')!
      .click();
    await settle();
    // What was shown is what is confirmed, and the reconnect says so.
    expect(
      shell.called("login_address_accept").map((call) => call.args),
    ).toEqual([{ workspace: "/ws", id: "r1.yaml", changes: [change] }]);
    expect(
      shell.called("session_reconnect").map((call) => call.args.confirmed),
    ).toEqual([[], [change]]);
    expect(card()).toBeNull();
  });

  test("Stop sends nothing and keeps nothing", async () => {
    await closedTab();
    document
      .querySelector<HTMLButtonElement>('[data-address-check="stop"]')!
      .click();
    await settle();
    expect(card()).toBeNull();
    expect(shell.called("login_address_accept")).toHaveLength(0);
    expect(shell.called("session_reconnect")).toHaveLength(1);
    expect(document.querySelector("[data-session-advice]")?.textContent).toBe(
      "Confirm the new address",
    );
  });
});

// #96: a reconnect whose stored login waits for the locked vault asks for
// the master password in the pane; once unlocked, it reconnects.
describe("a reconnect while the vault is locked (#96)", () => {
  async function lockedTab() {
    let refused = false;
    shell.answer("session_reconnect", () => {
      if (!refused) {
        refused = true;
        return Promise.reject({
          reason:
            "r1 logs in with a stored credential profile, and the vault is locked",
          advice: "Type the master password to unlock the vault",
          confirm: null,
          locked: true,
        });
      }
      return { consumer: 2, note: null };
    });
    const tab = await openTab();
    await tab.connect();
    tab.events.closed("the connection was lost");
    await settle();
    tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
    await settle();
    return tab;
  }

  const card = () => document.querySelector("[data-vault-unlock-card]");
  const password = () =>
    document.querySelector<HTMLInputElement>(
      "[name=vault-unlock-card-password]",
    )!;
  const unlock = () =>
    document.querySelector<HTMLButtonElement>(
      '[data-vault-unlock-card="unlock"]',
    )!;

  test("the master password is asked, and the unlock reconnects", async () => {
    shell.answer("vault_unlock", () => undefined);
    await lockedTab();
    expect(card()?.textContent).toContain("the vault is locked");
    expect(document.activeElement).toBe(password());

    password().value = "the master";
    password().dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    unlock().click();
    await settle();
    expect(shell.called("vault_unlock").map((call) => call.args)).toEqual([
      { password: "the master" },
    ]);
    expect(shell.called("session_reconnect")).toHaveLength(2);
    expect(card()).toBeNull();
  });

  test("a wrong password says so and does not reconnect", async () => {
    shell.answer("vault_unlock", () =>
      Promise.reject({
        kind: "wrongPassword",
        message: "the master password is wrong",
      }),
    );
    await lockedTab();
    password().value = "not it";
    password().dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    unlock().click();
    await settle();
    expect(
      document.querySelector("[data-vault-unlock-card-error]")?.textContent,
    ).toBe("the master password is wrong");
    expect(password().value).toBe("");
    expect(shell.called("session_reconnect")).toHaveLength(1);
  });

  test("Not now leaves it closed and locked", async () => {
    await lockedTab();
    document
      .querySelector<HTMLButtonElement>('[data-vault-unlock-card="cancel"]')!
      .click();
    await settle();
    expect(card()).toBeNull();
    expect(shell.called("vault_unlock")).toHaveLength(0);
    expect(shell.called("session_reconnect")).toHaveLength(1);
  });
});

// A keymap string and "send the next key as it is" (#101): the window
// decides which key it is; the terminal types the string as keys (typed
// input, in the writes typing is made of) and leaves a marked key to xterm.js.
describe("keymap strings and the next key as it is (#101)", () => {
  /** A press of Ctrl and `letter`, the window's mark on it if `raw`. */
  function ctrl(letter: string, code: string, keyCode: number, raw: boolean) {
    const event = new KeyboardEvent("keydown", {
      key: letter,
      code,
      keyCode,
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    if (raw) markRawKey(event);
    return event;
  }

  test("a mapped string is typed input, each write on its own", async () => {
    const tab = await openTab();
    await tab.connect();

    expect(tab.terminal.typeKeys(["show version"])).toBe(true);
    await settle();

    expect(sent()).toEqual([{ id: ID, text: "show version", origin: "typed" }]);
  });

  test("nothing is typed into a session that is not connected", async () => {
    const tab = await openTab();
    expect(tab.terminal.typeKeys(["x"])).toBe(false);
    await tab.connect();
    expect(sent()).toEqual([]);
  });

  test("a marked Ctrl+V is ^V to the session, not a paste", async () => {
    clipboard = "show version";
    const tab = await openTab();
    await tab.connect();

    tab.textarea.dispatchEvent(ctrl("v", "KeyV", 86, true));
    await settle();

    expect(sent()).toEqual([{ id: ID, text: "\x16", origin: "typed" }]);
    expect(shell.called("paste_plan")).toEqual([]);
  });

  test("an unmarked Ctrl+V still pastes", async () => {
    clipboard = "show version";
    const tab = await openTab();
    await tab.connect();

    tab.textarea.dispatchEvent(ctrl("v", "KeyV", 86, false));
    await settle();

    expect(sent().map((each) => each.text)).not.toContain("\x16");
    expect(pasted().map((each) => each.text)).toEqual(["show version"]);
  });

  test("a marked Ctrl+C is ^C", async () => {
    const tab = await openTab();
    await tab.connect();
    tab.textarea.dispatchEvent(ctrl("c", "KeyC", 67, true));
    await settle();
    expect(sent().map((each) => each.text)).toEqual(["\x03"]);
  });

  test("while armed the terminal says so", async () => {
    await openTab({ nextKeyArmed: true });
    const hint = document.querySelector("[data-next-key-hint]");
    expect(hint?.textContent).toContain("The next key is sent as it is");
  });

  test("it says nothing when not armed", async () => {
    await openTab();
    expect(document.querySelector("[data-next-key-hint]")).toBeNull();
  });
});

describe("a mapped text with a line break is pasted (#101, #341)", () => {
  const TWO = "conf t\nreload\n";

  test("it goes through the paste path and is asked first", async () => {
    const tab = await openTab();
    await tab.connect();

    expect(tab.terminal.pasteKeys(TWO)).toBe(true);
    await settle();

    expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
      { id: ID, text: TWO, safety: SAFE },
    ]);
    expect(question()).not.toBeNull();
    expect(sent()).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual(["conf t\r", "reload\r"]);
    // Pasted, not typed: nothing of it went out as typed input.
    expect(sent().some((each) => each.origin === "typed")).toBe(false);
  });

  test("on a production host it asks", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();

    tab.terminal.pasteKeys(TWO);
    await settle();

    expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
      { id: ID, text: TWO, safety: PRODUCTION },
    ]);
    expect(question()).not.toBeNull();
    expect(pasted()).toEqual([]);
    await answerQuestion("cancel");
    expect(pasted()).toEqual([]);
  });

  test("in the multi-send group it is the group's paste", async () => {
    const grouped: string[] = [];
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: (text) => void grouped.push(text),
    });
    await tab.connect();

    expect(tab.terminal.pasteKeys(TWO)).toBe(true);

    expect(grouped).toEqual([TWO]);
    expect(shell.called("paste_plan")).toEqual([]);
  });

  // #341: one command and its Enter is a stored line sent by one key, so it
  // gets the same questions as the line pasted. (The core gives its line
  // breaks as LF; the terminal pastes each as CR.)
  test("one command and its Enter asks on production and names the line", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();

    expect(tab.terminal.pasteKeys("reload\n")).toBe(true);
    await settle();

    expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
      { id: ID, text: "reload\n", safety: PRODUCTION },
    ]);
    expect(question()).not.toBeNull();
    expect(
      document.querySelector("[data-guarded-line='1']")?.textContent,
    ).toContain("reload");
    expect(sent()).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual(["reload\r"]);
    expect(sent().some((each) => each.origin === "typed")).toBe(false);
  });

  test("one command and its Enter on a lab host goes without a question", async () => {
    const tab = await openTab();
    await tab.connect();

    expect(tab.terminal.pasteKeys("show run\n")).toBe(true);
    await settle();

    expect(question()).toBeNull();
    expect(pasted().map((each) => each.text)).toEqual(["show run\r"]);
  });

  test("one command and its Enter in the group is the group's paste", async () => {
    const grouped: string[] = [];
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: (text) => void grouped.push(text),
    });
    await tab.connect();

    expect(tab.terminal.pasteKeys("reload\n")).toBe(true);

    expect(grouped).toEqual(["reload\n"]);
    expect(shell.called("paste_plan")).toEqual([]);
    expect(sent()).toEqual([]);
  });

  test("nothing is pasted into a session that is not connected", async () => {
    const tab = await openTab();
    expect(tab.terminal.pasteKeys(TWO)).toBe(false);
    await tab.connect();
    expect(shell.called("paste_plan")).toEqual([]);
  });
});

/** What the terminal shows now, line by line. */
function screenNow() {
  const xterm = (
    document.querySelector(".terminal") as unknown as {
      xterm: {
        buffer: {
          active: {
            length: number;
            getLine(i: number): { translateToString(t: boolean): string };
          };
        };
      };
    }
  ).xterm;
  const out: string[] = [];
  for (let i = 0; i < xterm.buffer.active.length; i++)
    out.push(xterm.buffer.active.getLine(i)!.translateToString(true));
  return out.join("\n");
}

describe("a mapped line on a CLI with bracketed paste on (#374, #375)", () => {
  // bash, vtysh, sr_cli turn bracketed paste on: a bracketed line lands on
  // the command line and is not run. A mapped key's line the core planned
  // as the key's goes as the key would type it.
  test("it goes without the bracketed-paste markers, and runs", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b[?2004h");

    expect(tab.terminal.pasteKeys("show version\n", "F5")).toBe(true);
    await settle();

    expect(shell.called("paste_plan").map((call) => call.args)).toEqual([
      { id: ID, text: "show version\n", safety: SAFE, key: "F5" },
    ]);
    expect(question()).toBeNull();
    expect(pasted().map((each) => each.text)).toEqual(["show version\r"]);
  });

  test("a paste from the clipboard right after it is still bracketed", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b[?2004h");

    tab.terminal.pasteKeys("show version\n", "F5");
    await settle();
    clipboard = "show version";
    tab.press({ key: "v", code: "KeyV", ctrlKey: true });
    await settle();

    expect(pasted().map((each) => each.text)).toEqual([
      "show version\r",
      "\x1b[200~show version\x1b[201~",
    ]);
  });

  test("the same text with no key, as any paste, stays bracketed", async () => {
    const tab = await openTab();
    await tab.connect();
    await tab.output("\x1b[?2004h");

    tab.terminal.pasteKeys("show run\n");
    await settle();

    expect(pasted().map((each) => each.text)).toEqual([
      "\x1b[200~show run\r\x1b[201~",
    ]);
  });

  // #375: the Ctrl-U the user wrote in the mapping asks nothing on a lab
  // host; production still asks, and then the line goes unbracketed too.
  test("a Ctrl-U the user wrote asks nothing on a lab host", async () => {
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("\x15show ip int br\n", "F5");
    await settle();

    expect(question()).toBeNull();
    expect(pasted().map((each) => each.text)).toEqual(["\x15show ip int br\r"]);
  });

  test("on production it still asks, showing the control character", async () => {
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();
    await tab.output("\x1b[?2004h");

    tab.terminal.pasteKeys("\x15show ip int br\n", "F5");
    await settle();

    expect(question()).not.toBeNull();
    expect(document.querySelector("[data-paste-text]")!.textContent).toBe(
      "^Ushow ip int br\n",
    );
    expect(pasted()).toEqual([]);
    await answerQuestion("send");
    expect(pasted().map((each) => each.text)).toEqual(["\x15show ip int br\r"]);
  });

  test("the guard names the line as the device runs it", async () => {
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("\x15reload\n", "F5");
    await settle();

    expect(question()).not.toBeNull();
    expect(
      document.querySelector("[data-guarded-line='1']")?.textContent,
    ).toContain("reload");
    await answerQuestion("cancel");
    expect(pasted()).toEqual([]);
  });

  test("in the multi-send group the key goes with the text, for one plan", async () => {
    const grouped: [string, string | undefined][] = [];
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: (text, key) => {
        grouped.push([text, key]);
      },
    });
    await tab.connect();

    tab.terminal.pasteKeys("show version\n", "F5");

    expect(grouped).toEqual([["show version\n", "F5"]]);
    expect(shell.called("paste_plan")).toEqual([]);
  });

  test("a member's lines of a mapped key's group paste go unbracketed", async () => {
    const tab = await openTab({ groupSize: 2 });
    await tab.connect();
    await tab.output("\x1b[?2004h");

    await tab.terminal.pasteLines(
      ["show version\n"],
      0,
      "group-token",
      true,
      true,
    );
    await tab.terminal.pasteLines(["show run\n"], 0, "group-token-2", true);

    expect(
      sent()
        .filter((each) => each.origin === "group-paste")
        .map((each) => each.text),
    ).toEqual(["show version\r", "\x1b[200~show run\r\x1b[201~"]);
  });
});

describe("keys typed while a paste is planned (#376)", () => {
  /** The core's plan of `text`, answered when the test says. */
  function slowPlan() {
    const plans: Array<() => void> = [];
    shell.answer("paste_plan", (args) => {
      planned += 1;
      const token = `token-${planned}`;
      const text = args.text as string;
      const lines = text.split(/(?<=\n)/);
      return new Promise((resolve) =>
        plans.push(() =>
          resolve({
            lines,
            confirm:
              args.safety === null
                ? false
                : (args.safety as PasteSafety).environment === "production",
            lineDelayMs: 0,
            waitPromptSecs: 0,
            shown: text,
            controls: false,
            markerRemoved: false,
            unencodable: "",
            unencodableShown: "",
            guarded: [],
            mappedKey: args.key !== undefined,
            token,
          }),
        ),
      );
    });
    return {
      answer: async () => {
        plans.shift()!();
        await settle();
      },
    };
  }

  const inOrder = () =>
    sent()
      .filter((each) => each.origin === "typed" || each.origin === "pasted")
      .map((each) => each.text);

  test("a key typed before the paste's plan comes goes after the paste", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("term len 0\n", "F5");
    await settle();
    tab.terminal.typeKeys(["show "]);
    await settle();
    expect(inOrder()).toEqual([]);

    await core.answer();
    expect(inOrder()).toEqual(["term len 0\r", "show "]);
  });

  test("keys typed behind two pastes each go after the paste before them", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("term len 0\n", "F5");
    tab.terminal.typeKeys(["a"]);
    tab.terminal.pasteKeys("show clock\n", "F6");
    tab.terminal.typeKeys(["b"]);
    await settle();
    await core.answer();
    expect(inOrder()).toEqual(["term len 0\r", "a"]);
    await core.answer();
    expect(inOrder()).toEqual(["term len 0\r", "a", "show clock\r", "b"]);
  });

  test("a paste cancelled drops the keys held behind it and says so", async () => {
    const core = slowPlan();
    const tab = await openTab({ safety: PRODUCTION });
    await tab.connect();

    tab.terminal.pasteKeys("reload\n", "F5");
    await settle();
    tab.terminal.typeKeys(["y"]);
    await settle();
    await core.answer();
    expect(question()).not.toBeNull();
    await answerQuestion("cancel");

    expect(inOrder()).toEqual([]);
    expect(screenNow()).toContain(
      "--- not sent: a key typed while a paste was on its way",
    );
  });

  test("typing goes straight on once no paste is on its way", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("show clock\n", "F5");
    await settle();
    await core.answer();
    tab.terminal.typeKeys(["x"]);
    await settle();

    expect(inOrder()).toEqual(["show clock\r", "x"]);
  });

  test("in the group, a key waits until the paste is handed on when the tab gets none of it", async () => {
    let handOn = (_handed: HandedOn | null) => {};
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: () =>
        new Promise<HandedOn | null>((resolve) => {
          handOn = resolve;
        }),
    });
    await tab.connect();

    tab.terminal.pasteKeys("show clock\n", "F5");
    tab.terminal.typeKeys(["x"]);
    await settle();
    expect(inOrder()).toEqual([]);

    handOn({ token: "group", own: false });
    await settle();
    expect(inOrder()).toEqual(["x"]);
  });

  // Review of #376: the tab's own part comes by event, possibly after the
  // shell answered: its keys wait for that part's lines.
  test("in the group, a key waits for the tab's own part of the paste", async () => {
    let handOn = (_handed: HandedOn | null) => {};
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: () =>
        new Promise<HandedOn | null>((resolve) => {
          handOn = resolve;
        }),
    });
    await tab.connect();

    tab.terminal.pasteKeys("show clock\n", "F5");
    tab.terminal.typeKeys(["x"]);
    handOn({ token: "group", own: true });
    await settle();
    expect(sent().map((each) => each.text)).toEqual([]);

    await tab.terminal.pasteLines(["show clock\n"], 0, "group", true, true);
    await settle();
    expect(sent().map((each) => each.text)).toEqual(["show clock\r", "x"]);
  });

  // Review of #536: the tab's own part is sent, a slower member's is not.
  test("in the group, keys released while a member is still being sent the paste go nowhere after the one that stops it", async () => {
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: () => Promise.resolve({ token: "group", own: true }),
    });
    await tab.connect();
    // The core takes the first key as Stop, and any later one as typing.
    let running = true;
    shell.answer("session_input", (args) => {
      if (args.origin !== "typed" || !running) return SENT;
      running = false;
      return STOPPED;
    });

    tab.terminal.pasteKeys("conf t\nend\n", "F5");
    tab.terminal.typeKeys(["e", "x", "\r"]);
    await tab.terminal.pasteLines(["conf t\n", "end\n"], 0, "group");
    await settle();

    expect(sent().map((each) => each.text)).toEqual(["conf t\r", "end\r", "e"]);
    expect(screenNow()).toContain(
      "--- 3 keys not sent: the first one stopped a paste still being sent ---",
    );
    // What is typed next goes out.
    tab.terminal.typeKeys(["q"]);
    await settle();
    expect(sent().at(-1)!.text).toBe("q");
  });

  test("a group paste called off drops the keys behind it", async () => {
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: () => Promise.resolve(null),
    });
    await tab.connect();

    tab.terminal.pasteKeys("show clock\n", "F5");
    tab.terminal.typeKeys(["x"]);
    await settle();

    expect(sent()).toEqual([]);
    expect(screenNow()).toContain("--- not sent: a key typed");
  });

  // Review of #376: a key waits for the pastes before it, not after.
  test("F5, a key, F5 sends line, key, line", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("term len 0\n", "F5");
    tab.terminal.typeKeys(["x"]);
    tab.terminal.pasteKeys("show clock\n", "F6");
    await settle();
    await core.answer();
    expect(inOrder()).toEqual(["term len 0\r", "x"]);
    await core.answer();
    expect(inOrder()).toEqual(["term len 0\r", "x", "show clock\r"]);
  });

  test("keys held for a while are said on the terminal", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("show clock\n", "F5");
    tab.terminal.typeKeys(["x"]);
    await settle();
    expect(screenNow()).not.toContain("keys waiting for the paste");
    await new Promise((resolve) => setTimeout(resolve, 1200));
    expect(screenNow()).toContain("keys waiting for the paste");

    await core.answer();
    expect(inOrder()).toEqual(["show clock\r", "x"]);
  });

  test("Ctrl+C typed while keys wait cancels the paste still being planned", async () => {
    const core = slowPlan();
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("reload in 5\n", "F5");
    tab.terminal.typeKeys(["x"]);
    tab.terminal.typeKeys(["\x03"]);
    await settle();
    await core.answer();

    expect(inOrder()).toEqual([]);
    expect(shell.called("paste_forget")).toHaveLength(1);
    expect(screenNow()).toContain("Paste not sent: Ctrl+C was typed");
    expect(screenNow()).toContain("--- not sent: 2 keys typed");
  });

  // Re-review of #376: a line already written when Ctrl+C is held runs on
  // the device, so the Ctrl+C must reach it after the line.
  test("Ctrl+C held behind a line that was written anyway goes after it", async () => {
    const answers: Array<(answer: unknown) => void> = [];
    shell.answer("session_input", (args) =>
      args.origin === "pasted"
        ? new Promise((resolve) => answers.push(resolve))
        : SENT,
    );
    // The core had already handed the line on: the stop comes too late.
    shell.answer("paste_stop", () => {
      answers.splice(0).forEach((answer) => answer(SENT));
    });
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("show version\n", "F5");
    await settle();
    tab.terminal.typeKeys(["\x03"]);
    await settle();

    expect(inOrder()).toEqual(["show version\r", "\x03"]);
    expect(screenNow()).not.toContain("--- not sent:");
  });

  test("in the group, keys behind a paste whose own part never comes are dropped after a while", async () => {
    const tab = await openTab({
      groupSize: 2,
      ongrouppaste: () => Promise.resolve({ token: "lost", own: true }),
    });
    await tab.connect();
    // Only the tab's own timers: `settle` would wait on fake ones.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      tab.terminal.pasteKeys("show clock\n", "F5");
      tab.terminal.typeKeys(["x"]);
      await vi.advanceTimersByTimeAsync(1500);
      expect(screenNow()).toContain("--- keys waiting for the paste ---");
      expect(screenNow()).not.toContain("Ctrl+C cancels it");
      await vi.advanceTimersByTimeAsync(10_000);
      expect(screenNow()).toContain("--- not sent: a key typed");
    } finally {
      vi.useRealTimers();
    }
    await settle();
    expect(sent()).toEqual([]);
  });

  test("Ctrl+C typed while a pasted line is stuck stops it in the core", async () => {
    const answers: Array<(answer: unknown) => void> = [];
    shell.answer("session_input", (args) =>
      args.origin === "pasted"
        ? new Promise((resolve) => answers.push(resolve))
        : SENT,
    );
    shell.answer("paste_stop", () => {
      answers.splice(0).forEach((answer) => answer(STOPPED));
    });
    const tab = await openTab();
    await tab.connect();

    tab.terminal.pasteKeys("show version\n", "F5");
    await settle();
    expect(pasted()).toHaveLength(1);
    tab.terminal.typeKeys(["\x03"]);
    await settle();

    expect(shell.called("paste_stop")).toHaveLength(1);
    expect(sent().filter((each) => each.origin === "typed")).toEqual([]);
    expect(screenNow()).toContain("Paste stopped: 0 of 1 line was sent.");
  });
});

describe("a mapped Break (#101)", () => {
  /** What the terminal shows now, line by line. */
  const lines = () => {
    const xterm = (
      document.querySelector(".terminal") as unknown as {
        xterm: {
          buffer: {
            active: {
              length: number;
              getLine(i: number): { translateToString(t: boolean): string };
            };
          };
        };
      }
    ).xterm;
    const out: string[] = [];
    for (let i = 0; i < xterm.buffer.active.length; i++)
      out.push(xterm.buffer.active.getLine(i)!.translateToString(true));
    return out.join("\n");
  };

  for (const transport of ["telnet", "serial"]) {
    test(`on a ${transport} session sends Break`, async () => {
      const tab = await openTab({ transport });
      await tab.connect();

      expect(tab.terminal.sendBreakKey()).toBe(true);
      await settle();

      expect(shell.called("session_break").map((call) => call.args.id)).toEqual(
        [ID],
      );
      expect(lines()).not.toContain("no break");
    });
  }

  test("on an ssh session with no break sequence says so and sends nothing", async () => {
    const tab = await openTab();
    await tab.connect();

    expect(tab.terminal.sendBreakKey()).toBe(true);
    await settle();

    expect(shell.called("session_break")).toEqual([]);
    expect(lines()).toContain(
      "--- no break: the host sets no break sequence ---",
    );
    expect(tab.terminal.actions().map((action) => action.id)).not.toContain(
      "send-break",
    );
  });

  // The host's break sequence (#136), asked about before it is typed.
  const question = {
    digest: "d1",
    shown: "~B x",
    bytes: 4,
    production: true,
    cannotRemember: null as string | null,
  };
  const card = () => document.querySelector<HTMLElement>("[data-break-check]");
  const press = async (answer: string) => {
    await new Promise((done) => setTimeout(done, CARD_HOLD_MS + 50));
    const button = card()!.querySelector<HTMLButtonElement>(
      `[data-break-answer=${answer}]`,
    )!;
    button.dispatchEvent(
      new MouseEvent("mousedown", { bubbles: true, detail: 1 }),
    );
    button.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    await settle();
  };
  const approvals = () =>
    shell.called("session_break").map((call) => call.args.approval);

  test("over ssh shows the host's sequence first, and sends it once the user says yes", async () => {
    shell.answer("session_break", (args) =>
      args.approval === null ? question : null,
    );
    const tab = await openTab({ breakSequence: "~B x" });
    await tab.connect();
    const entry = tab.terminal
      .actions()
      .find((action) => action.id === "send-break")!;
    expect(entry.title).toContain("~B x");
    entry.run();
    await settle();
    expect(approvals()).toEqual([null]);
    expect(card()?.dataset.breakCheck).toBe("production");
    expect(card()?.querySelector("[data-break-text]")?.textContent).toBe(
      "~B␠x",
    );

    await press("cancel");
    expect(card()).toBeNull();
    expect(approvals()).toEqual([null]);

    entry.run();
    await settle();
    await press("always");
    expect(card()).toBeNull();
    expect(approvals()).toEqual([null, null, { digest: "d1", always: true }]);
  });

  test("a sequence that cannot be approved for good offers this tab only, and a refusal is said", async () => {
    shell.answer("session_break", (args) => {
      if (args.approval !== null) throw "the break sequence was not sent: no";
      return { ...question, cannotRemember: "it holds a line break" };
    });
    const tab = await openTab({ breakSequence: "~B x" });
    await tab.connect();
    tab.terminal.sendBreakKey();
    await settle();
    expect(card()?.querySelector("[data-break-answer=always]")).toBeNull();
    expect(card()?.textContent).toContain("it holds a line break");
    await press("tab");
    expect(approvals().at(-1)).toEqual({ digest: "d1", always: false });
    expect(lines()).toContain("--- the break sequence was not sent: no ---");
  });

  test("a reconnect takes the sequence the host sets by then", async () => {
    shell.answer("session_break", () => question);
    const records = [{ breakSequence: "~B x" }, {}];
    shell.answer("session_reconnect", () => ({
      consumer: 2,
      note: null,
      record: { ...opened(ID).record, ...records.shift() },
    }));
    const tab = await openTab();
    await tab.connect();
    const offered = () =>
      tab.terminal.actions().find((action) => action.id === "send-break");
    const again = async () => {
      tab.events.closed("the connection was lost");
      await settle();
      tab.press({ key: "Enter", code: "Enter", keyCode: 13 });
      await settle();
      const calls = shell.called("session_reconnect");
      const args = calls.at(-1)!.args as unknown as SessionChannels;
      sessionEvents(args).connected();
      await settle();
    };
    expect(offered()).toBeUndefined();
    await again();
    expect(offered()?.title).toContain("~B x");
    await again();
    expect(offered()).toBeUndefined();
  });

  test("with no connected session the key is not taken", async () => {
    const tab = await openTab();
    expect(tab.terminal.sendBreakKey()).toBe(false);
    await tab.connect();
    expect(shell.called("session_break")).toEqual([]);
  });
});

describe("a login key that signed with SHA-1 (#497)", () => {
  const marker = () =>
    document.querySelector<HTMLElement>("[data-legacy-crypto]");
  const modern = {
    jumpHost: null,
    keyExchange: "curve25519-sha256",
    hostKey: "ssh-ed25519",
    cipher: "aes256-ctr",
    mac: "hmac-sha2-256",
    legacy: [],
    sha1Login: null,
  };
  const connected = async (algorithms: unknown[]) => {
    const tab = await openTab();
    await tab.answerOpen();
    tab.events.algorithms(algorithms);
    tab.events.connected();
    await settle();
  };

  test("the marker shows with Legacy crypto off, and says what is coming", async () => {
    await connected([
      { ...modern, jumpHost: "bastion", sha1Login: "needsLegacyCrypto" },
      modern,
    ]);
    expect(marker()?.dataset.sha1Login).toBe("needsLegacyCrypto");
    expect(marker()?.title).toBe(
      "Outdated algorithms in use:\n" +
        "Jump host bastion: ssh-rsa (login key's signature)\n" +
        "A coming release will refuse this login unless Legacy crypto is on for it",
    );
  });

  test("under a policy it names the organisation, not the switch", async () => {
    await connected([{ ...modern, sha1Login: "notAllowed" }]);
    expect(marker()?.title).toContain(
      "your organisation does not allow outdated algorithms",
    );
    expect(marker()?.title).not.toContain("Legacy crypto is on");
  });

  test("with Legacy crypto on it is listed beside the others, with no warning", async () => {
    await connected([
      { ...modern, legacy: ["aes128-cbc"], sha1Login: "allowed" },
    ]);
    expect(marker()?.dataset.legacyCrypto).toBe("aes128-cbc");
    expect(marker()?.title).toBe(
      "Outdated algorithms in use:\n" +
        "This device: aes128-cbc, ssh-rsa (login key's signature)",
    );
  });

  test("a modern login has no marker", async () => {
    await connected([modern]);
    expect(marker()).toBeNull();
  });
});

describe("a login answered from the credential profile (#131)", () => {
  const marker = () =>
    document.querySelector<HTMLElement>("[data-login-answered]");

  test("the header says so, for this session only, and never the secret", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-login-answered", {
      id: ID + 1,
      answered: {
        profile: "lab",
        username: true,
        password: true,
        enable: false,
      },
    });
    await settle();
    expect(marker()).toBeNull();

    await shell.emit("session-login-answered", {
      id: ID,
      answered: {
        profile: "lab",
        username: true,
        password: false,
        enable: false,
      },
    });
    await settle();
    expect(marker()?.dataset.loginAnswered).toBe("username");
    await shell.emit("session-login-answered", {
      id: ID,
      answered: {
        profile: "lab",
        username: true,
        password: true,
        enable: false,
      },
    });
    await settle();
    expect(marker()?.dataset.loginAnswered).toBe("password");
    expect(marker()?.textContent?.trim()).toBe("Login answered");
    expect(marker()?.title).toContain("credential profile lab");
    // Enable mode entered with the profile's enable secret.
    await shell.emit("session-login-answered", {
      id: ID,
      answered: {
        profile: "lab",
        username: true,
        password: true,
        enable: true,
      },
    });
    await settle();
    expect(marker()?.dataset.loginAnswered).toBe("enable");
    expect(marker()?.textContent?.trim()).toBe("Login and enable answered");
    expect(marker()?.title).toContain("enable password question");

    // Gone once the connection is.
    tab.events.closed();
    await settle();
    expect(marker()).toBeNull();
  });
});

test("a tab opened with others says when they were asked for (#488)", async () => {
  const asked = Date.now() - 1500;
  await openTab({ together: asked });
  expect(shell.called("session_open")[0].args.together).toBe(asked);
});

describe("a session over a shared connection to a jump host (#125)", () => {
  const marker = () =>
    document.querySelector<HTMLElement>("[data-session-shared-jump]");
  const over = (id: number) =>
    shell.emit("session-shared-jumps", {
      id,
      jumps: [{ jumpHost: "bastion", user: "admin", since: 0 }],
    });

  test("the header says so once connected, though told before the session's id is known", async () => {
    const tab = await openTab();
    await over(ID + 1);
    await over(ID);
    await settle();
    expect(marker()).toBeNull();
    await tab.connect();
    expect(marker()?.dataset.sessionSharedJump).toBe("bastion");
    expect(marker()?.textContent?.trim()).toBe("shared connection");
    expect(marker()?.title).toContain("bastion as admin, logged in at");
    expect(shell.called("session_open")[0].args.restored).toBe(false);
    expect(shell.called("session_open")[0].args.together).toBeNull();

    // Its menu closes them, asking first.
    shell.answer("shared_jumps_in_use", () => ({
      connections: 1,
      sessions: 1,
      jobs: 0,
    }));
    tab.terminal
      .actions()
      .find((action) => action.id === "close-shared-jumps")!
      .run();
    await settle();
    expect(shell.called("shared_jumps_in_use")).toHaveLength(1);
    expect(shell.called("shared_jumps_close")).toHaveLength(0);

    // Gone with the connection; the next one is its own login.
    tab.events.closed();
    await settle();
    expect(marker()).toBeNull();
    shell.answer("session_reconnect", () => 2);
    tab.terminal
      .actions()
      .find((action) => action.id === "reconnect")!
      .run();
    await settle();
    const calls = shell.called("session_reconnect");
    const args = calls.at(-1)!.args as unknown as SessionChannels;
    sessionEvents(args).connected();
    await settle();
    expect(marker()).toBeNull();
    expect(
      tab.terminal.actions().some((each) => each.id === "close-shared-jumps"),
    ).toBe(false);
  });
});

describe("a ZMODEM offer (#135)", () => {
  const offer = () =>
    document.querySelector<HTMLElement>("[data-zmodem-offer]");
  const form = () => document.querySelector<HTMLElement>("[data-modem-form]");

  test("is asked, for this session only, and starts nothing by itself", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-zmodem-offer", {
      id: ID + 1,
      direction: "receive",
    });
    await settle();
    expect(offer()).toBeNull();

    await shell.emit("session-zmodem-offer", { id: ID, direction: "receive" });
    await settle();
    expect(offer()?.dataset.zmodemOffer).toBe("receive");
    expect(offer()?.textContent).toContain("sz");
    const started = () =>
      shell.calls.filter((call) => call.command === "session_transfer_start");
    expect(started()).toEqual([]);

    // Yes opens the form, set for ZMODEM; nothing is received until the user starts it there.
    offer()!.querySelector<HTMLButtonElement>("[data-zmodem-accept]")!.click();
    await settle();
    expect(offer()).toBeNull();
    expect(form()?.dataset.modemForm).toBe("receive");
    expect(
      form()!.querySelector<HTMLSelectElement>("[data-modem-protocol]")?.value,
    ).toBe("zmodem");
    expect(form()!.querySelector("[data-modem-resume]")).not.toBeNull();
    expect(started()).toEqual([]);
  });

  test("refused, the device is told to stop", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-zmodem-offer", { id: ID, direction: "send" });
    await settle();
    expect(offer()?.textContent).toContain("rz");
    offer()!.querySelector<HTMLButtonElement>("[data-zmodem-refuse]")!.click();
    await settle();
    expect(offer()).toBeNull();
    expect(
      shell.calls.filter((call) => call.command === "session_zmodem_refuse"),
    ).toEqual([expect.objectContaining({ args: { id: ID } })]);
  });

  test("its receive says what it takes, and sends those limits (#351)", async () => {
    shell.answer("plugin:dialog|open", () => "C:\\inbox");
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-zmodem-offer", { id: ID, direction: "receive" });
    await settle();
    offer()!.querySelector<HTMLButtonElement>("[data-zmodem-accept]")!.click();
    await settle();
    expect(form()!.querySelector("[data-modem-limits]")?.textContent).toContain(
      "100 files and 1.0 GiB",
    );
    form()!.querySelector<HTMLButtonElement>("[data-modem-choose]")!.click();
    await settle();
    form()!.querySelector<HTMLButtonElement>("[data-modem=start]")!.click();
    await settle();
    expect(shell.called("session_transfer_start")).toEqual([
      {
        command: "session_transfer_start",
        args: {
          id: ID,
          request: {
            protocol: "zmodem",
            action: { kind: "receive", path: "C:\\inbox" },
            resume: false,
            limits: { bytes: 1024 * 1024 * 1024, files: 100 },
          },
        },
      },
    ]);
  });

  test("closed by itself (the program is over), the bar goes", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-zmodem-offer", { id: ID, direction: "receive" });
    await settle();
    expect(offer()).not.toBeNull();
    // Another session's offer closing leaves this one.
    await shell.emit("session-zmodem-offer", { id: ID + 1, direction: null });
    await settle();
    expect(offer()).not.toBeNull();
    await shell.emit("session-zmodem-offer", { id: ID, direction: null });
    await settle();
    expect(offer()).toBeNull();
    // Nothing was refused: the device is not told anything.
    expect(
      shell.calls.filter((call) => call.command === "session_zmodem_refuse"),
    ).toEqual([]);
  });
});

// Behind a console server the same transfers run as on a serial line (#136).
describe("a file transfer from the session's menu", () => {
  const entries = (tab: Awaited<ReturnType<typeof openTab>>) =>
    tab.terminal
      .actions()
      .filter((action) => action.id.endsWith("-file"))
      .map((action) => action.id);

  for (const [transport, usual] of [
    ["serial", "xmodem1k"],
    ["telnet", "xmodem1k"],
    ["raw", "xmodem1k"],
    ["ssh", "zmodem"],
  ]) {
    test(`on a ${transport} session offers every protocol, ${usual} first`, async () => {
      const tab = await openTab({ transport });
      expect(entries(tab)).toEqual([]);
      await tab.connect();
      expect(entries(tab)).toEqual(["send-file", "receive-file"]);

      tab.terminal
        .actions()
        .find((action) => action.id === "send-file")!
        .run();
      await settle();
      const choice = document.querySelector<HTMLSelectElement>(
        "[data-modem-form=send] [data-modem-protocol]",
      )!;
      expect(choice.value).toBe(usual);
      expect([...choice.options].map((option) => option.value)).toEqual([
        "xmodem1k",
        "xmodemCrc",
        "xmodem",
        "ymodem",
        "zmodem",
      ]);
    });
  }

  test("is not offered in a local shell", async () => {
    const tab = await openTab({ transport: "local" });
    await tab.connect();
    expect(entries(tab)).toEqual([]);
  });
});

// A ZMODEM receive that reached its limits asks before more (#351): the
// question holds the device's next file; the answer goes to the core.
describe("a ZMODEM receive's question", () => {
  const status = (extra: Record<string, unknown>) => ({
    direction: "receive",
    protocol: "zmodem",
    state: { kind: "running" },
    file: null,
    fileBytes: 0,
    fileSize: null,
    filesDone: 1,
    filesTotal: null,
    bytes: 10,
    blocks: 1,
    retries: 0,
    saved: ["C:\\inbox\\a.txt"],
    skipped: ["../b: a path, not a plain file name"],
    filesSkipped: 1,
    kept: [],
    limits: { bytes: 1024, files: 2, keepFree: 16 },
    announced: { files: 4, bytes: 40 },
    question: null,
    ...extra,
  });
  const question = () =>
    document.querySelector<HTMLElement>("[data-transfer-question]");

  test("is asked with yes and no, each answer naming its question", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-transfer", {
      id: ID,
      status: status({ question: { kind: "moreFiles", id: 7, files: 2 } }),
    });
    await settle();
    expect(question()?.dataset.transferQuestion).toBe("moreFiles");
    expect(question()?.textContent).toContain("2 files");
    // Held for a moment: a click meanwhile answers nothing.
    expect(question()?.dataset.cardHeld).toBeDefined();
    question()!
      .querySelector<HTMLButtonElement>("[data-transfer-answer=yes]")!
      .click();
    await settle();
    expect(shell.called("session_transfer_answer")).toEqual([]);
    await pastCardHold();
    const yes = question()!.querySelector<HTMLButtonElement>(
      "[data-transfer-answer=yes]",
    )!;
    yes.dispatchEvent(
      new MouseEvent("mousedown", { bubbles: true, detail: 1 }),
    );
    yes.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    await settle();
    expect(shell.called("session_transfer_answer")).toEqual([
      {
        command: "session_transfer_answer",
        args: { id: ID, question: 7, yes: true },
      },
    ]);

    // The next question is a new card, held again.
    await shell.emit("session-transfer", {
      id: ID,
      status: status({
        question: {
          kind: "larger",
          id: 8,
          file: "big.bin",
          size: 4096,
          left: 1024,
        },
      }),
    });
    await settle();
    expect(question()?.dataset.transferQuestion).toBe("larger");
    expect(question()?.dataset.cardHeld).toBeDefined();
    expect(question()?.textContent).toContain("big.bin is 4.0 KiB");
    await pastCardHold();
    const no = question()!.querySelector<HTMLButtonElement>(
      "[data-transfer-answer=no]",
    )!;
    no.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, detail: 1 }));
    no.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    await settle();
    expect(shell.called("session_transfer_answer").at(-1)).toEqual({
      command: "session_transfer_answer",
      args: { id: ID, question: 8, yes: false },
    });

    // Answered (or ended): the question goes.
    await shell.emit("session-transfer", { id: ID, status: status({}) });
    await settle();
    expect(question()).toBeNull();
    expect(
      document.querySelector("[data-transfer-text]")?.textContent,
    ).toContain("(file 3 of 4)");
  });

  test("YMODEM, which cannot skip a file, offers to stop instead (#136)", async () => {
    const tab = await openTab();
    await tab.connect();
    const larger = {
      question: {
        kind: "larger",
        id: 9,
        file: "big.bin",
        size: 4096,
        left: 1024,
      },
    };
    const no = () =>
      question()
        ?.querySelector("[data-transfer-answer=no]")
        ?.textContent?.trim();
    await shell.emit("session-transfer", { id: ID, status: status(larger) });
    await settle();
    expect(no()).toBe("Skip it");
    await shell.emit("session-transfer", {
      id: ID,
      status: status({ ...larger, protocol: "ymodem" }),
    });
    await settle();
    expect(no()).toBe("Stop here");
  });

  test("the end counts every skipped file, past those listed", async () => {
    const tab = await openTab();
    await tab.connect();
    await shell.emit("session-transfer", {
      id: ID,
      status: status({ state: { kind: "done" }, filesSkipped: 130 }),
    });
    await settle();
    const text = document.querySelector("[data-transfer-text]")?.textContent;
    expect(text).toContain("skipped 130 files: ../b");
    expect(text).toContain("and 129 more");
    expect(question()).toBeNull();
  });
});

// "Record…" on a session (#162): the header says it records, with Stop and
// Discard; Stop hands the core's steps to the window. Recording changes
// nothing that is sent: the core only watches.
describe("recording a session", () => {
  const STEPS = {
    steps: [
      {
        send: "show version",
        wait: { kind: "prompt" },
        timeoutSecs: null,
        condition: null,
        capture: [],
      },
    ],
    answers: [],
    stops: [],
    timeoutSecs: 30,
  };
  const MADE = { steps: STEPS, notes: [] };
  const action = (tab: Awaited<ReturnType<typeof openTab>>, id: string) =>
    tab.terminal.actions().find((each) => each.id === id);
  const marker = () => document.querySelector("[data-recording]");

  test("is not offered without a place for its steps", async () => {
    const tab = await openTab();
    await tab.connect();
    expect(action(tab, "record")).toBeUndefined();
  });

  test("shows in the header while it records, and Stop hands over its steps", async () => {
    const recorded = vi.fn();
    shell.answer("session_record_stop", () => MADE);
    const tab = await openTab({ onrecorded: recorded });
    // Not before the session is connected.
    expect(action(tab, "record")).toBeUndefined();
    await tab.connect();
    expect(marker()).toBeNull();

    action(tab, "record")!.run();
    await settle();
    expect(shell.called("session_record_start")).toEqual([
      { command: "session_record_start", args: { id: ID } },
    ]);
    expect(marker()?.textContent).toContain("Recording");
    expect(action(tab, "record")).toBeUndefined();
    expect(action(tab, "record-stop")).toBeDefined();
    // It cannot move to another window while it records.
    expect(tab.terminal.moveRefusal()).toContain("recorded");

    // Typing goes to the session as ever: recording sends nothing itself.
    const before = sent().length;
    document.querySelector<HTMLButtonElement>("[data-recording-stop]")!.click();
    await settle();
    expect(sent()).toHaveLength(before);
    expect(shell.called("session_record_stop")).toHaveLength(1);
    expect(recorded).toHaveBeenCalledWith(MADE);
    expect(marker()).toBeNull();
    expect(action(tab, "record")).toBeDefined();
  });

  test("Discard keeps nothing and opens nothing", async () => {
    const recorded = vi.fn();
    shell.answer("session_record_discard", () => true);
    const tab = await openTab({ onrecorded: recorded });
    await tab.connect();
    action(tab, "record")!.run();
    await settle();
    document
      .querySelector<HTMLButtonElement>("[data-recording-discard]")!
      .click();
    await settle();
    expect(shell.called("session_record_discard")).toEqual([
      { command: "session_record_discard", args: { id: ID } },
    ]);
    expect(shell.called("session_record_stop")).toHaveLength(0);
    expect(recorded).not.toHaveBeenCalled();
    expect(marker()).toBeNull();
  });

  test("a recording with no line opens nothing", async () => {
    const recorded = vi.fn();
    shell.answer("session_record_stop", () => ({
      steps: { ...STEPS, steps: [] },
      notes: [],
    }));
    const tab = await openTab({ onrecorded: recorded });
    await tab.connect();
    action(tab, "record")!.run();
    await settle();
    action(tab, "record-stop")!.run();
    await settle();
    expect(recorded).not.toHaveBeenCalled();
    expect(marker()).toBeNull();
  });

  test("a recording the core refuses does not show as one", async () => {
    shell.answer("session_record_start", () => {
      throw new Error("the session is not connected");
    });
    const tab = await openTab({ onrecorded: () => {} });
    await tab.connect();
    action(tab, "record")!.run();
    await settle();
    expect(marker()).toBeNull();
  });
});

// Local echo on (#357): the header says the app itself shows what is typed.
test("the header says when local echo is on", async () => {
  const echoing = await openTab({ transport: "telnet", localEcho: true });
  await echoing.connect();
  const marker = document.querySelector<HTMLElement>("[data-local-echo]");
  expect(marker?.textContent?.trim()).toBe("Local echo");
  expect(marker?.title).toContain("password");
  unmount(component!);
  component = null;
  document.body.innerHTML = "";

  const plain = await openTab({ transport: "telnet" });
  await plain.connect();
  expect(document.querySelector("[data-local-echo]")).toBeNull();
});
