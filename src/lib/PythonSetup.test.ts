// The app's Python setup says which Python it looks for: the oldest one the
// core sets the environment up with on this computer (3.12 on Windows on
// ARM), never a version of the interface's own.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { fakeShell, pending, type FakeShell } from "../test/shell";
import {
  python,
  refreshPython,
  type PythonView,
  type SetupOffer,
  type SetupPlan,
} from "./python.svelte";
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

test.each([10, 12])(
  "it looks for the oldest Python the core takes here (3.%i)",
  async (minor) => {
    shell.answer("python_status", () => view(minor));
    await refreshPython();
    expect(looking(open())).toBe(`Looking for Python 3.${minor} or newer…`);
  },
);

test("it names no version until the core has said one", async () => {
  shell.answer("python_status", () => view(12));
  const target = open();
  expect(looking(target)).toBe("Looking for Python…");
  await refreshPython();
  flushSync();
  expect(looking(target)).toBe("Looking for Python 3.12 or newer…");
});

test("before it installs, it says the libraries are pinned and checked", async () => {
  const base = {
    executable: "/usr/bin/python3",
    version: { major: 3, minor: 12, patch: 4 },
    package: null,
  };
  const offer: SetupOffer = {
    base,
    environment: "/data/python",
    existing: false,
    wheel: "/app/python/enodix-1.0.0-py3-none-any.whl",
    libraries: [{ library: "netmiko", label: "Netmiko", purpose: "SSH" }],
  };
  const plan: SetupPlan = {
    base,
    environment: "/data/python",
    interpreter: "/data/python/bin/python",
    existing: false,
    libraries: ["netmiko"],
    installs: [{ name: "netmiko", source: { kind: "index" } }],
  };
  shell.answer("python_offer", () => offer);
  shell.answer("python_plan", () => plan);
  const target = open();
  await vi.waitFor(() => {
    flushSync();
    const next = target.querySelector<HTMLButtonElement>(
      "[data-python-setup=continue]",
    );
    expect(next).not.toBeNull();
    next?.click();
  });
  await vi.waitFor(() => {
    flushSync();
    const note = target.querySelector("[data-python-install-note]");
    const said = note?.textContent?.replace(/\s+/g, " ") ?? "";
    expect(said).toContain("at the versions this app was tested with");
    expect(said).toContain("refuses a file that is not the listed one");
  });
});
