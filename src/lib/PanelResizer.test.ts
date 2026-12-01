// The panel resizer's pointer drag ends when the pointer capture is lost
// without a pointerup (#237), as it does on pointerup.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, test, vi } from "vitest";
import PanelResizer from "./PanelResizer.svelte";

let component: ReturnType<typeof mount> | undefined;
afterEach(() => {
  if (component) unmount(component);
  component = undefined;
  document.body.innerHTML = "";
});

test("a drag whose capture is lost ends and commits what was shown", () => {
  const onlive = vi.fn();
  const oncommit = vi.fn();
  component = mount(PanelResizer, {
    target: document.body,
    props: {
      side: "left",
      width: 300,
      min: 100,
      max: 600,
      onlive,
      oncommit,
      onreset: () => {},
      onhide: () => {},
    },
  });
  flushSync();
  const handle = document.querySelector<HTMLElement>("[data-panel-resizer]")!;
  handle.setPointerCapture = () => {};
  const event = (type: string, clientX: number) =>
    handle.dispatchEvent(
      new MouseEvent(type, { clientX, button: 0, bubbles: true }),
    );

  event("pointerdown", 300);
  event("pointermove", 350);
  expect(onlive).toHaveBeenLastCalledWith(350);

  handle.dispatchEvent(new Event("lostpointercapture"));
  expect(onlive).toHaveBeenLastCalledWith(null);
  expect(oncommit).toHaveBeenCalledWith(350);

  // Over: a later move or release does nothing more.
  onlive.mockClear();
  oncommit.mockClear();
  event("pointermove", 500);
  event("pointerup", 500);
  expect(onlive).not.toHaveBeenCalled();
  expect(oncommit).not.toHaveBeenCalled();
});
