<script lang="ts">
  import { tick } from "svelte";
  import { HEX_CAPTURE_BYTES, type HexCapture } from "./hexdump";

  interface Props {
    /** What the session sent, kept by its terminal (never by this view). */
    capture: HexCapture;
    /** Changes whenever the capture does: the view redraws on it. */
    revision: number;
    onclose: () => void;
  }

  let { capture, revision, onclose }: Props = $props();

  let paused = $state(false);
  /** Bumped by the view's own changes (Clear). */
  let own = $state(0);
  let copied = $state(false);
  let dumpBox = $state<HTMLPreElement>();
  let stuck = true;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const dump = $derived.by(() => {
    void revision;
    void own;
    return capture.dump();
  });
  const kept = $derived.by(() => {
    void revision;
    void own;
    return capture.length;
  });

  // Follows the newest bytes unless the user scrolled up.
  $effect(() => {
    void dump;
    if (!dumpBox || !stuck) return;
    void tick().then(() => {
      if (dumpBox) dumpBox.scrollTop = dumpBox.scrollHeight;
    });
  });

  function scrolled() {
    if (!dumpBox) return;
    stuck =
      dumpBox.scrollHeight - dumpBox.scrollTop - dumpBox.clientHeight < 24;
  }

  function togglePause() {
    paused = !paused;
    capture.capturing = !paused;
  }

  async function copy() {
    clearTimeout(timer);
    try {
      await navigator.clipboard.writeText(capture.dump());
      copied = true;
    } catch {
      copied = false;
    }
    timer = setTimeout(() => (copied = false), 1500);
  }

  function clear() {
    capture.clear();
    own++;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  class="hex"
  data-hex-view
  aria-label="Hex view of what the device sends"
  onkeydown={(event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onclose();
    }
  }}
>
  <header>
    <strong>Hex view</strong>
    <span class="note" data-hex-note
      >The last {HEX_CAPTURE_BYTES / 1024} KiB received, {kept} kept. Display only:
      nothing is sent.</span
    >
    {#if paused}<span class="paused" data-hex-paused>Paused</span>{/if}
    <span class="tools">
      <button
        type="button"
        class="compact"
        data-hex-pause
        aria-pressed={paused}
        title={paused ? "Capture received bytes again" : "Stop capturing"}
        onclick={togglePause}>{paused ? "Resume" : "Pause"}</button
      >
      <button
        type="button"
        class="compact"
        data-hex-copy
        title="Copy the dump as text"
        onclick={copy}>{copied ? "Copied" : "Copy"}</button
      >
      <button
        type="button"
        class="compact"
        data-hex-clear
        title="Forget the captured bytes (the terminal and the log keep theirs)"
        onclick={clear}>Clear</button
      >
      <button
        type="button"
        class="compact"
        data-hex-close
        aria-label="Close the hex view"
        title="Close (Escape)"
        onclick={onclose}>&times;</button
      >
    </span>
  </header>
  <!-- Focusable so the keyboard can scroll it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <pre
    data-hex-dump
    role="region"
    aria-label="Hex dump"
    tabindex="0"
    bind:this={dumpBox}
    onscroll={scrolled}>{dump}</pre>
</section>

<style>
  .hex {
    position: absolute;
    inset: auto 0 0 0;
    z-index: 2;
    display: flex;
    flex-direction: column;
    height: 45%;
    min-height: 8rem;
    background: var(--dialog);
    border-top: 1px solid var(--border-strong);
    box-shadow: var(--shadow-small);
    font-size: var(--text-xs);
  }

  header {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
  }

  .note {
    color: var(--muted);
  }

  .paused {
    color: var(--warning);
  }

  .tools {
    margin-left: auto;
    display: inline-flex;
    gap: var(--space-1-5);
  }

  pre {
    flex: 1 1 auto;
    min-height: 0;
    margin: 0;
    padding: var(--space-1) var(--space-2);
    overflow: auto;
    background: var(--terminal);
    color: var(--text);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    line-height: 1.4;
    user-select: text;
  }
</style>
