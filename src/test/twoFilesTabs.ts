// Two panes, each with a Files tab whose login question waits (#653): the
// same in the main window and in a session window.

import type { Channel } from "@tauri-apps/api/core";
import { flushSync } from "svelte";
import { expect, vi } from "vitest";
import type { BrowserEvent } from "../lib/files";
import type { Layout } from "../lib/layout";
import { keysNow } from "../lib/keys";
import { settle, type FakeShell } from "./shell";

/** Tab 1 for the host `r1` in the pane 1, and tab 2 for `r2` in the pane 2;
 * `active`: the pane used. */
export function twoFilesTabs(revision: number, active: number): Layout {
  const pane = (id: number) => ({
    kind: "pane" as const,
    id,
    tabs: [id],
    active: id,
  });
  const files = (subject: string) => ({
    kind: "view" as const,
    view: "files" as const,
    subject,
  });
  return {
    root: {
      kind: "split",
      direction: "right",
      children: [pane(1), pane(2)],
      shares: [0.5, 0.5],
    },
    activePane: active,
    group: [],
    groupSize: 0,
    groupRevision: 0,
    kinds: { "1": files("r1"), "2": files("r2") },
    labels: {},
    revision,
  } as unknown as Layout;
}

/** In a window that shows `twoFilesTabs(…, 2)`: a question leaves the
 * keyboard where it is, and has it once its tab was clicked. */
export async function checkWaitingLogins(shell: FakeShell) {
  await vi.waitFor(() => expect(shell.called("files_open")).toHaveLength(2));
  const opens = shell.called("files_open");
  const slot = (tab: number) =>
    document.body.querySelector<HTMLElement>(`.slot[data-tab="${tab}"]`)!;
  const ask = async (tab: number) => {
    const { args } = opens.find((each) => each.args.host === `r${tab}`)!;
    (args.onEvent as Channel<BrowserEvent>).onmessage({
      kind: "prompt",
      prompt: {
        id: tab,
        name: "",
        instructions: "",
        questions: [{ text: "Password: ", echo: false }],
      },
    });
    await settle();
    flushSync();
    return slot(tab).querySelector<HTMLElement>("[data-login-prompt] input")!;
  };

  // The core makes a pane the active one, a moment later.
  let layout = twoFilesTabs(10, 2);
  shell.answer("layout_edit", async (args) => {
    const edit = args.edit as { tab?: number; pane?: number };
    const active = (edit.tab ?? edit.pane)!;
    await new Promise((done) => setTimeout(done, 10));
    if (active !== layout.activePane)
      layout = twoFilesTabs(layout.revision + 1, active);
    return { layout, created: null };
  });
  const goTo = async (tab: number) => {
    shell.calls.length = 0;
    document.body
      .querySelector<HTMLElement>(`[role=tab][data-tab='${tab}']`)!
      .click();
    await new Promise((done) => setTimeout(done, 60));
    flushSync();
    // No pane takes the keyboard back, which would be an edit of its own.
    expect(shell.called("layout_edit")).toHaveLength(1);
    return document.activeElement;
  };

  // Someone types beside the first question, in the view of the other tab.
  const typedIn = slot(2).appendChild(document.createElement("textarea"));
  typedIn.focus();
  const first = await ask(1);
  expect(first).not.toBeNull();
  expect(document.activeElement).toBe(typedIn);
  expect(await goTo(1)).toBe(first);

  // Going to the tab that asks nothing, from elsewhere: not in the first.
  const filter = document.body.appendChild(document.createElement("input"));
  filter.focus();
  expect(await goTo(2)).toBe(filter);

  // Both wait, and the keyboard is in neither.
  const second = await ask(2);
  for (const [tab, field] of [
    [1, first],
    [2, second],
    [2, second],
    [1, first],
  ] as const) {
    filter.focus();
    expect(await goTo(tab), `tab ${tab}`).toBe(field);
  }
  filter.remove();

  // A dialog closes, and gives the first pane the keyboard back, just as the
  // user went to the second.
  await goTo(1);
  const before = keysNow();
  first.blur();
  const gone = goTo(2);
  before.giveBack();
  expect(document.activeElement).toBe(first);
  expect(await gone).toBe(second);
}
