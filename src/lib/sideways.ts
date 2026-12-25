// A row that scrolls sideways when it does not fit (a pane's tabs, the
// buttons of a narrow Files tab). It has no scrollbar: on Linux that one lies
// over the row and takes the clicks meant for what is under it.

/** For `onwheel` of such a row: the wheel moves it. */
export function wheelSideways(event: WheelEvent) {
  const bar = event.currentTarget as HTMLElement;
  if (bar.scrollWidth <= bar.clientWidth) return;
  const by = event.deltaX !== 0 ? event.deltaX : event.deltaY;
  if (by === 0) return;
  event.preventDefault();
  bar.scrollLeft += by;
}
