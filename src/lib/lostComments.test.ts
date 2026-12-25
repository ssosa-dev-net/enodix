// An edit the core refuses because it would remove comments from a
// workspace file (#533): the window asks, naming them, and makes the edit
// only once they may go.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { fakeShell, settle, type FakeShell } from "../test/shell";
import { rootAt } from "../test/workspace";
import ConfirmLostComments from "./ConfirmLostComments.svelte";
import Dialog from "./Dialog.svelte";
import FolderDetails from "./FolderDetails.svelte";
import {
  letNoneGo,
  lostComments,
  notSaved,
  type LostComments,
} from "./lostComments.svelte";
import {
  deleteSnippet,
  setFolderDescription,
  type Folder,
  type Settings,
} from "./workspace";

const WS = rootAt("C:/net");
const LOST: LostComments[] = [
  { file: "_snippets.yaml", comments: ["# ask Kim before using this"] },
];

const listed = (name: string) => ({ name, group: null, text: `show ${name}` });

const ASKED_AT = { root: WS, revision: 7 };

let shell: FakeShell;
const mounted: ReturnType<typeof mount>[] = [];

beforeEach(() => {
  shell = fakeShell();
});

afterEach(() => {
  lostComments.current?.answer(false);
  for (const each of mounted.splice(0)) void unmount(each);
});

/** Deleting a snippet is refused with `lost` until those may go. */
function refuses(lost: LostComments[]) {
  let letGo = false;
  shell.answer("comments_let_go", () => {
    letGo = true;
  });
  shell.answer("snippet_delete", () => {
    if (!letGo) throw { losesComments: lost, askedAt: ASKED_AT };
    return { workspace: {}, result: null };
  });
}

const question = () =>
  document.body.querySelector<HTMLElement>("[data-lost-comments]")!;

function show(lost: LostComments[]) {
  const handlers = { onremove: vi.fn(), oncancel: vi.fn() };
  mounted.push(
    mount(ConfirmLostComments, {
      target: document.body,
      props: { lost, ...handlers },
    }),
  );
  flushSync();
  return handlers;
}

test("the edit is made again once the user lets the comments go", async () => {
  refuses(LOST);
  const deleted = deleteSnippet(WS, listed("vlan"));
  await vi.waitFor(() => expect(lostComments.current?.lost).toEqual(LOST));
  expect(shell.called("snippet_delete")).toHaveLength(1);

  lostComments.current!.answer(true);

  await expect(deleted).resolves.toEqual({ workspace: {}, result: null });
  expect(shell.calls.map(({ command }) => command)).toEqual([
    "snippet_delete",
    "comments_let_go",
    "snippet_delete",
  ]);
  expect(shell.called("comments_let_go")[0].args).toEqual({
    workspace: WS,
    lost: LOST,
    askedAt: ASKED_AT,
  });
  expect(lostComments.current).toBeNull();
});

test("an edit refused after the yes is not made another time", async () => {
  refuses(LOST);
  const deleted = deleteSnippet(WS, listed("vlan"));
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());
  shell.answer("snippet_delete", () => {
    throw "the workspace changed while you were asked, so nothing was saved";
  });

  lostComments.current!.answer(true);

  await expect(deleted).rejects.toContain("nothing was saved");
  expect(shell.called("snippet_delete")).toHaveLength(2);
  expect(lostComments.current).toBeNull();
});

test("without a yes nothing is saved, and the edit says why", async () => {
  refuses(LOST);
  const deleted = deleteSnippet(WS, listed("vlan"));
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());

  lostComments.current!.answer(false);

  await expect(deleted).rejects.toBe(
    "Nothing was saved: the change would remove a comment from _snippets.yaml.",
  );
  expect(shell.called("comments_let_go")).toEqual([]);
  expect(shell.called("snippet_delete")).toHaveLength(1);
});

test("a reason that says nothing was saved is not told twice", () => {
  expect(notSaved("the workspace changed, so nothing was saved")).toBe(
    "The workspace changed, so nothing was saved",
  );
  expect(notSaved("the disk is full")).toBe("Not saved: the disk is full");
});

