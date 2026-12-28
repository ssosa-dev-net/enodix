// The multi-send group's pastes (`groupPaste.ts`, #87, #123): planned for
// every member, asked once, and sent to the members as they are when it
// is sent. A group that changes while the question is open gets nothing.

import { beforeEach, describe, expect, test } from "vitest";
import {
  GroupPaste,
  type GroupMember,
  type GroupPasteHooks,
  type GroupPasteQuestion,
  type MemberTerminal,
} from "./groupPaste";
import { fakeShell, pending, settle, type FakeShell } from "../test/shell";

const SAFE = {
  environment: null,
  lineDelayMs: 0,
  waitPromptSecs: 0,
  encoding: "utf-8",
};
const PRODUCTION = {
  environment: "production",
  lineDelayMs: 50,
  waitPromptSecs: 0,
  encoding: "utf-8",
} as const;

function member(tab: number, session: number, name: string): GroupMember {
  return {
    window: 0,
    tab,
    session,
    name,
    safety: tab === 2 ? PRODUCTION : SAFE,
    host: name,
    connected: true,
  };
}

const MEMBERS = [member(1, 11, "edge-1"), member(2, 12, "core-1")];

let shell: FakeShell;
/** The group's revision as the shell has it. */
let revision: number;

beforeEach(() => {
  shell = fakeShell();
  // The core takes the yes for a plan it still has (#116).
  shell.answer("paste_approve", () => true);
  revision = 4;
  shell.answer("group_members", () => ({ revision, members: MEMBERS }));
  // As the core plans it: a line per line, asked first (a production
  // member is in the group).
  // The core takes each member's safety from its own record of the
  // session (#116): here, as `MEMBERS` says.
  shell.answer("paste_plan_group", (args) => {
    const members = args.members as { session: number; text: string }[];
    return {
      members: members.map(({ session, text }) => ({
        lines: text.split(/(?<=\n)/),
        confirm: true,
        lineDelayMs:
          MEMBERS.find((each) => each.session === session)?.safety
            .lineDelayMs ?? 0,
        shown: text,
        controls: false,
        markerRemoved: false,
        unencodable: "",
        unencodableShown: "",
        guarded: [],
      })),
      confirm: true,
      environment: "production",
      // The core plans at the group's revision as it has it.
      token: `token-${revision}`,
    };
  });
  shell.answer("group_paste_check", (args) => {
    if (args.revision !== revision)
      throw "the multi-send group changed: a tab left";
  });
  shell.answer("group_paste_send", (args) => {
    if (args.revision !== revision)
      throw "the multi-send group changed: a tab left";
  });
});

/** A window's group pastes, with each question kept for the test to
 * answer, and every failure said. */
function pastingWindow() {
  const questions: {
    tab: number;
    question: GroupPasteQuestion;
    answer: (send: boolean) => void;
  }[] = [];
  const failures: unknown[] = [];
  let withdrawn = 0;
  const lines: {
    session: number;
    lines: string[];
    token: string;
    mappedKey?: true;
  }[] = [];
  const terminal = (session: number): MemberTerminal => ({
    sessionId: () => session,
    pasteLines: async (sent, _delay, token, _group, mappedKey) =>
      void lines.push({
        session,
        lines: sent,
        token,
        ...(mappedKey ? { mappedKey: true as const } : {}),
      }),
  });
  const hooks: GroupPasteHooks = {
    terminals: { 1: terminal(11), 2: terminal(12) },
    ready: () => true,
    ask: (tab, question) => {
      const answer = pending<boolean>();
      questions.push({ tab, question, answer: answer.resolve });
      return answer.promise;
    },
    withdraw: () => {
      withdrawn += 1;
      // Closed as Cancel closes it.
      questions.at(-1)?.answer(false);
    },
    failed: (reason) => failures.push(reason),
  };
  return {
    paste: new GroupPaste(hooks),
    questions,
    failures,
    lines,
    withdrawn: () => withdrawn,
  };
}

