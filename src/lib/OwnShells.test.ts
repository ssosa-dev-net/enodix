// The local shells of the user's own (#210): the editor in Preferences, and
// that the default's choice and quick connect offer what it leaves at once.
// What a typed line means and what can be opened is the core's
// (`tests/preferences.rs`, `tests/local_session*.rs`).

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import PreferencesView from "./PreferencesView.svelte";
import QuickConnect from "./QuickConnect.svelte";
import { shellList } from "./localShells.svelte";
import { preferences } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

interface Own {
  name: string;
  program: string;
  arguments: string;
}

let shell: FakeShell;
let kept: Own[];
let localShell: string;
/** What is said of a shell when it is asked for. */
let problem: (name: string) => string | null | Promise<string | null>;
const components: ReturnType<typeof mount>[] = [];
const onlocal = vi.fn();

/** The preferences as the core would answer with them. */
const answered = () => ({
  ...preferences.current,
  localShell,
  ownShells: kept.map((own) => ({
    name: own.name,
    program: own.program,
    args: [],
  })),
});

beforeEach(async () => {
  shell = fakeShell();
  kept = [];
  localShell = "";
  problem = () => null;
  shellList.shells = null;
  onlocal.mockClear();
  shell.answer("local_shell_list", () => [
    { id: "cmd", name: "Command Prompt", own: null },
    { id: "git-bash", name: "Git Bash", own: null },
    ...kept.map(({ name, ...own }) => ({ id: `own:${name}`, name, own })),
  ]);
  shell.answer("own_shell_problem", (args) => problem(String(args.name)));
  shell.answer("own_shell_save", (args) => {
    if (args.program === "nowhere") throw "there is no program nowhere";
    const own = {
      name: String(args.name || args.program),
      program: String(args.program),
      arguments: String(args.arguments),
    };
    const at = kept.findIndex((each) => each.name === args.replacing);
    if (at < 0) kept.push(own);
    else {
      if (localShell === `own:${args.replacing}`)
        localShell = `own:${own.name}`;
      kept[at] = own;
    }
    return answered();
  });
  shell.answer("own_shell_remove", (args) => {
    kept = kept.filter((each) => each.name !== args.name);
    if (localShell === `own:${args.name}`) localShell = "";
    return answered();
  });
  shell.answer("preferences_save", (args) => {
    localShell = (args.preferences as { localShell: string }).localShell;
    return answered();
  });
  preferences.current.localShell = "";
  components.push(
    mount(PreferencesView, { target: document.body }),
    mount(QuickConnect, {
      target: document.body,
      props: {
        name: "enodix",
        onconnect: () => {},
        onserial: () => {},
        onlocal,
      },
    }),
  );
  flushSync();
  click("[data-quick-mode=local]");
  await settle();
});

afterEach(() => {
  for (const component of components.splice(0)) unmount(component);
  document.body.innerHTML = "";
});

const find = <T extends HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);

function click(selector: string) {
  find(selector)!.click();
  flushSync();
}

function fill(name: string, value: string) {
  const input = find<HTMLInputElement>(`[name=${name}]`)!;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function choose(name: string, value: string) {
  const select = find<HTMLSelectElement>(`[name=${name}]`)!;
  select.value = value;
  select.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
}

/** Fills the open form's program, arguments and name in, and saves it. */
async function save(program: string, args: string, name: string) {
  fill("own-shell-program", program);
  fill("own-shell-arguments", args);
  fill("own-shell-name", name);
  find("[data-own-shell-form]")!.dispatchEvent(
    new SubmitEvent("submit", { bubbles: true, cancelable: true }),
  );
  await settle();
}

const options = (name: string) =>
  [...find<HTMLSelectElement>(`[name=${name}]`)!.options].map(
    (option) => option.textContent,
  );

test("one added is offered as the default and by quick connect at once", async () => {
  expect(options("local-shell")).toEqual([
    "Default",
    "Command Prompt",
    "Git Bash",
  ]);
  click("[data-own-shell-add]");
  await save("C:\\nu\\nu.exe", '-c "a b"', "Nushell");

  expect(shell.called("own_shell_save").at(-1)!.args).toEqual({
    name: "Nushell",
    program: "C:\\nu\\nu.exe",
    arguments: '-c "a b"',
    replacing: null,
  });
  expect(find("[data-own-shell-form]")).toBeNull();
  expect(find("[data-own-shell=Nushell] code")!.textContent).toBe(
    'C:\\nu\\nu.exe -c "a b"',
  );
  for (const list of ["preference-local-shell", "local-shell"])
    expect(options(list).at(-1)).toBe("Nushell");

  choose("local-shell", "own:Nushell");
  find("[data-quick-local]")!.dispatchEvent(
    new SubmitEvent("submit", { cancelable: true }),
  );
  expect(onlocal).toHaveBeenCalledWith("own:Nushell");
});

test("a refused one says why, stays in the form and changes nothing", async () => {
  click("[data-own-shell-add]");
  await save("nowhere", "", "");

  expect(find("[data-own-shell-error]")!.textContent).toContain(
    "there is no program nowhere",
  );
  expect(find<HTMLInputElement>("[name=own-shell-program]")!.value).toBe(
    "nowhere",
  );
  expect(preferences.error).toBeNull();
  expect(find("[data-own-shell]")).toBeNull();

  await save("nu", "", "");
  expect(find("[data-own-shell-error]")).toBeNull();
  expect(find("[data-own-shell=nu]")).not.toBeNull();
});

test("a renamed or removed one takes the default and quick connect along", async () => {
  click("[data-own-shell-add]");
  await save("nu", "-l", "One");
  choose("preference-local-shell", "own:One");
  choose("local-shell", "own:One");
  await settle();

  click("[data-own-shell=One] [data-own-shell-edit]");
  expect(find<HTMLInputElement>("[name=own-shell-arguments]")!.value).toBe(
    "-l",
  );
  await save("nu", "-l", "Two");
  expect(shell.called("own_shell_save").at(-1)!.args.replacing).toBe("One");
  const chosen = find<HTMLSelectElement>("[name=preference-local-shell]")!;
  expect(chosen.value).toBe("own:Two");
  // The shell quick connect had picked is gone: the default again.
  expect(find<HTMLSelectElement>("[name=local-shell]")!.value).toBe("");

  click("[data-own-shell=Two] [data-own-shell-remove]");
  await settle();
  expect(find("[data-own-shell]")).toBeNull();
  expect(chosen.value).toBe("");
  expect(options("local-shell")).not.toContain("Two");
});

test("one that can no longer be opened says why, one still looked for holds nothing up", async () => {
  kept = [
    { name: "Far", program: "\\\\server\\x.exe", arguments: "" },
    { name: "Gone", program: "D:\\x.exe", arguments: "" },
  ];
  problem = (name) =>
    name === "Far" ? new Promise(() => {}) : name === "Gone" ? "no file" : null;
  click("[data-own-shell-add]");
  await save("nu", "", "");
  expect(
    find("[data-own-shell=Gone] [data-own-shell-problem]")!.textContent,
  ).toContain("no file");
  // Its row and its buttons are there meanwhile.
  expect(find("[data-own-shell=Far] [data-own-shell-remove]")).not.toBeNull();
  expect(find("[data-own-shell=Far] [data-own-shell-problem]")).toBeNull();
  expect(find("[data-own-shell=nu] [data-own-shell-problem]")).toBeNull();
});
