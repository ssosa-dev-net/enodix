// Whether the neighbour list renews itself (#684): off until it is chosen.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test } from "vitest";
import NeighbourRefresh from "./NeighbourRefresh.svelte";
import { preferences } from "./preferences.svelte";
import { fakeShell, settle, type FakeShell } from "../test/shell";

let shell: FakeShell;
let component: ReturnType<typeof mount>;

beforeEach(async () => {
  shell = fakeShell();
  shell.answer("preferences_save", (args) => args.preferences);
  component = mount(NeighbourRefresh, {
    target: document.body.appendChild(document.createElement("div")),
  });
  flushSync();
  await settle();
});

afterEach(() => {
  unmount(component);
  preferences.current.neighbourRefreshHours = 0;
});

test("it is off, and saved as it is chosen", async () => {
  const field = document.querySelector<HTMLSelectElement>(
    "[name=preference-neighbour-refresh]",
  )!;
  expect(field.value).toBe("0");
  field.value = "24";
  field.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
  const [call] = shell.called("preferences_save");
  expect(call.args.preferences).toMatchObject({ neighbourRefreshHours: 24 });
});
