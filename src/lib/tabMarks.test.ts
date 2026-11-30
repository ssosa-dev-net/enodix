// The rule for what a tab marks (#106): output and bell, only while the tab
// is not shown, the bell over the output, gone once the tab is shown.

import { describe, expect, test, vi } from "vitest";
import { TabMarks } from "./tabMarks.svelte";

describe("output", () => {
  test("a tab that is not shown is marked when it prints something", () => {
    const marks = new TabMarks();
    marks.note(1, "output", false);
    expect(marks.of(1)).toBe("output");
    expect(marks.of(2)).toBeNull();
  });

  test("a tab that is shown is not", () => {
    const marks = new TabMarks();
    marks.note(1, "output", true);
    expect(marks.of(1)).toBeNull();
  });

  test("the mark goes once the tab is shown, and only for the tabs shown", () => {
    const marks = new TabMarks();
    marks.note(1, "output", false);
    marks.note(2, "output", false);
    marks.seen((tab) => tab === 1);
    expect(marks.of(1)).toBeNull();
    expect(marks.of(2)).toBe("output");
  });

  test("a tab that is gone forgets its mark", () => {
    const marks = new TabMarks();
    marks.note(1, "bell", false);
    marks.forget(1);
    expect(marks.of(1)).toBeNull();
  });
});

describe("the bell", () => {
  test("counts for more than output, before it and after it", () => {
    const marks = new TabMarks();
    marks.note(1, "output", false);
    marks.note(1, "bell", false);
    expect(marks.of(1)).toBe("bell");
    marks.note(1, "output", false);
    expect(marks.of(1)).toBe("bell");
  });

  test("off: nothing at all, no mark and no sound", () => {
    const marks = new TabMarks();
    const sound = vi.fn();
    marks.ring(1, "off", false, sound);
    marks.ring(1, "off", true, sound);
    expect(marks.of(1)).toBeNull();
    expect(sound).not.toHaveBeenCalled();
  });

  test("mark: a tab not shown is marked, with no sound", () => {
    const marks = new TabMarks();
    const sound = vi.fn();
    marks.ring(1, "mark", false, sound);
    marks.ring(2, "mark", true, sound);
    expect(marks.of(1)).toBe("bell");
    expect(marks.of(2)).toBeNull();
    expect(sound).not.toHaveBeenCalled();
  });

  test("sound: marked as well, and it sounds for a tab that is shown too", () => {
    const marks = new TabMarks();
    const sound = vi.fn();
    marks.ring(1, "sound", false, sound);
    marks.ring(2, "sound", true, sound);
    expect(marks.of(1)).toBe("bell");
    expect(marks.of(2)).toBeNull();
    expect(sound).toHaveBeenCalledTimes(2);
  });
});
