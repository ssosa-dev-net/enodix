<script lang="ts">
  // The divider between two parts of a split (#103): drag it to move it,
  // double-click it to even the two parts, or use the arrow keys when it has
  // focus. `ratio` is what the part before it takes of the room the two
  // parts beside it share; the core keeps it.

  interface Props {
    /** "right": the parts sit side by side. */
    direction: "right" | "down";
    ratio: number;
    /** While dragging: the ratio to show, not kept yet; null at the end. */
    onlive: (ratio: number | null) => void;
    /** The ratio to keep; null evens the two parts. */
    oncommit: (ratio: number | null) => void;
  }

  let { direction, ratio, onlive, oncommit }: Props = $props();

  const KEY_STEP = 0.02;
  const MIN = 0.05;

  let drag: { last: number } | null = null;
  // Keys pressed faster than the core answers add up from the last one sent.
  let sent: number | null = null;
  $effect(() => {
    // Answers to earlier keys arrive on the way: only the last clears it.
    if (sent === null || Math.abs(ratio - sent) < 1e-6) sent = null;
  });

  const clamp = (value: number) => Math.min(Math.max(value, MIN), 1 - MIN);
  const across = $derived(direction === "right");

  function ratioAt(element: HTMLElement, event: PointerEvent): number | null {
    const before = element.previousElementSibling?.getBoundingClientRect();
    const after = element.nextElementSibling?.getBoundingClientRect();
    if (!before || !after) return null;
    const own = element.getBoundingClientRect();
    const start = across ? before.left : before.top;
    const end = across ? after.right : after.bottom;
    const size = across ? own.width : own.height;
    const room = end - start - size;
    if (room <= 0) return null;
    const at = (across ? event.clientX : event.clientY) - start - size / 2;
    return clamp(at / room);
  }

  function onpointerdown(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    sent = null;
    drag = { last: ratio };
  }

  function onpointermove(event: PointerEvent) {
    if (!drag) return;
    const next = ratioAt(event.currentTarget as HTMLElement, event);
    if (next === null) return;
    drag.last = next;
    onlive(next);
  }

  function onpointerup() {
    if (!drag) return;
    const { last } = drag;
    drag = null;
    onlive(null);
    if (Math.abs(last - ratio) > 1e-6) oncommit(last);
  }

  function onkeydown(event: KeyboardEvent) {
    const keys = across
      ? { ArrowLeft: -1, ArrowRight: 1 }
      : { ArrowUp: -1, ArrowDown: 1 };
    const step = keys[event.key as keyof typeof keys];
    if (step === undefined) return;
    event.preventDefault();
    sent = clamp((sent ?? ratio) + step * KEY_STEP);
    oncommit(sent);
  }
</script>

<!-- A focusable separator with a value is ARIA's window splitter, which
     takes pointer and arrow-key input; Svelte's check does not know it. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  class="divider {direction}"
  role="separator"
  aria-orientation={across ? "vertical" : "horizontal"}
  aria-label="Resize the panes"
  aria-valuenow={Math.round(ratio * 100)}
  aria-valuemin={Math.round(MIN * 100)}
  aria-valuemax={Math.round((1 - MIN) * 100)}
  tabindex="0"
  title="Drag to resize, double-click to even the panes"
  data-divider={direction}
  {onpointerdown}
  {onpointermove}
  {onpointerup}
  onpointercancel={onpointerup}
  onlostpointercapture={onpointerup}
  ondblclick={() => {
    sent = null;
    oncommit(null);
  }}
  {onkeydown}
></div>

<style>
  .divider {
    flex: none;
    background: var(--border);
    touch-action: none;
  }

  .divider.right {
    width: 4px;
    cursor: col-resize;
  }

  .divider.down {
    height: 4px;
    cursor: row-resize;
  }

  .divider:hover,
  .divider:focus-visible {
    background: color-mix(in srgb, var(--accent) 45%, transparent);
    outline: none;
  }
</style>
