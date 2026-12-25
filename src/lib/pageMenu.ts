// No menu of the web engine's own on the page (#543). A right-click where the
// app has no menu shows the engine's (WebView2, WebKitGTK), and its Reload
// loads the page anew, which in the main window ends every session. The
// engine's menu stays where it is about text and has no Reload: in a field,
// on selected text, and in a terminal, where xterm.js puts its field under
// the pointer for it (a right-click that pastes is the terminal's own).

const TEXT = [
  "input:not([type=checkbox], [type=radio], [type=range], [type=button])",
  "textarea",
  "[contenteditable]",
  ".xterm",
].join(", ");

function onSelection({ clientX: x, clientY: y }: MouseEvent): boolean {
  const selection = document.getSelection();
  if (!selection || selection.isCollapsed) return false;
  return [...selection.getRangeAt(0).getClientRects()].some(
    (rect) =>
      x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom,
  );
}

/** Turns the engine's menu off in this window but for text. */
export function noPageMenu() {
  window.addEventListener("contextmenu", (event) => {
    const at = event.target;
    const text = at instanceof Element && at.closest(TEXT) !== null;
    if (!text && !onSelection(event)) event.preventDefault();
  });
}
