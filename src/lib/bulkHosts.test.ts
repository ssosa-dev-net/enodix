// Acting on several hosts at once (#147): the Hosts view's menu for a
// selection and for a folder, and the dialogs behind it. The core decides
// what a selection comes to (the shell answers `hosts_connect_plan` and the
// rest here as it does); the page asks before it acts and shows what the
// core says it will change.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import HostsView from "./HostsView.svelte";
import Dialog from "./Dialog.svelte";
import { inventory, select, setWorkspace } from "./inventory.svelte";
import { fakeShell, pending, type FakeShell } from "../test/shell";
import type { Folder, Host, WorkspaceView } from "./workspace";
import { rootAt } from "../test/workspace";

const SETTINGS = {} as Folder["settings"];

function host(path: string, name: string): Host {
  return {
    id: path ? `${path}/${name}.yaml` : `${name}.yaml`,
    name,
    address: "10.0.0.1",
    vendor: null,
    model: null,
    serial_number: null,
    site: null,
    building: null,
    room: null,
    rack: null,
    rack_unit: null,
    role: null,
    description: null,
    tags: [],
    custom: [],
    settings: SETTINGS,
  };
}

function folder(path: string, hosts: Host[], folders: Folder[] = []): Folder {
  return {
    name: path.split("/").pop() ?? "ws",
    path,
    description: null,
    tags: [],
    settings: SETTINGS,
    folders,
    hosts,
  };
}

const TREE = folder(
  "",
  [],
  [
    folder("Madrid", [host("Madrid", "r1"), host("Madrid", "r2")]),
    folder("Paris", [host("Paris", "p1")]),
  ],
);

function view(tree: Folder, revision = 1): WorkspaceView {
  return {
    revision,
    root: "C:/ws",
    tree,
    roles: [],
    host_roles: {},
    host_safety: {},
    filters: [],
    problems: [],
  } as unknown as WorkspaceView;
}

let shell: FakeShell;
let components: ReturnType<typeof mount>[] = [];
const opened: string[] = [];

beforeEach(() => {
  shell = fakeShell();
  opened.length = 0;
  setWorkspace(view(TREE));
  inventory.expanded = { Madrid: true, Paris: true };
});

afterEach(() => {
  for (const component of components) unmount(component);
  components = [];
  inventory.dialog = null;
  setWorkspace(null);
  document.body.innerHTML = "";
  vi.useRealTimers();
});

/** Shows the view; `onopened`: called after each host it connects to. */
function show(onopened: () => void = () => {}) {
  components.push(
    mount(HostsView, {
      target: document.body,
      props: {
        onopen: () => {},
        onconnect: (chosen: Host) => {
          opened.push(chosen.id);
          onopened();
        },
        ondetails: () => {},
      },
    }),
  );
  flushSync();
}

/** What a dialog in front of the window shows, mounted as `App` does. */
function dialog() {
  const request = inventory.dialog;
  if (!request) return null;
  components.push(
    mount(Dialog, {
      target: document.body,
      props: { request, onclose: () => (inventory.dialog = null) },
    }),
  );
  flushSync();
  return request;
}

const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await new Promise((done) => setTimeout(done, 5));
  flushSync();
};

function rightClick(selector: string) {
  document
    .querySelector(selector)!
    .dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    );
  flushSync();
}

const entries = () =>
  [...document.querySelectorAll<HTMLElement>("[role=menu] [data-menu]")].map(
    (button) => button.dataset.menu,
  );

function choose(entry: string) {
  document
    .querySelector<HTMLElement>(`[role=menu] [data-menu=${entry}]`)!
    .click();
  flushSync();
}

function selectSeveral(ids: string[]) {
  inventory.selected = null;
  inventory.several = ids;
  flushSync();
}

const PLAN = {
  hosts: ["Madrid/r1.yaml", "Madrid/r2.yaml"],
  missing: [],
  production: [] as string[],
  askAbove: 5,
  asksForCount: false,
};

describe("the menu of a selection of several hosts", () => {
  test("offers connecting, the jobs, editing a setting, moving and deleting", () => {
    show();
    selectSeveral(["Madrid/r1.yaml", "Paris/p1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    expect(entries()).toEqual([
      "connect-all",
      "run-snippet",
      "back-up",
      "more-jobs",
      "edit-setting",
      "move",
      "delete",
    ]);
  });

  test("a folder's menu connects to all its hosts", () => {
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    expect(entries()).toContain("connect-all");
  });
});

