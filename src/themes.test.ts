// Every theme reads: the contrast of every pair of colours the interface
// draws, in every theme of `themes.css`, and of the terminal's colours.

import { expect, test } from "vitest";
import {
  DARK_THEMES,
  LIGHT_THEMES,
  readable,
  TERMINAL_THEMES,
} from "./lib/palettes";
import type { Palette } from "./lib/palettes";
import themes from "./themes.css?raw";
import shell from "../src-tauri/src/pages.rs?raw";

const css = themes.replace(/\/\*[\s\S]*?\*\//g, "");

/** The tokens of each block, by its selector. */
const blocks = new Map(
  [...css.matchAll(/([^{}]+)\{([^{}]+)\}/g)].map(([, selector, body]) => [
    // What the cards in Settings show is the same block.
    selector.split(",")[0].trim(),
    Object.fromEntries(
      [...body.matchAll(/--([\w-]+):\s*([^;]+);/g)].map(([, name, value]) => [
        name,
        value,
      ]),
    ) as Record<string, string>,
  ]),
);

const THEMES: { id: Palette; scheme: "dark" | "light" }[] = [
  ...DARK_THEMES.map(({ id }) => ({ id, scheme: "dark" as const })),
  ...LIGHT_THEMES.map(({ id }) => ({ id, scheme: "light" as const })),
];

/** The themes whose terminal colours are published ones, kept as they are. */
const KNOWN = [
  "nord",
  "gruvbox-dark",
  "dracula",
  "solarized-dark",
  "solarized-light",
];

function tokens(id: Palette, scheme: "dark" | "light") {
  const selector =
    id === "graphite"
      ? ":root"
      : id === "daylight"
        ? `:root[data-theme="light"]`
        : `:root[data-theme="${scheme}"][data-palette="${id}"]`;
  const found = blocks.get(selector);
  if (!found) throw new Error(`themes.css has no block ${selector}`);
  return found;
}

function luminance(hex: string): number {
  expect(hex).toMatch(/^#[0-9a-f]{6}$/);
  const [red, green, blue] = [1, 3, 5]
    .map((at) => parseInt(hex.slice(at, at + 2), 16) / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

function ratio(one: string, other: string): number {
  const [light, dark] = [luminance(one), luminance(other)].sort(
    (a, b) => b - a,
  );
  return (light + 0.05) / (dark + 0.05);
}

const GROUNDS = [
  "bg",
  "surface",
  "surface-raised",
  "dialog",
  "input",
  "selected",
  "terminal",
];

/** Text, readable on every ground. */
const TEXT = [
  "text",
  "muted",
  "faint",
  "accent",
  "ok",
  "danger",
  "warning",
  "env-production-text",
  "env-staging",
  "env-lab",
  "multi-send-text",
];

/** Edges and marks, visible on every ground. */
const MARKS = [
  "control-border",
  "env-production",
  "multi-send",
  "state-connecting",
  "state-connected",
  "state-disconnected",
];

/** Text on a ground of its own. */
const PAIRS: [string, string][] = [
  ["on-accent", "accent"],
  ["on-danger", "danger-fill"],
  ["on-env-production", "env-production"],
  ["env-production-text", "env-production-bg"],
  ["text", "env-production-bg"],
  ["muted", "env-production-bg"],
  ["danger", "env-production-bg"],
  ["warning", "warning-bg"],
  ["text", "warning-bg"],
  ["multi-send-text", "multi-send-bg"],
  ["text", "multi-send-bg"],
  ["muted", "multi-send-bg"],
];

test.each(THEMES)("$id reads in the whole window", ({ id, scheme }) => {
  const of = tokens(id, scheme);
  const pairs = [
    ...GROUNDS.flatMap((ground) => [
      ...TEXT.map((name) => [name, ground, 4.5] as const),
      ...MARKS.map((name) => [name, ground, 3] as const),
    ]),
    ...PAIRS.map(([name, ground]) => [name, ground, 4.5] as const),
  ];
  const short = pairs
    .map(([name, ground, needed]) => ({
      pair: `${name} on ${ground}`,
      needed,
      got: ratio(of[name], of[ground]),
    }))
    .filter(({ got, needed }) => got < needed);
  expect(short).toEqual([]);
});

test.each(THEMES)(
  "$id has every colour, and its terminal's ground",
  ({ id, scheme }) => {
    const of = tokens(id, scheme);
    const base = tokens("graphite", "dark");
    const colours = Object.keys(base).filter((name) =>
      base[name].startsWith("#"),
    );
    expect(colours.filter((name) => !(name in of))).toEqual([]);
    expect(TERMINAL_THEMES[id].background).toBe(of.terminal);
  },
);

test.each(THEMES.filter(({ id }) => !KNOWN.includes(id)))(
  "$id reads in the terminal, selected and found text too",
  ({ id, scheme }) => {
    const of = tokens(id, scheme);
    const theme = TERMINAL_THEMES[id] as Record<string, string>;
    const names = Object.keys(theme).filter(
      (name) =>
        !/background|foreground|cursor/i.test(name) &&
        // Black on a dark ground is for text on a coloured one.
        !(scheme === "dark" && name === "black"),
    );
    expect(names).toHaveLength(scheme === "dark" ? 15 : 16);
    const short = [...names, "foreground"].filter(
      (name) => ratio(theme[name], theme.background) < 4.5,
    );
    expect(short).toEqual([]);
    for (const ground of [
      theme.selectionBackground,
      of["highlight-match"],
      of["highlight-match-active"],
    ])
      expect(ratio(theme.foreground, ground)).toBeGreaterThanOrEqual(4.5);
  },
);

test.each(THEMES)("$id's highlights read, whatever its colours", ({ id }) => {
  const theme = TERMINAL_THEMES[id];
  const ground = theme.background!;
  for (const name of ["red", "green", "yellow", "blue", "magenta", "cyan"]) {
    const color = theme[name as "red"]!;
    const shown = readable(color, ground);
    expect(ratio(shown, ground), `${id} ${name}`).toBeGreaterThanOrEqual(4.5);
    // One that reads already is the theme's own.
    if (ratio(color, ground) >= 4.5) expect(shown).toBe(color);
  }
});

test("the shell's grounds are the themes' own", () => {
  const found = [
    ...shell.matchAll(
      /(?:Dark|Light)Theme::(\w+)(?:, _)?\) => \(0x(\w\w), 0x(\w\w), 0x(\w\w)\)/g,
    ),
  ].map(([, name, ...hex]) => [
    name.replace(/(?!^)[A-Z]/g, "-$&").toLowerCase(),
    `#${hex.join("")}`,
  ]);
  expect(Object.fromEntries(found)).toEqual(
    Object.fromEntries(
      THEMES.map(({ id, scheme }) => [id, tokens(id, scheme).bg]),
    ),
  );
});
