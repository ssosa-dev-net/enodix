// Text from a workspace shown for the user to approve (#89): characters
// that show as nothing or turn the text around are written out as
// `\u{…}`, so that what is read is what is sent. The set is the core's
// (`platform::invisible`): format characters (bidi embeddings, overrides
// and isolates, zero-width characters, the soft hyphen, the byte order
// mark, tags) and the line and paragraph separators.

const INVISIBLE =
  /[\u00AD\u061C\u180E\u200B-\u200F\u2028-\u202E\u2060-\u2064\u2066-\u206F\uFEFF\uFFF9-\uFFFB\u{E0000}-\u{E007F}]/gu;

/** `text` with every invisible or bidi character written out. */
export function visible(text: string): string {
  return text.replace(
    INVISIBLE,
    (c) =>
      `\\u{${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}}`,
  );
}