describe("connecting to a selection", () => {
  test("opens each host the core lists, in its order, without asking", async () => {
    shell.answer("hosts_connect_plan", () => PLAN);
    show();
    selectSeveral(["Madrid/r2.yaml", "Madrid/r1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("connect-all");
    await settle();
    expect(shell.called("hosts_connect_plan")[0].args).toEqual({
      workspace: "C:/ws",
      selection: {
        kind: "hosts",
        ids: ["Madrid/r1.yaml", "Madrid/r2.yaml"],
      },
    });
    expect(inventory.dialog).toBeNull();
    expect(opened).toEqual(["Madrid/r1.yaml", "Madrid/r2.yaml"]);
  });

  test("stops where another workspace opens, and says so", async () => {
    shell.answer("hosts_connect_plan", () => PLAN);
    show(() => setWorkspace({ ...view(TREE), root: rootAt("C:/lab") }));
    selectSeveral(["Madrid/r2.yaml", "Madrid/r1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("connect-all");
    await settle();

    // The one opened has a Madrid/r2.yaml too: another device.
    expect(opened).toEqual(["Madrid/r1.yaml"]);
    expect(inventory.editError).toBe(
      "r2 (Madrid/r2.yaml), not connected yet, belongs to the workspace ws, but " +
        "lab is open now. Open ws first.",
    );
  });

  test("a folder asks the core for every host of the folder", async () => {
    shell.answer("hosts_connect_plan", () => PLAN);
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    expect(shell.called("hosts_connect_plan")[0].args).toEqual({
      workspace: "C:/ws",
      selection: { kind: "folder", path: "Madrid" },
    });
    expect(opened).toEqual(PLAN.hosts);
  });

  test("asks once above the number the core names, and opens nothing until yes", async () => {
    shell.answer("hosts_connect_plan", () => ({
      ...PLAN,
      asksForCount: true,
    }));
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    expect(opened).toEqual([]);
    const request = dialog();
    expect(request?.title).toBe("Connect to 2 hosts");
    expect(request?.message).toContain("do not join multi-send");
    document.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
    await settle();
    expect(opened).toEqual(PLAN.hosts);
    expect(inventory.dialog).toBeNull();
  });

  // #494: the plan waits for the edits made before it. What the user opened
  // meanwhile stays, and its next key says yes to nothing.
  test("a question that comes late replaces no dialog opened meanwhile", async () => {
    const plan = pending<unknown>();
    shell.answer("hosts_connect_plan", () => plan.promise);
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    const newHost = { title: "New host", fields: [], confirm: "Add" };
    inventory.dialog = { ...newHost, onconfirm: async () => null };

    plan.resolve({ ...PLAN, production: ["Madrid/r1.yaml"] });
    await settle();
    expect(inventory.dialog?.title).toBe("New host");
    expect(opened).toEqual([]);
    expect(inventory.editError).toContain("Nothing was connected");
  });

  test("asks again when production hosts are among them, naming them", async () => {
    shell.answer("hosts_connect_plan", () => ({
      ...PLAN,
      asksForCount: true,
      production: ["Madrid/r2.yaml"],
    }));
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    dialog();
    document.querySelector<HTMLButtonElement>("button[type=submit]")!.click();
    await settle();
    // The count was answered; production is asked next, and nothing opened.
    expect(opened).toEqual([]);
    const second = inventory.dialog;
    expect(second?.title).toBe("Connect to production hosts");
    expect(second?.danger).toBe(true);
    expect(second?.list).toEqual(["r2 (Madrid/r2.yaml)"]);
    await second?.onconfirm({});
    await settle();
    expect(opened).toEqual(PLAN.hosts);
  });

  test("production alone asks once", async () => {
    shell.answer("hosts_connect_plan", () => ({
      ...PLAN,
      production: ["Madrid/r1.yaml"],
    }));
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    expect(inventory.dialog?.title).toBe("Connect to production hosts");
    expect(opened).toEqual([]);
    dialog();
    expect(document.activeElement?.textContent).toBe("Connect to 2 hosts");
  });

  test("a question that comes after the keyboard moved starts on Cancel", async () => {
    const plan = pending();
    shell.answer("hosts_connect_plan", () => plan.promise);
    show();
    rightClick('[data-item="folder"][data-path="Madrid"]');
    choose("connect-all");
    await settle();
    // Clicked and typed in meanwhile.
    document.body.appendChild(document.createElement("textarea")).focus();
    plan.resolve({ ...PLAN, production: ["Madrid/r1.yaml"] });
    await settle();
    expect(inventory.dialog?.title).toBe("Connect to production hosts");
    dialog();
    expect(document.activeElement?.textContent).toBe("Cancel");
  });

  test("a host that must be asked for credentials is named, not dropped, and the selection stays", async () => {
    shell.answer("hosts_connect_plan", () => ({
      ...PLAN,
      missing: ["gone.yaml"],
    }));
    show();
    components.length = 0;
    document.body.innerHTML = "";
    const asked: (number | undefined)[] = [];
    components.push(
      mount(HostsView, {
        target: document.body,
        props: {
          onopen: () => {},
          onconnect: async (
            chosen: Host,
            _protocol?: unknown,
            together?: number,
          ) => {
            asked.push(together);
            if (chosen.id === "Madrid/r1.yaml") return false;
            opened.push(chosen.id);
            return true;
          },
          ondetails: () => {},
        },
      }),
    );
    flushSync();
    selectSeveral(["Madrid/r1.yaml", "Madrid/r2.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("connect-all");
    await settle();
    expect(opened).toEqual(["Madrid/r2.yaml"]);
    // Both were asked for at the same moment: one of them finds out whether
    // their stored password is right before the other sends it (#488).
    expect(asked).toEqual([expect.any(Number), asked[0]]);
    expect(inventory.editError).toContain("r1 (Madrid/r1.yaml)");
    expect(inventory.editError).toContain(
      "1 host is no longer in the workspace",
    );
    expect(inventory.several).toEqual(["Madrid/r1.yaml", "Madrid/r2.yaml"]);
  });

  test("a folder without hosts says so and opens nothing", async () => {
    shell.answer("hosts_connect_plan", () => ({ ...PLAN, hosts: [] }));
    show();
    rightClick('[data-item="folder"][data-path="Paris"]');
    choose("connect-all");
    await settle();
    expect(inventory.editError).toContain("no hosts");
    expect(opened).toEqual([]);
  });
});

describe("editing a setting of several hosts", () => {
  const ids = ["Madrid/r1.yaml", "Paris/p1.yaml"];

  test("lists the files that will change before writing any", async () => {
    shell.answer("hosts_setting_plan", () => ({
      willChange: ["Madrid/r1.yaml"],
      unchanged: ["Paris/p1.yaml"],
    }));
    shell.answer("hosts_setting_write", () => ({
      workspace: view(TREE, 2),
      result: {
        written: ["Madrid/r1.yaml"],
        unchanged: ["Paris/p1.yaml"],
        failed: [],
      },
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("edit-setting");
    const first = dialog()!;
    expect(first.title).toBe("Edit a setting of 2 hosts");
    const result = await first.onconfirm({ setting: "port", value: " 2222 " });
    expect(result).toBeNull();
    expect(shell.called("hosts_setting_plan")[0].args).toEqual({
      workspace: "C:/ws",
      ids,
      edit: { setting: "port", value: "2222" },
    });
    // Nothing is written until the list is confirmed.
    expect(shell.called("hosts_setting_write")).toEqual([]);
    await settle();
    const review = inventory.dialog!;
    expect(review.title).toBe("Write Port to 1 file");
    expect(review.list).toEqual(["Madrid/r1.yaml"]);
    expect(review.message).toContain("1 host already has it");
    expect(await review.onconfirm({})).toBeNull();
    expect(shell.called("hosts_setting_write")[0].args).toEqual({
      workspace: "C:/ws",
      ids,
      setting: { setting: "port", value: "2222" },
    });
  });

  test("a blank value removes the setting", async () => {
    shell.answer("hosts_setting_plan", () => ({
      willChange: ids,
      unchanged: [],
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("edit-setting");
    await dialog()!.onconfirm({ setting: "port", value: "  " });
    expect(shell.called("hosts_setting_plan")[0].args).toEqual({
      workspace: "C:/ws",
      ids,
      edit: { setting: "port", value: null },
    });
    await settle();
    expect(inventory.dialog?.message).toContain("is removed");
  });

  test("says in the dialog when no file would change, or the core refuses", async () => {
    shell.answer("hosts_setting_plan", () => ({
      willChange: [],
      unchanged: ids,
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("edit-setting");
    const asked = dialog()!;
    expect(await asked.onconfirm({ setting: "port", value: "22" })).toContain(
      "No file would change",
    );
    shell.answer("hosts_setting_plan", () => {
      throw "port: `abc` is not a number";
    });
    expect(await asked.onconfirm({ setting: "port", value: "abc" })).toContain(
      "is not a number",
    );
    await settle();
    expect(shell.called("hosts_setting_write")).toEqual([]);
  });

  test("names the hosts a write failed for", async () => {
    shell.answer("hosts_setting_plan", () => ({
      willChange: ids,
      unchanged: [],
    }));
    shell.answer("hosts_setting_write", () => ({
      workspace: view(TREE, 2),
      result: {
        written: ["Madrid/r1.yaml"],
        unchanged: [],
        failed: [{ host: "Paris/p1.yaml", reason: "access denied" }],
      },
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("edit-setting");
    await dialog()!.onconfirm({ setting: "port", value: "22" });
    await settle();
    await inventory.dialog!.onconfirm({});
    expect(inventory.editError).toContain("Paris/p1.yaml (access denied)");
  });
});

describe("moving several hosts", () => {
  test("asks the core to move them all and follows them in the selection", async () => {
    const after = folder(
      "",
      [],
      [
        folder("Madrid", [host("Madrid", "r2")]),
        folder("Paris", [host("Paris", "p1"), host("Paris", "r1")]),
      ],
    );
    shell.answer("hosts_move", () => ({
      workspace: view(after, 2),
      result: [],
      moved: [{ from: "Madrid/r1.yaml", to: "Paris/r1.yaml" }],
      notRewritten: [],
      left: [],
    }));
    show();
    selectSeveral(["Madrid/r1.yaml", "Paris/p1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("move");
    const request = dialog()!;
    expect(request.title).toBe("Move 2 hosts");
    expect(await request.onconfirm({ folder: "Paris" })).toBeNull();
    expect(shell.called("hosts_move")[0].args).toEqual({
      workspace: "C:/ws",
      ids: ["Madrid/r1.yaml", "Paris/p1.yaml"],
      folder: "Paris",
    });
    expect(inventory.several).toEqual(["Paris/r1.yaml", "Paris/p1.yaml"]);
  });

  test("leaves what the user selected meanwhile", async () => {
    const answer = pending<unknown>();
    shell.answer("hosts_move", () => answer.promise);
    show();
    selectSeveral(["Madrid/r1.yaml", "Paris/p1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("move");
    const moving = dialog()!.onconfirm({ folder: "Paris" });
    await settle();
    select({ kind: "host", id: "Madrid/r2.yaml" });
    answer.resolve({
      workspace: view(
        folder(
          "",
          [],
          [
            folder("Madrid", [host("Madrid", "r2")]),
            folder("Paris", [host("Paris", "p1"), host("Paris", "r1")]),
          ],
        ),
        2,
      ),
      result: [],
      moved: [{ from: "Madrid/r1.yaml", to: "Paris/r1.yaml" }],
      notRewritten: [],
      left: [],
    });
    await moving;
    expect(inventory.selected).toEqual({ kind: "host", id: "Madrid/r2.yaml" });
    expect(inventory.several).toEqual([]);
  });

  test("shows the core's refusal in the dialog", async () => {
    shell.answer("hosts_move", () => {
      throw "p1 already exists";
    });
    show();
    selectSeveral(["Madrid/r1.yaml", "Paris/p1.yaml"]);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("move");
    expect(await dialog()!.onconfirm({ folder: "Paris" })).toContain(
      "already exists",
    );
  });
});

describe("deleting several hosts", () => {
  const ids = ["Madrid/r1.yaml", "Madrid/r2.yaml", "Paris/p1.yaml"];

  test("names the count and lists the files, and deletes nothing before yes", async () => {
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("delete");
    const request = dialog()!;
    expect(request.title).toBe("Delete 3 hosts");
    expect(request.message).toContain("Delete 3 hosts?");
    expect(request.list).toEqual([
      "r1 (Madrid/r1.yaml)",
      "r2 (Madrid/r2.yaml)",
      "p1 (Paris/p1.yaml)",
    ]);
    expect(request.danger).toBe(true);
    expect(request.confirm).toBe("Delete 3 hosts");
    expect(shell.called("hosts_delete")).toEqual([]);
    expect(document.querySelectorAll("[data-dialog-list] li")).toHaveLength(3);
  });

  test("deletes them together and ends the selection", async () => {
    shell.answer("hosts_delete", () => ({
      workspace: view(folder("", [], [folder("Madrid", [])]), 2),
      result: { deleted: ids, failed: [] },
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("delete");
    expect(await dialog()!.onconfirm({})).toBeNull();
    expect(shell.called("hosts_delete")[0].args).toEqual({
      workspace: "C:/ws",
      shown: TREE.folders.flatMap((each) => each.hosts),
    });
    expect(inventory.several).toEqual([]);
    expect(inventory.editError).toBeNull();
  });

  test("says which hosts could not be deleted", async () => {
    shell.answer("hosts_delete", () => ({
      workspace: view(TREE, 2),
      result: {
        deleted: [ids[0]],
        failed: [{ host: ids[2], reason: "in use" }],
      },
    }));
    show();
    selectSeveral(ids);
    rightClick('[data-item="host"][data-path="Madrid/r1.yaml"]');
    choose("delete");
    await dialog()!.onconfirm({});
    expect(inventory.editError).toContain("Paris/p1.yaml (in use)");
  });
});

describe("deleting a folder (#516)", () => {
  const contents = { files: 12, hosts: 8, unreadHosts: 8, seen: 5 };

  test("asks when the core says there are files in it, and says which", async () => {
    shell.answer("folder_delete", ({ deletion }) =>
      deletion !== "ifEmpty"
        ? { kind: "deleted", workspace: view(TREE, 2) }
        : {
            kind: "needsConfirmation",
            contents,
            holds: "12 files, 8 of them hosts that could not be read",
          },
    );
    show();
    rightClick('[data-item="folder"][data-path="Paris"]');
    choose("delete");
    await settle();
    const request = dialog()!;
    expect(request.message).toContain(
      "Paris holds 12 files, 8 of them hosts that could not be read. Delete the folder and everything in it?",
    );
    expect(request.message).toContain("recycle bin");
    expect(request.confirm).toBe("Delete 12 files");
    expect(request.danger).toBe(true);
    // Only asked about so far.
    expect(shell.called("folder_delete").map((call) => call.args)).toEqual([
      { workspace: "C:/ws", shown: TREE.folders[1], deletion: "ifEmpty" },
    ]);

    expect(await request.onconfirm({})).toBeNull();
    expect(shell.called("folder_delete")[1].args).toEqual({
      workspace: "C:/ws",
      shown: TREE.folders[1],
      deletion: { withContents: contents },
    });
  });

  test("asks again when a pull put more files in it since the question (#596)", async () => {
    let files = 1;
    shell.answer("folder_delete", ({ deletion }) => {
      const { withContents } = deletion as {
        withContents?: { files: number };
      };
      return withContents?.files === files
        ? { kind: "deleted", workspace: view(TREE, 2) }
        : {
            kind: "needsConfirmation",
            contents: { files, hosts: files, unreadHosts: 0, seen: 7 },
            holds: files === 1 ? "1 host" : `${files} hosts`,
          };
    });
    show();
    rightClick('[data-item="folder"][data-path="Paris"]');
    choose("delete");
    await settle();
    expect(dialog()!.confirm).toBe("Delete 1 file");

    files = 3;
    expect(await dialog()!.onconfirm({})).toBeNull();
    inventory.dialog = null;
    await new Promise((done) => setTimeout(done, 1));
    expect(dialog()!.message).toContain(
      "Paris changed meanwhile: it now holds 3 hosts.",
    );
    expect(dialog()!.confirm).toBe("Delete 3 files");
    expect(shell.called("folder_delete")).toHaveLength(2);

    expect(await dialog()!.onconfirm({})).toBeNull();
    expect(shell.called("folder_delete")[2].args.deletion).toEqual({
      withContents: { files: 3, hosts: 3, unreadHosts: 0, seen: 7 },
    });
  });

  test("says so when the dialog was closed before that was answered (#494)", async () => {
    let files = 1;
    shell.answer("folder_delete", () => ({
      kind: "needsConfirmation",
      contents: { files, hosts: files, unreadHosts: 0, seen: 7 },
      holds: files === 1 ? "1 host" : `${files} hosts`,
    }));
    show();
    rightClick('[data-item="folder"][data-path="Paris"]');
    choose("delete");
    await settle();
    files = 3;
    const answered = dialog()!.onconfirm({});
    inventory.dialog = null;
    expect(await answered).toBeNull();
    await new Promise((done) => setTimeout(done, 1));
    expect(inventory.dialog).toBeNull();
    expect(inventory.editError).toBe(
      "Paris was not deleted: it now holds 3 hosts. Delete it again to say that everything in it may go.",
    );
    inventory.editError = null;
  });

  test("an empty one goes without a question", async () => {
    shell.answer("folder_delete", () => ({
      kind: "deleted",
      workspace: view(TREE, 2),
    }));
    show();
    rightClick('[data-item="folder"][data-path="Paris"]');
    choose("delete");
    await settle();
    expect(inventory.dialog).toBeNull();
    expect(shell.called("folder_delete")).toHaveLength(1);
  });
});