describe("a group paste", () => {
  test("is asked once, for every member, then sent to each", async () => {
    const { paste, questions } = pastingWindow();
    paste.groupChanged(revision);
    paste.paste(1, "conf t\nend\n");
    await settle();
    expect(questions).toHaveLength(1);
    expect(questions[0].tab).toBe(1);
    expect(questions[0].question.members.map((each) => each.name)).toEqual([
      "edge-1",
      "core-1",
    ]);
    // Nothing went anywhere before the answer.
    expect(shell.called("group_paste_send")).toEqual([]);

    questions[0].answer(true);
    await settle();
    expect(shell.called("group_paste_send").map((call) => call.args)).toEqual([
      {
        tab: 1,
        revision: 4,
        members: [
          { session: 11, lines: ["conf t\n", "end\n"], lineDelayMs: 0 },
          { session: 12, lines: ["conf t\n", "end\n"], lineDelayMs: 50 },
        ],
        token: "token-4",
      },
    ]);
    // Planned for the members' sessions in the tab pasted in; the yes
    // approves the plan's token before anything is sent (#116).
    expect(shell.called("paste_plan_group")[0].args).toEqual({
      tab: 1,
      members: [
        { session: 11, text: "conf t\nend\n" },
        { session: 12, text: "conf t\nend\n" },
      ],
    });
    expect(shell.called("paste_approve").map((call) => call.args)).toEqual([
      { token: "token-4" },
    ]);
  });

  test("a member's part with no terminal here is told to the core as over (#536)", async () => {
    const { lines, failures } = pastingWindow();
    const part = (tab: number, session: number) =>
      shell.emit("group-paste-lines", {
        tab,
        session,
        lines: ["conf t\n", "end\n"],
        lineDelayMs: 0,
        token: "token-4",
      });
    const over = () => shell.called("paste_part_over").map((call) => call.args);
    await part(1, 11);
    await settle();
    expect(lines.map((each) => each.session)).toEqual([11]);
    expect(over()).toEqual([]);
    // One with no terminal here (it moved away): nothing of it is coming.
    await part(3, 13);
    await settle();
    expect(failures).toHaveLength(1);
    expect(over()).toEqual([{ token: "token-4", session: 13 }]);
  });

  test("answered Cancel sends nothing", async () => {
    const { paste, questions, failures } = pastingWindow();
    paste.paste(1, "reload\n");
    await settle();
    questions[0].answer(false);
    await settle();
    expect(shell.called("group_paste_send")).toEqual([]);
    expect(failures).toEqual([]);
  });

  test("a group that changes while it is asked sends nothing", async () => {
    const { paste, questions, failures, withdrawn } = pastingWindow();
    paste.groupChanged(revision);
    paste.paste(1, "reload\n");
    await settle();
    expect(questions).toHaveLength(1);

    // A tab leaves the group: this window is shown the newer layout.
    revision = 5;
    paste.groupChanged(revision);
    await settle();
    expect(withdrawn()).toBe(1);
    expect(shell.called("group_paste_send")).toEqual([]);
    // Called off, and the user is told why.
    expect(failures).toEqual(["the multi-send group changed: a tab left"]);
  });

  test("a yes given after the group changed sends nothing", async () => {
    let withdrawals = 0;
    const questions: ((send: boolean) => void)[] = [];
    const failures: unknown[] = [];
    // A window whose question stays open after the change (it answers on
    // its own time).
    const terminal = (session: number): MemberTerminal => ({
      sessionId: () => session,
      pasteLines: async () => {},
    });
    const paste = new GroupPaste({
      terminals: { 1: terminal(11), 2: terminal(12) },
      ready: () => true,
      ask: () => {
        const answer = pending<boolean>();
        questions.push(answer.resolve);
        return answer.promise;
      },
      withdraw: () => (withdrawals += 1),
      failed: (reason) => failures.push(reason),
    });
    paste.paste(1, "reload\n");
    await settle();
    revision = 5;
    paste.groupChanged(revision);
    questions[0](true);
    await settle();
    expect(withdrawals).toBe(1);
    expect(shell.called("group_paste_send")).toEqual([]);
    expect(failures).toHaveLength(1);
  });

  test("a change seen before it is asked: never asked, nothing sent", async () => {
    const { paste, questions, failures } = pastingWindow();
    const planned = pending<unknown>();
    shell.answer("paste_plan_group", () => planned.promise);
    paste.paste(1, "reload\n");
    await settle();
    // The members were read at revision 4; the group changes while the
    // core plans the paste.
    revision = 5;
    paste.groupChanged(revision);
    planned.resolve({
      members: MEMBERS.map(() => ({
        lines: ["reload\n"],
        confirm: true,
        lineDelayMs: 0,
        shown: "reload\n",
        controls: false,
        markerRemoved: false,
        unencodable: "",
        unencodableShown: "",
        guarded: [],
      })),
      confirm: true,
      environment: "production",
    });
    await settle();
    expect(questions).toEqual([]);
    expect(shell.called("group_paste_send")).toEqual([]);
    expect(failures).toHaveLength(1);
  });

  test("a change the window has not seen yet is refused by the shell", async () => {
    const { paste, questions, failures } = pastingWindow();
    paste.paste(1, "reload\n");
    await settle();
    // The shell's group moved on; this window's layout did not yet.
    revision = 5;
    questions[0].answer(true);
    await settle();
    // Sent at revision 4 and refused whole: no member got a line.
    expect(shell.called("group_paste_send")).toHaveLength(1);
    expect(failures).toEqual(["the multi-send group changed: a tab left"]);
  });

  test("the question shows the core's text, not the lines joined", async () => {
    // Where the two differ (a carriage return, a control character) the
    // card must draw what the core says to show.
    shell.answer("paste_plan_group", (args) => {
      const members = args.members as { session: number; text: string }[];
      return {
        members: members.map(({ text }) => ({
          lines: text.split(/(?<=\n)/),
          confirm: true,
          lineDelayMs: 0,
          shown: "show ver^M\nreload",
          controls: true,
          markerRemoved: false,
          unencodable: "",
          unencodableShown: "",
          guarded: [],
        })),
        confirm: true,
        environment: "production",
        token: "token",
      };
    });
    const { paste, questions } = pastingWindow();
    paste.paste(1, "show ver\rreload");
    await settle();
    expect(questions).toHaveLength(1);
    expect(questions[0].question.text).toBe("show ver^M\nreload");
    expect(questions[0].question.controls).toBe(true);
    expect(
      questions[0].question.members.every((member) => member.text === null),
    ).toBe(true);
  });

  test("a member whose encoding lacks a character gets nothing, nor does any other", async () => {
    // The core names the characters its device cannot hold (it would send
    // each as `?`, the help key): the paste is refused whole.
    shell.answer("paste_plan_group", (args) => {
      const members = args.members as { text: string; safety: typeof SAFE }[];
      return {
        members: members.map(({ text }, index) => ({
          lines: text.split(/(?<=\n)/),
          confirm: false,
          lineDelayMs: 0,
          shown: text,
          controls: false,
          markerRemoved: false,
          unencodable: index === 1 ? "200b" : "",
          unencodableShown: index === 1 ? "U+200B" : "",
          guarded: [],
        })),
        confirm: false,
        environment: null,
        token: "refused-plan",
      };
    });
    const { paste, questions, failures } = pastingWindow();
    paste.paste(1, "description \u20ac\u65e5\n");
    await settle();
    expect(questions).toEqual([]);
    expect(shell.called("group_paste_send")).toEqual([]);
    expect(failures).toHaveLength(1);
    expect(String(failures[0])).toContain("core-1");
    expect(String(failures[0])).toContain("U+200B");
    expect(shell.called("paste_forget").map(({ args }) => args)).toEqual([
      { token: "refused-plan" },
    ]);
    expect(String(failures[0])).not.toContain("​");
  });

  test("pastes go one at a time, in order", async () => {
    const { paste, questions } = pastingWindow();
    paste.paste(1, "first\n");
    paste.paste(1, "second\n");
    await settle();
    // The second is not asked about while the first is.
    expect(questions).toHaveLength(1);
    questions[0].answer(true);
    await settle();
    expect(questions).toHaveLength(2);
    expect(questions[1].question.text).toBe("second\n");
  });

  test("a member's lines from any window go through its own terminal", async () => {
    const { lines, failures } = pastingWindow();
    await settle();
    await shell.emit("group-paste-lines", {
      tab: 2,
      session: 12,
      lines: ["show run\n"],
      lineDelayMs: 50,
    });
    // One that moved to another of this window's tabs is found there.
    await shell.emit("group-paste-lines", {
      tab: 9,
      session: 11,
      lines: ["show clock\n"],
      lineDelayMs: 0,
    });
    // One no longer in this window is said, not sent elsewhere.
    await shell.emit("group-paste-lines", {
      tab: 3,
      session: 13,
      lines: ["reload\n"],
      lineDelayMs: 0,
    });
    await settle();
    expect(lines).toEqual([
      { session: 12, lines: ["show run\n"] },
      { session: 11, lines: ["show clock\n"] },
    ]);
    expect(failures).toHaveLength(1);
  });
});

