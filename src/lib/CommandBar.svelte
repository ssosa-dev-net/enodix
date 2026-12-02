<script lang="ts">
  // The command window (#119): a bar under the terminals where a line, or
  // several, is written and corrected first, and sent with Enter to the
  // active session, the multi-send group or the sessions the window shows.
  // Nothing is sent before Enter. The bar only holds the text and reports
  // the send: the window sends it by its paste path, so the production
  // question and the line-break question apply as to any paste.
  import X from "@lucide/svelte/icons/x";
  import { tick } from "svelte";
  import {
    COMMAND_TARGETS,
    commandText,
    type CommandTarget,
    type CommandWindow,
  } from "./commandWindow.svelte";

  /** What a target reaches now: how many sessions, and the reason it
   * reaches none (null: it can be sent to). */
  export interface Reach {
    count: number;
    why: string | null;
  }

  interface Props {
    cmd: CommandWindow;
    reach: Record<CommandTarget, Reach>;
    /** Enter: send `text` (its line breaks and a last one) to `target`.
     * False: it could not be sent (the field keeps the text). */
    onsend: (text: string, target: CommandTarget) => boolean | void;
    /** Escape or the close button: hand the keys back to the terminal. */
    onclose: () => void;
  }

  let { cmd, reach, onsend, onclose }: Props = $props();

  let field = $state<HTMLTextAreaElement>();

  const rows = $derived(Math.min(5, cmd.text.split("\n").length));
  const refused = $derived(reach[cmd.target].why);

  // Taken into the field when the bar opens, and when its key is pressed
  // again while it is open.
  $effect(() => {
    void cmd.focusRequest;
    field?.focus();
  });

  function send() {
    if (refused !== null) return;
    if (onsend(commandText(cmd.text), cmd.target) === false) return;
    cmd.sent(cmd.text);
    void tick().then(() => field?.focus());
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onclose();
      return;
    }
    // Enter sends; Shift+Enter writes a new line (Alt and Ctrl too leave it
    // alone: they are the app's or the system's).
    if (
      event.key === "Enter" &&
      !event.shiftKey &&
      !event.ctrlKey &&
      !event.altKey
    ) {
      event.preventDefault();
      send();
      return;
    }
    if (event.shiftKey || event.ctrlKey || event.altKey || event.metaKey)
      return;
    // Up and Down walk the history from the first and last line of the
    // field, so they still move the caret between lines of a longer text.
    const start = field?.selectionStart ?? 0;
    const end = field?.selectionEnd ?? 0;
    if (start !== end) return;
    if (event.key === "ArrowUp" && !cmd.text.slice(0, start).includes("\n")) {
      if (cmd.older()) {
        event.preventDefault();
        void tick().then(() => field?.setSelectionRange(0, 0));
      }
    } else if (
      event.key === "ArrowDown" &&
      !cmd.text.slice(end).includes("\n")
    ) {
      if (cmd.newer()) {
        event.preventDefault();
        void tick().then(() => {
          const at = cmd.text.length;
          field?.setSelectionRange(at, at);
        });
      }
    }
  }
</script>

<div
  class="bar"
  role="group"
  aria-label="Command window"
  data-command-window
  data-command-target={cmd.target}
  data-command-history={cmd.history.length}
>
  <div class="targets" role="radiogroup" aria-label="Send to">
    {#each COMMAND_TARGETS as { target, name } (target)}
      {@const why = reach[target].why}
      <label
        class="target"
        class:chosen={cmd.target === target}
        class:unavailable={why !== null}
        title={why ?? undefined}
      >
        <input
          type="radio"
          name="command-target"
          value={target}
          checked={cmd.target === target}
          data-command-target-option={target}
          data-command-target-count={reach[target].count}
          onchange={() => (cmd.target = target)}
        />
        {name}{#if target !== "session"}<span class="count"
            >{reach[target].count}</span
          >{/if}
      </label>
    {/each}
  </div>
  <textarea
    bind:this={field}
    bind:value={cmd.text}
    {rows}
    name="command-text"
    aria-label="Command to send"
    placeholder="Write a line, then Enter sends it (Shift+Enter: a new line)"
    spellcheck="false"
    autocomplete="off"
    autocapitalize="off"
    data-command-input
    oninput={() => cmd.edited()}
    {onkeydown}></textarea>
  <button
    type="button"
    class="compact primary send"
    data-command-send
    disabled={refused !== null}
    title={refused ?? "Send (Enter)"}
    onclick={send}
  >
    Send
  </button>
  <button
    type="button"
    class="compact close"
    data-command-close
    title="Close the command window (Escape)"
    aria-label="Close the command window"
    onclick={onclose}
  >
    <X size={12} aria-hidden="true" />
  </button>
  {#if refused !== null}
    <p class="why" data-command-why role="status">{refused}</p>
  {/if}
</div>

<style>
  .bar {
    box-sizing: border-box;
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--surface);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
    min-width: 0;
  }

  .bar[data-command-target="group"] {
    border-top-color: var(--multi-send);
  }

  .targets {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    align-items: center;
    min-height: var(--control-height-small);
  }

  .target {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding: 0 var(--space-2);
    height: var(--control-height-small);
    color: var(--muted);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }

  .target:hover {
    background: var(--selected);
  }

  .target.chosen {
    color: var(--text);
    background: var(--surface-raised);
    border-color: var(--accent);
  }

  .target.chosen:has(input[data-command-target-option="group"]) {
    border-color: var(--multi-send);
    color: var(--multi-send-text);
    background: var(--multi-send-bg);
  }

  .target.unavailable {
    color: var(--faint);
    border-style: dashed;
  }

  .target input {
    margin: 0;
  }

  .target:has(input:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .count {
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }

  textarea {
    flex: 1 1 16rem;
    min-width: 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    resize: none;
    line-height: 1.4;
  }

  .send,
  .close {
    flex: none;
    align-self: flex-start;
  }

  .close {
    color: var(--muted);
    border-color: transparent;
  }

  .why {
    flex: 1 0 100%;
    margin: 0;
    color: var(--muted);
  }
</style>
