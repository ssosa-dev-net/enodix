// The multi-send group's pastes across windows (#87). Typed keys fan out
// in the shell; a paste (or a group snippet) is planned in the window it
// was pasted in, for every member wherever it is, and confirmed once
// there. Then each member's lines go through that member's own terminal
// (its bracketed paste, its line delay, stopping when its session ends or
// it leaves the group), through the shell (`group_paste_send` →
// `group-paste-lines`) to the window showing it, this one included.
// Nothing is sent twice, and nothing goes through the fan-out.
//
// One rule in every window (#123): a group paste goes to the members as
// they are when it is sent. The members come with the group's revision;
// the question shows them, and closes when the group changes (a tab joins
// or leaves, a member closes, the group ends), the paste called off and
// the reason said. The shell refuses the same at sending, so a change
// this window has not seen yet calls it off too: never sent to a tab that
// has left.

import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Layout, TabId } from "./layout";
import {
  approvePaste,
  controlLinesOf,
  forgetPaste,
  guardedLines,
  pastePartOver,
  planGroupPaste,
  planSessionsPaste,
  type ShownControlLine,
  type GuardedLine,
} from "./paste";
import type { PasteMember } from "./PasteConfirm.svelte";
import type { Environment, PasteSafety } from "./workspace";
import { expandSnippetForGroup } from "./workspace";
import { MAIN_WINDOW_ID, thisSessionWindow } from "./windows";
import type { WorkspaceRoot } from "./madeFor";

/** A member of the group as the pasting window sees it, from the app's
 * record of its session, whichever window shows it. */
export interface GroupMember {
  window: number;
  tab: TabId;
  session: number;
  name: string;
  /** What applies to its pastes (its host's as the workspace sets it
   * now, else as it opened). */
  safety: PasteSafety;
  /** Its host in the open workspace, for snippet values. */
  host: string | null;
  connected: boolean;
}

/** Who a paste goes to, and the group's revision they were read at. */
export interface GroupMembers {
  revision: number;
  members: GroupMember[];
}

/** Where a paste in this window's tab `tab` goes: every member, the one
 * pasted in first. Refused, with the reason, when `tab` is no longer a
 * member (the paste is called off). */
export function groupMembers(tab: TabId) {
  return invoke<GroupMembers>("group_members", { tab });
}

/** What applies to the pastes of the session `id`, as for a member. */
export function sessionSafety(id: number) {
  return invoke<PasteSafety>("session_safety", { id });
}

/** A member's lines of a confirmed group paste, sent to its window. */
export interface GroupPasteLines {
  tab: TabId;
  session: number;
  lines: string[];
  lineDelayMs: number;
  /** The group plan's token, which the lines go out with (#116). */
  token: string;
  /** The plan is a mapped key's, as the core says (#374): the lines go
   * out without the bracketed-paste markers. */
  mappedKey?: boolean;
}

/** Calls `handler` with each member's lines another window sends to one of
 * this window's terminals. */
export function onGroupPasteLines(
  handler: (lines: GroupPasteLines) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<GroupPasteLines>(
    "group-paste-lines",
    (event) => handler(event.payload),
  );
}

/** Calls `handler` with this window's layout whenever the group changed
 * in any window. */
export function onLayoutChanged(
  handler: (layout: Layout) => void,
): Promise<UnlistenFn> {
  return getCurrentWebviewWindow().listen<Layout>("layout-changed", (event) =>
    handler(event.payload),
  );
}

/** The question asked once for a group paste, over the tab pasted in. */
export interface GroupPasteQuestion {
  text: string;
  lineCount: number;
  environment: Environment | null;
  members: PasteMember[];
  /** Any member's text holds control characters (shown as marks). */
  controls: boolean;
  /** The lines that hold them, named (#255), and how many do. */
  controlLines: ShownControlLine[];
  controlLineCount: number;
  markerRemoved: boolean;
  /** The lines that run a command that can take a device down (#120),
   * with the sessions they go to. */
  guarded: GuardedLine[];
  /** Whose members they are: the group's, or the sessions the window
   * shows (#119). */
  scope: "group" | "shown";
}