describe("a mapped key's line in the group (#374, #375, #376)", () => {
  test("is planned once for every member with its key, for the core to find it", async () => {
    const { paste, questions } = pastingWindow();
    paste.groupChanged(revision);
    const handed = paste.paste(1, "show clock\n", "F5");
    await settle();
    expect(
      shell.called("paste_plan_group").map((call) => call.args.key),
    ).toEqual(["F5"]);
    expect(questions).toHaveLength(1);
    questions[0].answer(true);
    // Handed on, with the token its parts go out with; the tab pasted in
    // is a member, so its own part comes too.
    expect(await handed).toEqual({ token: `token-${revision}`, own: true });
    expect(shell.called("group_paste_send")).toHaveLength(1);
  });

  test("says when it was not handed on: cancelled (#376)", async () => {
    const { paste, questions } = pastingWindow();
    paste.groupChanged(revision);
    const handed = paste.paste(1, "show clock\n", "F5");
    await settle();
    questions[0].answer(false);
    expect(await handed).toBeNull();
    expect(shell.called("group_paste_send")).toEqual([]);
  });

  test("each member's lines go unbracketed when the core says it is a mapped key's", async () => {
    const { lines } = pastingWindow();
    await settle();
    await shell.emit("group-paste-lines", {
      tab: 1,
      session: 11,
      lines: ["show clock\n"],
      lineDelayMs: 0,
      token: "t",
      mappedKey: true,
    });
    await shell.emit("group-paste-lines", {
      tab: 2,
      session: 12,
      lines: ["show run\n"],
      lineDelayMs: 0,
      token: "u",
    });
    await settle();
    expect(lines).toEqual([
      { session: 11, lines: ["show clock\n"], token: "t", mappedKey: true },
      { session: 12, lines: ["show run\n"], token: "u" },
    ]);
  });
});

