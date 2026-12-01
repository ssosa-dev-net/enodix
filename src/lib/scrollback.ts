// Saving a terminal's scrollback to a file (#105): the user picks the file in
// the system's save dialog, the shell writes it (the core's
// `scrollback::save_text`).

import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";

/** The name the save dialog offers: the session's, safe as a file name. */
export function scrollbackFileName(title: string): string {
  const stem = [...title]
    .map((char) => (char < " " ? " " : char))
    .join("")
    .replace(/[\\/:*?"<>|]+/g, "-")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^[-.\s]+|[-.\s]+$/g, "");
  return `${stem || "scrollback"}.txt`;
}

/**
 * Asks where to save `text` and saves it there. Resolves to the path, or
 * null when the user closed the dialog; rejects with the shell's reason
 * when the file cannot be written.
 */
export async function saveScrollbackText(
  text: string,
  title: string,
): Promise<string | null> {
  const path = await save({
    title: "Save the scrollback as",
    defaultPath: scrollbackFileName(title),
    filters: [{ name: "Text", extensions: ["txt"] }],
  });
  if (path === null) return null;
  await invoke("scrollback_save", { path, text });
  return path;
}
