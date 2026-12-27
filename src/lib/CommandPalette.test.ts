// What the palette finds and lists (#705).
import { beforeEach, expect, test } from "vitest";
import { matchActions, type PaletteAction } from "./CommandPalette.svelte";
import { sessionPaletteActions } from "./paletteActions";
import { connectedTo, recentHosts } from "./recentHosts";

const action = (id: string, label: string, words = ""): PaletteAction => ({
  id,
  label,
  words,
  detail: "",
  icon: (() => {}) as unknown as PaletteAction["icon"],
  run: () => {},
});

beforeEach(() => localStorage.clear());

test("a label that begins with what is typed comes before one that has it", () => {
  const all = [
    action("words", "Highlight rules", "back up"),
    action("inside", "Open Back up view"),
    action("begins", "Back up mad-core-1"),
    action("other", "Ping"),
  ];
  expect(matchActions(all, "back up").map(({ id }) => id)).toEqual([
    "begins",
    "inside",
    "words",
  ]);
  expect(matchActions(all, " ")).toEqual([]);
});

test("a session's actions: the likeliest open the palette, a refused one says why", () => {
  const entry = (id: string, more = {}) => ({
    id,
    label: id,
    run: () => {},
    ...more,
  });
  const listed = sessionPaletteActions(
    [
      entry("hex-view"),
      entry("disconnect"),
      entry("files"),
      entry("open-in-window", { disabled: true, title: "A paste is running" }),
      entry("close-shared-jumps"),
    ],
    "mad-core-1",
  );
  expect(listed.map(({ id }) => id)).toEqual([
    "session-files",
    "session-disconnect",
    "session-hex-view",
    "session-open-in-window",
  ]);
  expect(listed.filter(({ opening }) => opening).length).toBe(2);
  expect(listed[3]).toMatchObject({
    blocked: true,
    detail: "A paste is running",
  });
});

test("the hosts connected to last, each workspace apart, the newest first", () => {
  connectedTo("/a", "r1.yaml");
  connectedTo("/a", "r2.yaml");
  connectedTo("/a", "r1.yaml");
  connectedTo("/b", "r9.yaml");
  connectedTo(null, "r3.yaml");
  expect(recentHosts("/a")).toEqual(["r1.yaml", "r2.yaml"]);
  expect(recentHosts("/b")).toEqual(["r9.yaml"]);
  expect(recentHosts(null)).toEqual([]);
  localStorage.setItem("recent-hosts /a", "broken");
  expect(recentHosts("/a")).toEqual([]);
});
