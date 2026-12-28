<script lang="ts">
  // A bar under a session's terminal: what it says, then its buttons. Its
  // text (class `reason`), a smaller remark (`hint`) and its buttons are the
  // caller's; `ondismiss` adds Dismiss at its end.
  import type { Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";

  interface Props extends HTMLAttributes<HTMLDivElement> {
    /** `run`: something that runs, or a question; `failed`: it went wrong;
     * `warning`: that, in the warning's colour; `quiet`: a remark; `ended`:
     * the session is over. */
    tone?: "run" | "failed" | "warning" | "quiet" | "ended";
    /** Buttons of the ordinary size, not the compact one. */
    large?: boolean;
    ondismiss?: () => void;
    /** The attribute that marks Dismiss (`data-paste-dismiss`). */
    dismissMark?: string;
    children: Snippet;
  }

  let {
    tone = "run",
    large = false,
    ondismiss,
    dismissMark,
    children,
    ...rest
  }: Props = $props();
</script>

<div class="bar" data-tone={tone} data-large={large || undefined} {...rest}>
  {@render children()}
  {#if ondismiss}
    <button
      type="button"
      {...dismissMark ? { [dismissMark]: "" } : {}}
      onclick={ondismiss}>Dismiss</button
    >
  {/if}
</div>

<style>
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-0-5) var(--space-2);
    padding: var(--space-1) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--accent);
    font-size: var(--text-sm);
  }

  .bar[data-tone="failed"] {
    border-top-color: var(--warning);
  }

  .bar[data-tone="warning"] {
    padding-block: var(--space-1-5);
    border-top-color: var(--warning);
    color: var(--warning);
  }

  .bar[data-tone="quiet"] {
    border-top-color: var(--border);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .bar[data-tone="ended"] {
    padding-block: var(--space-1-5);
    border-top-color: var(--danger-fill);
  }

  .bar :global(.reason) {
    flex: 1 1 14rem;
  }

  .bar:not([data-tone="ended"]) :global(.reason) {
    overflow-wrap: anywhere;
  }

  .bar[data-tone="warning"] :global(.reason::first-letter),
  .bar[data-tone="ended"] :global(.reason::first-letter) {
    text-transform: uppercase;
  }

  .bar :global(.hint) {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .bar:not([data-large]) :global(button) {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }
</style>
