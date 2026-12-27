// The bundled terminal font. A terminal measures its cells when it opens and
// keeps the characters it has drawn, so the font has to be there by then.

/** Longest wait for the font: a terminal in another font beats none. */
const PATIENCE_MS = 2000;

/** The characters most screens hold: letters, accents, lines and blocks. */
const SAMPLE = "Aé\u0100\u2500\u2588";

/** Resolves once Cascadia Mono can be drawn, regular and bold. */
export async function terminalFontReady(): Promise<void> {
  const fonts = document.fonts as FontFaceSet | undefined;
  if (!fonts?.load) return;
  const loaded = Promise.all(
    [400, 700].map((weight) =>
      fonts.load(`${weight} 14px "Cascadia Mono"`, SAMPLE),
    ),
  );
  const enough = new Promise((resolve) => setTimeout(resolve, PATIENCE_MS));
  await Promise.race([loaded, enough]).catch((reason) =>
    console.warn("The terminal font could not be loaded:", reason),
  );
}

/** Calls `redraw` when a part of a font arrives later (Greek, Cyrillic and
 * others are loaded when they first show). Returns the function that ends it. */
export function onFontPart(redraw: () => void): () => void {
  const fonts = document.fonts as FontFaceSet | undefined;
  if (!fonts?.addEventListener) return () => {};
  fonts.addEventListener("loadingdone", redraw);
  return () => fonts.removeEventListener("loadingdone", redraw);
}