describe("a paste to the sessions shown (the command window, #119)", () => {
  const SHOWN = [
    { tab: 1, session: 11, name: "edge-1", safety: SAFE },
    { tab: 2, session: 12, name: "core-1", safety: PRODUCTION },
  ];

  /** The core's plan for sessions that are not the group: one token, asked
   * when `ask`, a line per line. */
  function plansSessions(ask: boolean) {
    shell.answer("paste_plan_sessions", (args) => {
      const members = args.members as { session: number; text: string }[];
      return {
        members: members.map(({ text }) => ({
          lines: text.split(/(?<=\n)/),
          confirm: ask,
          lineDelayMs: 0,
          shown: text,
          controls: false,
          markerRemoved: false,
          unencodable: "",
          unencodableShown: "",
          guarded: [],
        })),
        confirm: ask,
        environment: ask ? "production" : null,
        token: "shown-1",
      };
    });
  }

  function window_() {
    const questions: {
      tab: number;
      question: GroupPasteQuestion;
      answer: (send: boolean) => void;
    }[] = [];
    const failures: unknown[] = [];
    const shownFailures: unknown[] = [];
    const sent: {
      session: number;
      lines: string[];
      token: string;
      group: boolean | undefined;
    }[] = [];
    const terminal = (session: number): MemberTerminal => ({
      sessionId: () => session,
      pasteLines: async (lines, _delay, token, group) =>
        void sent.push({ session, lines, token, group }),
    });
    const paste = new GroupPaste({
      terminals: { 1: terminal(11), 2: terminal(12) },
      ready: () => true,
      ask: (tab, question) => {
        const answer = pending<boolean>();
        questions.push({ tab, question, answer: answer.resolve });
        return answer.promise;
      },
      withdraw: () => {},
      failed: (reason) => failures.push(reason),
      failedShown: (reason) => shownFailures.push(reason),
    });
    return { paste, questions, failures, shownFailures, sent };
  }

  test("is planned by the core for all of them, asked once, then sent to each alone", async () => {
    plansSessions(true);
    const { paste, questions, sent } = window_();
    paste.pasteShown(1, SHOWN, "reload\n");
    await settle();
    expect(shell.called("paste_plan_sessions")[0].args).toEqual({
      members: [
        { session: 11, text: "reload\n" },
        { session: 12, text: "reload\n" },
      ],
    });
    expect(questions).toHaveLength(1);
    expect(questions[0].question.scope).toBe("shown");
    expect(questions[0].question.environment).toBe("production");
    expect(questions[0].question.members.map((each) => each.name)).toEqual([
      "edge-1",
      "core-1",
    ]);
    // Nothing went anywhere, and nothing was approved, before the answer.
    expect(sent).toEqual([]);
    expect(shell.called("paste_approve")).toEqual([]);

    questions[0].answer(true);
    await settle();
    expect(shell.called("paste_approve").map((call) => call.args)).toEqual([
      { token: "shown-1" },
    ]);
    // Each session's lines through its own terminal, as a paste of its own
    // (`group` false), never through the group's send.
    expect(sent).toEqual([
      { session: 11, lines: ["reload\n"], token: "shown-1", group: false },
      { session: 12, lines: ["reload\n"], token: "shown-1", group: false },
    ]);
    expect(shell.called("group_paste_send")).toEqual([]);
    expect(shell.called("group_members")).toEqual([]);
  });

  test("answered Cancel sends nothing and forgets the plan", async () => {
    plansSessions(true);
    const { paste, questions, sent, shownFailures } = window_();
    shell.answer("paste_forget", () => undefined);
    paste.pasteShown(1, SHOWN, "reload\n");
    await settle();
    questions[0].answer(false);
    await settle();
    expect(sent).toEqual([]);
    expect(shownFailures).toEqual([]);
    expect(shell.called("paste_forget").map((call) => call.args)).toEqual([
      { token: "shown-1" },
    ]);
  });

  test("a plan that does not ask is sent at once", async () => {
    plansSessions(false);
    const { paste, questions, sent } = window_();
    paste.pasteShown(1, SHOWN, "show clock\n");
    await settle();
    expect(questions).toEqual([]);
    expect(shell.called("paste_approve")).toEqual([]);
    expect(sent.map((each) => each.session)).toEqual([11, 12]);
  });

  test("a yes the core does not take sends nothing", async () => {
    plansSessions(true);
    shell.answer("paste_approve", () => false);
    const { paste, questions, sent, shownFailures, failures } = window_();
    paste.pasteShown(1, SHOWN, "reload\n");
    await settle();
    questions[0].answer(true);
    await settle();
    expect(sent).toEqual([]);
    // Said as the shown sessions', not the group's.
    expect(shownFailures).toHaveLength(1);
    expect(failures).toEqual([]);
  });

  test("a session whose encoding cannot hold the text stops the whole paste", async () => {
    shell.answer("paste_plan_sessions", () => ({
      members: [
        {
          lines: ["x\n"],
          confirm: false,
          lineDelayMs: 0,
          shown: "x\n",
          controls: false,
          markerRemoved: false,
          unencodable: "€",
          unencodableShown: "€ (U+20AC)",
          guarded: [],
        },
        {
          lines: ["x\n"],
          confirm: false,
          lineDelayMs: 0,
          shown: "x\n",
          controls: false,
          markerRemoved: false,
          unencodable: "",
          unencodableShown: "",
          guarded: [],
        },
      ],
      confirm: false,
      environment: null,
      token: "shown-2",
    }));
    const { paste, sent, shownFailures } = window_();
    paste.pasteShown(1, SHOWN, "x\n");
    await settle();
    expect(sent).toEqual([]);
    expect(shownFailures).toEqual([
      "edge-1's encoding cannot hold € (U+20AC), so nothing was pasted",
    ]);
  });

  test("sessions with no terminal here or no connection are left out, and none left is said", async () => {
    plansSessions(false);
    const { paste, sent, shownFailures } = window_();
    paste.pasteShown(
      1,
      [...SHOWN, { tab: 3, session: 13, name: "gone", safety: SAFE }],
      "show clock\n",
    );
    await settle();
    expect(shell.called("paste_plan_sessions")[0].args).toEqual({
      members: [
        { session: 11, text: "show clock\n" },
        { session: 12, text: "show clock\n" },
      ],
    });
    expect(sent).toHaveLength(2);

    paste.pasteShown(
      3,
      [{ tab: 3, session: 13, name: "gone", safety: SAFE }],
      "x\n",
    );
    await settle();
    expect(shownFailures).toHaveLength(1);
  });
});