test("a workspace left takes the questions that wait along too", async () => {
  refuses(LOST);
  const edits = ["vlan", "version"].map((name) =>
    deleteSnippet(WS, listed(name)),
  );
  const saved = Promise.allSettled(edits);
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());

  letNoneGo();

  expect((await saved).map(({ status }) => status)).toEqual([
    "rejected",
    "rejected",
  ]);
  expect(lostComments.current).toBeNull();
  expect(shell.called("comments_let_go")).toEqual([]);

  // The workspace opened asks its own.
  const asked = deleteSnippet(rootAt("C:/other"), listed("vlan"));
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());
  lostComments.current!.answer(true);
  await asked;
});

const MADRID: Folder = {
  path: "Madrid",
  name: "Madrid",
  description: "Spain",
  tags: [],
  settings: { serial: {}, telnet: {}, forwards: [] } as unknown as Settings,
  folders: [],
  hosts: [],
};

/** Clears the description of the folder `props` gives, in its details: the
 * window asks about a comment. Returns the box. */
async function clearDescription(props: { folder: Folder }) {
  shell.answer("folder_set_description", () => {
    throw {
      losesComments: [{ file: "Madrid/_folder.yaml", comments: ["# old"] }],
      askedAt: ASKED_AT,
    };
  });
  const details = mount(FolderDetails, { target: document.body, props });
  flushSync();
  const box = document.body.querySelector<HTMLTextAreaElement>(
    "[name=folder-description]",
  )!;
  box.value = "";
  box.dispatchEvent(new Event("change", { bubbles: true }));
  await vi.waitFor(() => expect(lostComments.current).not.toBeNull());
  return { details, box };
}

test("a folder's description goes back to the one it has after Cancel", async () => {
  const { details, box } = await clearDescription({ folder: MADRID });
  mounted.push(details);

  lostComments.current!.answer(false);

  await vi.waitFor(() => expect(box.value).toBe("Spain"));
});

test("Cancel after the folder's details closed is no error", async () => {
  let shown: Folder | null = MADRID;
  const { details, box } = await clearDescription({
    get folder() {
      return shown!;
    },
  });
  shown = null;
  await unmount(details);

  lostComments.current!.answer(false);
  // An error here would fail the run as an unhandled rejection.
  await settle();

  expect(box.value).toBe("");
});

test("an edit refused for another reason asks nothing", async () => {
  shell.answer("folder_set_description", () => {
    throw "cannot write Branch/_folder.yaml: access is denied";
  });

  await expect(setFolderDescription(WS, "Branch", null, "x")).rejects.toBe(
    "cannot write Branch/_folder.yaml: access is denied",
  );
  expect(lostComments.current).toBeNull();
});

test("the question names every comment and its file, and Cancel has the focus", () => {
  const handlers = show([
    { file: "a.yaml", comments: ["# spare", "# rack 4"] },
    { file: "Branch/b.yaml", comments: ["# behind the firewall"] },
  ]);

  expect(question().querySelector("h2")!.textContent).toBe(
    "Remove 3 comments from 2 files?",
  );
  expect(
    [...question().querySelectorAll("li")].map((line) => line.textContent),
  ).toEqual([
    "a.yaml",
    "# spare",
    "# rack 4",
    "Branch/b.yaml",
    "# behind the firewall",
  ]);
  expect(document.activeElement).toBe(
    question().querySelector("[data-lost-comments-answer=cancel]"),
  );
  question()
    .querySelector<HTMLButtonElement>("[data-lost-comments-answer=remove]")!
    .click();
  expect(handlers.onremove).toHaveBeenCalledOnce();
  expect(handlers.oncancel).not.toHaveBeenCalled();
});

test("Escape answers the question alone, not the dialog below it", async () => {
  const onclose = vi.fn();
  mounted.push(
    mount(Dialog, {
      target: document.body,
      props: {
        request: {
          title: "Delete snippet",
          fields: [],
          confirm: "Delete",
          onconfirm: () => Promise.resolve(null),
        },
        onclose,
      },
    }),
  );
  flushSync();
  const confirm = document.activeElement;
  const { oncancel } = show(LOST);

  document.activeElement!.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );

  expect(oncancel).toHaveBeenCalledOnce();
  expect(onclose).not.toHaveBeenCalled();
  await unmount(mounted.pop()!);
  expect(document.activeElement).toBe(confirm);
});
