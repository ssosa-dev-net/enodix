// The banner of a run started with `--smoke` (#98): shown when the shell
// says the run is one, never otherwise, and never in the way of a click.

import { afterEach, beforeEach, expect, test } from "vitest";
import { fakeShell, settle } from "../test/shell";
import { showSmokeBanner, testHandles } from "./smokeRun";

let target: HTMLElement;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  target.remove();
});

test("a run started with --smoke shows the banner, which takes no click", async () => {
  const shell = fakeShell();
  shell.answer("smoke_run", () => true);

  expect(await showSmokeBanner(target)).toBe(true);
  await settle();

  const banner = target.querySelector<HTMLElement>("[data-smoke-banner]");
  expect(banner).not.toBeNull();
  expect(banner!.textContent).toMatch(/Test run \(--smoke\)/);
  expect(getComputedStyle(banner!).position).toBe("fixed");
  expect(getComputedStyle(banner!).pointerEvents).toBe("none");
  expect(shell.called("smoke_run")).toHaveLength(1);
  testHandles(target, { held: 1 });
  expect("held" in target).toBe(true);
});

/** The style sources of the interface, by path. */
const styles = import.meta.glob<string>(["/src/**/*.svelte", "/src/**/*.css"], {
  eager: true,
  query: "?raw",
  import: "default",
});

test("the banner sits above every other layer, the unlock screen's included", async () => {
  fakeShell().answer("smoke_run", () => true);
  await showSmokeBanner(target);
  await settle();

  const banner = target.querySelector<HTMLElement>("[data-smoke-banner]")!;
  const own = Number(getComputedStyle(banner).zIndex);
  const others = Object.entries(styles)
    .filter(([path]) => !path.endsWith("/SmokeBanner.svelte"))
    .flatMap(([path, source]) =>
      [...source.matchAll(/z-index:\s*(\d+)/g)].map(
        ([, value]) => [path, Number(value)] as const,
      ),
    );
  // The unlock screen (100) is the highest overlay today.
  expect(others.length).toBeGreaterThan(0);
  for (const [path, value] of others) {
    expect(own, path).toBeGreaterThan(value);
  }
});

test("a run started without --smoke shows no banner", async () => {
  fakeShell().answer("smoke_run", () => false);

  expect(await showSmokeBanner(target)).toBe(false);
  await settle();

  expect(target.querySelector("[data-smoke-banner]")).toBeNull();
  testHandles(target, { held: 1 });
  expect("held" in target).toBe(false);
});

test("a shell that cannot say shows no banner", async () => {
  fakeShell().answer("smoke_run", () => {
    throw "no such command";
  });

  expect(await showSmokeBanner(target)).toBe(false);
  expect(target.querySelector("[data-smoke-banner]")).toBeNull();
});
