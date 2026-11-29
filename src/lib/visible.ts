// Text from a workspace shown for the user to approve (#89): characters
// that show as nothing or turn the text around are written out as
// `\u{…}`, so that what is read is what is sent. The set is the core's
// (`platform::invisible`): format characters (bidi embeddings, overrides
// and isolates, zero-width characters, the soft hyphen, the byte order
// mark, tags), the line and paragraph separators, the letters and marks
// that are drawn blank (Hangul fillers, the braille blank, the combining
// grapheme joiner) and the variation selectors.

const INVISIBLE =
  /[\u00AD\u034F\u061C\u115F\u1160\u17B4\u17B5\u180B-\u180F\u200B-\u200F\u2028-\u202E\u2060-\u2064\u2066-\u206F\u2800\u3164\uFE00-\uFE0F\uFEFF\uFFA0\uFFF9-\uFFFB\u{1D173}-\u{1D17A}\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu;

/** `text` with every invisible or bidi character written out. */
export function visible(text: string): string {
  return text.replace(
    INVISIBLE,
    (c) =>
      `\\u{${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}}`,
  );
}
