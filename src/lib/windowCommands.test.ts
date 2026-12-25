// Each window may call the shell commands its page uses and no others
// (#493): `src-tauri/permissions/` has one list per kind of window, and Tauri
// refuses the rest. Each page is built here as the app's is, on its own, and
// what the bundler leaves of it is searched for the shell's commands. A
// command that a page starts to use fails here until its window is given it,
// and one that a page no longer uses until it is taken away.

import { build, type Rollup } from "vite";
import { expect, test } from "vitest";

/** The shell's side, as text by path. */
const shell = import.meta.glob<string>(
  ["/src-tauri/src/lib.rs", "/src-tauri/permissions/*.toml"],
  { eager: true, query: "?raw", import: "default" },
);

/** Every command the shell answers (`generate_handler!` in `lib.rs`). */
const registered = (() => {
  const [, list] = /generate_handler!\[([^\]]*)\]/.exec(
    shell["/src-tauri/src/lib.rs"],
  )!;
  return list
    .split(",")
    .map((path) => path.trim().split("::").pop()!)
    .filter((name) => name !== "");
})();

/** The commands `src-tauri/permissions/<window>-window.toml` lists. */
function listed(window: string): string[] {
  const [, list] = /commands\.allow = \[([^\]]*)\]/.exec(
    shell[`/src-tauri/permissions/${window}-window.toml`],
  )!;
  return [...list.matchAll(/"(\w+)"/g)].map(([, name]) => name);
}

/** The commands the page of `view` can call, without the parts of `without`,
 * which its window never shows. */
async function used(view: string, without?: string): Promise<string[]> {
  const built = (await build({
    configFile: "vite.config.ts",
    mode: "production",
    logLevel: "error",
    build: {
      write: false,
      minify: false,
      rollupOptions: {
        // Every window asks whether this is a test run (`main.ts`).
        input: [view, "src/lib/smokeRun.ts"],
        external: (id) => without !== undefined && id.endsWith(without),
        preserveEntrySignatures: "strict",
      },
    },
  })) as Rollup.RollupOutput;
  const code = built.output
    .map((file) => (file.type === "chunk" ? file.code : ""))
    .join("\n");
  const said = new Set(
    [...code.matchAll(/(["'`])(\w+)\1/g)].map(([, , name]) => name),
  );
  return registered.filter((name) => said.has(name));
}

/** A kind of window: its page, the part of it that this window never shows,
 * and the commands of buttons it does not have there (`detached`): a button
 * that comes to be shown there takes its command off this list by hand. */
interface Kind {
  window: string;
  view: string;
  without?: string;
  notShown?: string[];
  /** Commands that only the smoke test and the shell's tests call there. */
  forTests?: string[];
}

test.for<Kind>([
  {
    window: "main",
    view: "src/App.svelte",
    notShown: ["window_dock", "window_back_up"],
    // It reads the workspace, which this window shows anyway.
    forTests: ["workspace_current"],
  },
  { window: "session", view: "src/SessionWindow.svelte" },
  {
    window: "run",
    view: "src/Detached.svelte",
    without: "/ConfigHistory.svelte",
    notShown: [
      "window_detach_run",
      // Run again, Delete, and Save as job with its questions.
      "job_run_again",
      "job_run_delete",
      "saved_job_save",
      "saved_job_secret_answers",
      "comments_let_go",
    ],
  },
  {
    window: "config-history",
    view: "src/Detached.svelte",
    without: "/RunView.svelte",
    notShown: ["window_detach_configs"],
  },
])(
  "the $window window may call the commands its page uses, and no others",
  { timeout: 120_000 },
  async ({ window, view, without, notShown = [], forTests = [] }) => {
    const code = await used(view, without);
    // One the page has no more is no exception.
    expect(code).toEqual(expect.arrayContaining(notShown));
    const page = code.filter((name) => !notShown.includes(name));
    // The build found the page's calls at all.
    expect(page).toContain("preferences_get");
    const list = listed(window);
    expect({
      missing: page.filter((name) => !list.includes(name)),
      notUsed: list.filter(
        (name) => !page.includes(name) && !forTests.includes(name),
      ),
    }).toEqual({ missing: [], notUsed: [] });
  },
);

test("every command of the shell is one a window may call", () => {
  const allowed = new Set(
    ["main", "session", "run", "config-history"].flatMap(listed),
  );
  expect(registered.filter((name) => !allowed.has(name))).toEqual([]);
});
