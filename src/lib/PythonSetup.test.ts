// The app's Python setup says which Python it looks for: the oldest one the
// core sets the environment up with on this computer (3.11 on Windows on
// ARM), never a version of the interface's own.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import { fakeShell, pending, type FakeShell } from "../test/shell";
import { python, refreshPython, type PythonView } from "./python.svelte";
import PythonSetup from "./PythonSetup.svelte";

let component: ReturnType<typeof mount> | null = null;
let shell: FakeShell;

function view(minor: number): PythonView {
  return {
    status: { kind: "notSet", message: "Python features are off." },
    environment: "/data/python",
    wheel: "/app/python/enodix-1.0.0-py3-none-any.whl",
    setupMinimum: { major: 3, minor, patch: 0 },
  };
}

beforeEach(() => {
  shell = fakeShell();
  // Still looking for as long as the test runs.
  const looking = pending<never>();
  shell.answer("python_offer", () => looking.promise);
  python.view = null;
});

afterEach(() => {
  if (component) void unmount(component);
  component = null;
  document.body.innerHTML = "";
});

function open(): HTMLElement {
  const target = document.body.appendChild(document.createElement("div"));
  component = mount(PythonSetup, { target, props: { onclose: () => {} } });
  flushSync();
  return target;
}

function looking(target: HTMLElement): string {
  const setup = target.querySelector("[data-view=python-setup]");
  expect(setup?.getAttribute("data-step")).toBe("finding");
  return setup?.querySelector("p")?.textContent?.trim() ?? "";
}

test.each([10, 11])(
  "it looks for the oldest Python the core takes here (3.%i)",
  async (minor) => {
    shell.answer("python_status", () => view(minor));
    await refreshPython();
    expect(looking(open())).toBe(`Looking for Python 3.${minor} or newer…`);
  },
);

test("it names no version until the core has said one", async () => {
  shell.answer("python_status", () => view(11));
  const target = open();
  expect(looking(target)).toBe("Looking for Python…");
  await refreshPython();
  flushSync();
  expect(looking(target)).toBe("Looking for Python 3.11 or newer…");
});
