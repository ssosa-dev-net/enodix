// The themes (their window colours are in `themes.css`) and the terminal
// colours of each. The five known ones use the published schemes, as the
// terminal's own colour schemes do (`colorSchemes.ts`).

import type { ITheme } from "@xterm/xterm";
import { scheme, SCHEME_THEMES } from "./colorSchemes";

export type DarkTheme =
  | "graphite"
  | "dusk"
  | "ember"
  | "high-contrast"
  | "nord"
  | "gruvbox-dark"
  | "dracula"
  | "solarized-dark";
export type LightTheme = "daylight" | "fog" | "solarized-light";
export type Palette = DarkTheme | LightTheme;

export const DARK_THEMES: { id: DarkTheme; name: string }[] = [
  { id: "graphite", name: "Graphite" },
  { id: "dusk", name: "Dusk (mid grey, for a bright room)" },
  { id: "ember", name: "Ember (warm, little blue)" },
  { id: "high-contrast", name: "High contrast" },
  { id: "nord", name: "Nord" },
  { id: "gruvbox-dark", name: "Gruvbox Dark" },
  { id: "dracula", name: "Dracula" },
  { id: "solarized-dark", name: "Solarized Dark" },
];

export const LIGHT_THEMES: { id: LightTheme; name: string }[] = [
  { id: "daylight", name: "Daylight" },
  { id: "fog", name: "Fog (light grey, less glare)" },
  { id: "solarized-light", name: "Solarized Light" },
];

/** A terminal's colours: background, text and selection, then the 16. The
 * text keeps its colour when selected, whatever colour it had. */
function terminal(
  [background, foreground, selection]: [string, string, string],
  ansi: string[],
): ITheme {
  return {
    ...scheme([background, foreground, foreground, selection], ansi),
    selectionForeground: foreground,
  };
}

/** The terminal colours of every theme. */
export const TERMINAL_THEMES: Record<Palette, ITheme> = {
  graphite: terminal(
    ["#161818", "#d4d6d7", "#344d52"],
    [
      "#3b3d3d",
      "#ea8078",
      "#83c08a",
      "#d7b56d",
      "#7fabdc",
      "#bd9adb",
      "#6fb9c4",
      "#c0c2c3",
      "#9ba1a5",
      "#f0a49e",
      "#a6d2ab",
      "#e2ca96",
      "#a3c3e6",
      "#cfb6e5",
      "#97cdd5",
      "#f1f2f2",
    ],
  ),
  dusk: terminal(
    ["#272b30", "#d5d8da", "#485b68"],
    [
      "#4a4d51",
      "#ef968e",
      "#93c89a",
      "#dcc084",
      "#94b9e2",
      "#c8abe2",
      "#84c3cc",
      "#c3c6c8",
      "#aeb5bb",
      "#f3b3ae",
      "#b1d7b6",
      "#e6d2a6",
      "#b2cdea",
      "#d7c3ea",
      "#a6d4da",
      "#f1f2f3",
    ],
  ),
  ember: terminal(
    ["#1a1613", "#dbcebc", "#57432d"],
    [
      "#3f3b39",
      "#ea7f68",
      "#a9b665",
      "#ddb562",
      "#a3aab0",
      "#d3a0b4",
      "#8fb59b",
      "#c7bbaa",
      "#aa9b89",
      "#f0a392",
      "#c1ca90",
      "#e7ca8e",
      "#bdc2c6",
      "#dfbbc9",
      "#aecab7",
      "#f4efe7",
    ],
  ),
  "high-contrast": terminal(
    ["#000000", "#ffffff", "#294352"],
    [
      "#292929",
      "#ff9d96",
      "#7ff0a5",
      "#ffe27a",
      "#9ccbff",
      "#e3b8ff",
      "#7ce8f2",
      "#dbdbdb",
      "#c3c9cd",
      "#ffb8b3",
      "#a3f4be",
      "#ffea9f",
      "#b8daff",
      "#ebccff",
      "#a1eef6",
      "#ffffff",
    ],
  ),
  nord: SCHEME_THEMES["nord"],
  "gruvbox-dark": SCHEME_THEMES["gruvbox-dark"],
  dracula: SCHEME_THEMES["dracula"],
  "solarized-dark": SCHEME_THEMES["solarized-dark"],
  daylight: terminal(
    ["#fbfbfa", "#1f2427", "#c6d7e0"],
    [
      "#1f2427",
      "#ad3128",
      "#2d6e3d",
      "#7a5700",
      "#245f9e",
      "#87398a",
      "#176c78",
      "#707476",
      "#596267",
      "#87261f",
      "#235630",
      "#5f4400",
      "#1c4a7b",
      "#692c6c",
      "#12545e",
      "#6c7276",
    ],
  ),
  fog: terminal(
    ["#d6d9da", "#1c2022", "#a6b7c0"],
    [
      "#1c2022",
      "#8a211a",
      "#1f532c",
      "#5b3f00",
      "#1a4a7f",
      "#6b2a6e",
      "#0e525c",
      "#5b5e60",
      "#40484c",
      "#6c1a14",
      "#184122",
      "#473100",
      "#143a63",
      "#532156",
      "#0b4048",
      "#5a5f62",
    ],
  ),
  "solarized-light": SCHEME_THEMES["solarized-light"],
};

/** The relative luminance of `#rrggbb` (WCAG). */
function luminance(color: string): number {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const part = parseInt(color.slice(at, at + 2), 16) / 255;
    return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** The contrast between two colours, 1 to 21 (WCAG). */
export function contrast(one: string, other: string): number {
  const [a, b] = [luminance(one), luminance(other)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/** `color` moved towards black or white (whichever `background` is far from)
 * until it is easy to read on it. Some of the schemes people know have a red
 * or green too faint for small text. */
export function readable(color: string, background: string): string {
  const HEX = /^#[0-9a-f]{6}$/i;
  if (!HEX.test(color) || !HEX.test(background)) return color;
  const towards = luminance(background) < 0.18 ? 255 : 0;
  let shade = color;
  for (let step = 1; contrast(shade, background) < 4.5 && step <= 20; step++) {
    shade =
      "#" +
      [1, 3, 5]
        .map((at) => {
          const part = parseInt(color.slice(at, at + 2), 16);
          return Math.round(part + ((towards - part) * step) / 20)
            .toString(16)
            .padStart(2, "0");
        })
        .join("");
  }
  return shade;
}