/** That question as a window asks it, over the terminal of a tab. */
export interface TabPasteQuestion extends GroupPasteQuestion {
  /** The tab pasted in, over whose terminal the question is shown. */
  tab: TabId;
  answer: (send: boolean) => void;
}

/** A group paste handed to its members (#376): its plan's token, and
 * whether the tab it was pasted in is one of them (its own part arrives
 * as the others' do). */
export interface HandedOn {
  token: string;
  own: boolean;
}

/** A window's terminal, as a member's lines go through it. */
export interface MemberTerminal {
  sessionId(): number | null;
  /** `group` false: a part of a paste to the sessions shown (#119).
   * `mappedKey`: a mapped key's line, sent without the bracketed-paste
   * markers (#374). */
  pasteLines(
    lines: string[],
    lineDelayMs: number,
    token: string,
    group?: boolean,
    mappedKey?: boolean,
  ): Promise<void>;
}

/** A session this window shows, as the command window's "shown" target
 * names it (#119). */
export interface ShownSession {
  tab: TabId;
  session: number;
  name: string;
  /** What the window shows for it, for the question only: the core plans
   * from its own record. */
  safety: PasteSafety;
}

/** What a window lends the group's pastes. */
export interface GroupPasteHooks {
  /** This window's terminals, by tab (kept up to date by the window). */
  terminals: Record<TabId, MemberTerminal | null>;
  /** Whether this window's tab can take a paste now (its session is
   * connected). */
  ready: (tab: TabId) => boolean;
  /** Asks `question` over `tab`; resolves to whether to send. */
  ask: (tab: TabId, question: GroupPasteQuestion) => Promise<boolean>;
  /** Closes the question `ask` shows, answering it as Cancel does: the
   * group changed while it was open. */
  withdraw: () => void;
  failed: (reason: unknown) => void;
  /** Says why a paste to the sessions shown (#119) failed; `failed` when
   * not given, which speaks of the group. */
  failedShown?: (reason: unknown) => void;
}

/**
 * A window's group pastes, one at a time, in order; and the lines other
 * windows send to its members, each through that member's terminal.
 */
export class GroupPaste {
  #chain: Promise<void> = Promise.resolve();
  /** This window's id in the core. */
  readonly window = thisSessionWindow() ?? MAIN_WINDOW_ID;

  constructor(private hooks: GroupPasteHooks) {
    void onGroupPasteLines((sent) => this.#receive(sent));
  }

  /** This window's terminal showing `session`: in `tab`, or another tab
   * of this window it has moved to. */
  #terminal(tab: TabId, session: number): MemberTerminal | null {
    const terminals = this.hooks.terminals;
    if (terminals[tab]?.sessionId() === session) return terminals[tab];
    return (
      Object.values(terminals).find(
        (terminal) => terminal?.sessionId() === session,
      ) ?? null
    );
  }

