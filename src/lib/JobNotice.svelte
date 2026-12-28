<script lang="ts">
  // A bar of the bottom notices (BottomNotices.svelte): a job still
  // running, a window not answering (`hung`), sessions not brought back.
  // Its text and buttons are the caller's; `ondismiss` adds the bar's close
  // icon.
  import X from "@lucide/svelte/icons/x";
  import type { Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";

  interface Props extends HTMLAttributes<HTMLDivElement> {
    /** A window not answering: marked as a warning. */
    hung?: boolean;
    ondismiss?: () => void;
    /** The close icon's `data-job-notice`. */
    dismissMark?: string;
    children: Snippet;
  }

  let {
    hung = false,
    ondismiss,
    dismissMark,
    children,
    ...rest
  }: Props = $props();
</script>

<div class="job-notice" class:hung {...rest}>
  {@render children()}
  {#if ondismiss}
    <button
      type="button"
      class="compact dismiss"
      data-job-notice={dismissMark}
      aria-label="Dismiss"
      onclick={ondismiss}><X size={14} aria-hidden="true" /></button
    >
  {/if}
</div>

<style>
  .job-notice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2) var(--space-1-5) var(--space-3);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  .job-notice.hung {
    border-color: var(--warning);
  }

  .job-notice :global(.dismiss) {
    border-color: transparent;
    background: none;
    width: var(--control-height-small);
    height: var(--control-height-small);
    padding: 0;
    color: var(--muted);
  }
</style>
