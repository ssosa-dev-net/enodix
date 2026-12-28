// Text from a workspace shown for the user to approve (#89): characters
// that show as nothing or turn the text around are written out as
// `\u{…}`, so that what is read is what is sent. The set is the core's
// (`platform::invisible`): format characters (bidi embeddings, overrides
// and isolates, zero-width characters, the soft hyphen, the byte order
// mark, tags), the line and paragraph separators, the letters and marks
// that are drawn blank (Hangul fillers, the braille blank, the combining
// grapheme joiner) and the variation selectors. So are the control
// characters, which a device acts on, but for the tab and a line's end (LF or
// CR LF).

const INVISIBLE =
  /\r(?!\n)|[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F\u00AD\u034F\u0600-\u0605\u061C\u06DD\u070F\u0890\u0891\u08E2\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200B-\u200F\u2028-\u202E\u2060-\u2064\u2066-\u206F\u2800\u3164\uFE00-\uFE0F\uFEFF\uFFA0\uFFF9-\uFFFB\u{110BD}\u{110CD}\u{13430}-\u{1343F}\u{1BCA0}-\u{1BCA3}\u{1D173}-\u{1D17A}\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu;

/** `text` with every invisible, bidi or control character written out. */
export function visible(text: string): string {
  return text.replace(
    INVISIBLE,
    (c) =>
      `\\u{${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}}`,
  );
}