  /** A member's lines of a paste confirmed in any window (this one too). */
  #receive({
    tab,
    session,
    lines,
    lineDelayMs,
    token,
    mappedKey,
  }: GroupPasteLines) {
    const terminal = this.#terminal(tab, session);
    if (!terminal) {
      pastePartOver(token, session);
      this.hooks.failed(
        "a member moved away as the paste arrived and did not get it",
      );
      return;
    }
    terminal
      .pasteLines(lines, lineDelayMs, token, true, mappedKey === true)
      .catch(this.hooks.failed);
  }

  /** The group's revision in this window's newest layout. */
  #seen = 0;
  /** The question open for a group paste: the revision it was planned at,
   * and whether the group changed since. */
  #asking: { revision: number; changed: boolean } | null = null;

  /**
   * The group's revision this window's layout shows now (the window calls
   * this whenever it shows a newer layout): a question asked at an older
   * one is out of date, so it closes, and its paste is called off (#123).
   */
  groupChanged(revision: number) {
    if (revision <= this.#seen) return;
    this.#seen = revision;
    const asking = this.#asking;
    if (asking && revision > asking.revision && !asking.changed) {
      asking.changed = true;
      this.hooks.withdraw();
    }
  }

  /** The members that take a paste from `from` now: connected ones (in
   * this window, with a terminal), the one pasted in first; and the
   * group's revision. Refused when `from` is no longer a member. */
  async receiving(from: TabId): Promise<GroupMembers> {
    const { revision, members } = await groupMembers(from);
    return {
      revision,
      members: members.filter(
        (member) =>
          member.connected &&
          (member.window !== this.window ||
            (this.hooks.ready(member.tab) &&
              !!this.#terminal(member.tab, member.session))),
      ),
    };
  }

  /** Pastes `text` into every member, as pasted in `from`; `key`: the
   * chord of the mapped key that pastes it (#374, #375), for the core to
   * plan it as that key's. Resolves once it was handed to the members
   * (null: cancelled, refused or failed, said by `failed`). */
  paste(from: TabId, text: string, key?: string): Promise<HandedOn | null> {
    return this.#queue(async () =>
      this.#send(from, await this.receiving(from), () => text, key),
    );
  }

  /** Pastes each member's own text (`texts`, by session: a snippet filled
   * per member) into `receiving`'s members, as sent from `from`. */
  pasteEach(from: TabId, receiving: GroupMembers, texts: Map<number, string>) {
    void this.#queue(() =>
      this.#send(from, receiving, (member) => texts.get(member.session)),
    );
  }

  /**
   * Pastes `text` into the sessions this window shows (#119, the command
   * window's third target), asked from the tab `from`: the core plans it
   * once for all of them (`paste_plan_sessions`), so the production
   * question and the line-break question apply as to a group paste, asked
   * once over `from`. Then each session gets its lines through its own
   * terminal as a paste of its own, `Stop` stopping them all. These
   * sessions are not the group: no revision is checked. A session that
   * ends or reconnects meanwhile makes the core refuse the plan's remaining
   * lines for every session (the plan is dropped), said in each terminal.
   * The shown target ignores a host's wait for the prompt, as a group paste
   * does: only the line delay is kept.
   */
  pasteShown(from: TabId, shown: ShownSession[], text: string) {
    void this.#queue(
      () => this.#sendShown(from, shown, text),
      this.hooks.failedShown ?? this.hooks.failed,
    );
  }

  async #sendShown(from: TabId, shown: ShownSession[], text: string) {
    const failed = this.hooks.failedShown ?? this.hooks.failed;
    // Only what can take a paste now.
    const sessions = shown.filter(
      (each) =>
        this.hooks.ready(each.tab) && !!this.#terminal(each.tab, each.session),
    );
    if (sessions.length === 0)
      throw "no session shown in this window is connected, so nothing was pasted";
    const plan = await planSessionsPaste(
      sessions.map((each) => ({ session: each.session, text })),
    );
    for (const [index, each] of sessions.entries()) {
      if (plan.members[index].unencodable !== "") {
        void forgetPaste(plan.token);
        throw `${each.name}'s encoding cannot hold ${plan.members[index].unencodableShown}, so nothing was pasted`;
      }
    }
    if (plan.confirm) {
      const send = await this.hooks.ask(from, {
        text: plan.members[0].shown,
        lineCount: plan.members[0].lines.length,
        scope: "shown",
        environment: plan.environment,
        controls: plan.members.some((each) => each.controls),
        ...controlLinesOf(plan.members),
        markerRemoved: plan.members.some((each) => each.markerRemoved),
        guarded: guardedLines(
          sessions.map((each, index) => ({
            name: each.name,
            guarded: plan.members[index].guarded,
          })),
        ),
        members: sessions.map((each, index) => ({
          name: each.name,
          environment: each.safety.environment,
          lineDelayMs: plan.members[index].lineDelayMs,
          text: null,
        })),
      });
      if (!send) {
        void forgetPaste(plan.token);
        return;
      }
      if (!(await approvePaste(plan.token)))
        throw "the paste was not sent: it waited too long; paste again";
    }
    for (const [index, each] of sessions.entries()) {
      const terminal = this.#terminal(each.tab, each.session);
      if (!terminal) {
        pastePartOver(plan.token, each.session);
        failed(`${each.name} closed before it got the paste`);
        continue;
      }
      terminal
        .pasteLines(
          plan.members[index].lines,
          plan.members[index].lineDelayMs,
          plan.token,
          false,
        )
        .catch(failed);
    }
  }

  #queue<T>(
    send: () => Promise<T | void>,
    failed: (reason: unknown) => void = this.hooks.failed,
  ): Promise<T | null> {
    const step = this.#chain.then(send).then(
      (sent) => sent ?? null,
      (reason) => {
        failed(reason);
        return null;
      },
    );
    this.#chain = step.then(() => {});
    return step;
  }

  async #send(
    from: TabId,
    { revision, members: receiving }: GroupMembers,
    textOf: (member: GroupMember) => string | undefined,
    key?: string,
  ): Promise<HandedOn | void> {
    const members = receiving.filter((member) => textOf(member) !== undefined);
    if (members.length === 0) return;
    const plan = await planGroupPaste(
      from,
      members.map((member) => ({
        session: member.session,
        text: textOf(member) ?? "",
      })),
      key,
    );
    // A member whose device cannot hold a character would get `?` (the
    // help key) for it: nothing is sent to any member.
    for (const [index, member] of members.entries()) {
      const lacking = plan.members[index].unencodable;
      if (lacking !== "") {
        void forgetPaste(plan.token);
        throw `${member.name}'s encoding cannot hold ${plan.members[index].unencodableShown}, so nothing was pasted`;
      }
    }
    if (plan.confirm) {
      // The text pasted in; a member filled differently shows its own.
      const shown = plan.members[0].shown;
      const asking = { revision, changed: this.#seen > revision };
      this.#asking = asking;
      let send = false;
      try {
        if (!asking.changed) {
          const asked = members.map((member, index) => {
            const text = plan.members[index].shown;
            return {
              name: member.name,
              environment: member.safety.environment,
              lineDelayMs: plan.members[index].lineDelayMs,
              text: text === shown ? null : text,
            };
          });
          send = await this.hooks.ask(from, {
            text: shown,
            lineCount: plan.members[0].lines.length,
            scope: "group",
            environment: plan.environment,
            controls: plan.members.some((each) => each.controls),
            // A member's own text names it, its lines counted there.
            ...controlLinesOf(
              asked.map((member, index) => ({
                name: member.name,
                text: member.text,
                controlLines: plan.members[index].controlLines,
                controlLineCount: plan.members[index].controlLineCount,
              })),
            ),
            markerRemoved: plan.members.some((each) => each.markerRemoved),
            guarded: guardedLines(
              members.map((member, index) => ({
                name: member.name,
                guarded: plan.members[index].guarded,
              })),
            ),
            members: asked,
          });
        }
      } finally {
        this.#asking = null;
      }
      if (asking.changed) {
        void forgetPaste(plan.token);
        // The members it showed are not the group's any more: called off,
        // and why (the shell's words).
        await invoke<void>("group_paste_check", { tab: from, revision });
        throw "the multi-send group changed while the paste was asked about, so nothing was pasted";
      }
      if (!send) {
        void forgetPaste(plan.token);
        return;
      }
      if (!(await approvePaste(plan.token)))
        throw "the paste was not sent: it waited too long; paste again";
    }
    // To the members as they are now: refused whole (nothing sent, the
    // reason said) if the group changed since they were read.
    await invoke<void>("group_paste_send", {
      tab: from,
      revision,
      members: members.map((member, index) => ({
        session: member.session,
        lines: plan.members[index].lines,
        lineDelayMs: plan.members[index].lineDelayMs,
      })),
      token: plan.token,
    });
    return {
      token: plan.token,
      own: members.some(
        (member) => member.window === this.window && member.tab === from,
      ),
    };
  }
}

/** The snippet `name` of the workspace at `workspace`, filled for each of
 * `members` from its own host and `answers`: each member's text by session,
 * or the variables to ask. */
export async function expandForMembers(
  workspace: WorkspaceRoot,
  name: string,
  members: GroupMember[],
  answers: Record<string, string>,
): Promise<
  | { kind: "missing"; names: string[] }
  | { kind: "texts"; texts: Map<number, string> }
> {
  const expansion = await expandSnippetForGroup(
    workspace,
    name,
    members.map((member) => member.host),
    answers,
  );
  if (expansion.kind === "missing")
    return { kind: "missing", names: expansion.names };
  const filled = expansion.members;
  return {
    kind: "texts",
    texts: new Map(
      members.map((member, index) => [
        member.session,
        filled[index].map((line) => `${line}\n`).join(""),
      ]),
    ),
  };
}
