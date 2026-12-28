<script lang="ts">
  // A section of the Jobs side view under a heading that folds it: the saved
  // jobs, the schedules. What is given beside these goes on the section.
  import type { Snippet } from "svelte";
  import type { HTMLAttributes, HTMLButtonAttributes } from "svelte/elements";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";

  interface Props extends Omit<HTMLAttributes<HTMLElement>, "title" | "class"> {
    title: string;
    /** Shown beside the title; 0: nothing. */
    count: number;
    /** More attributes of the button that folds it. */
    toggle: HTMLButtonAttributes & Record<`data-${string}`, unknown>;
    /** Beside the heading while it is open. */
    actions?: Snippet;
    children: Snippet;
  }

  let { title, count, toggle, actions, children, ...rest }: Props = $props();

  let open = $state(true);
</script>

<section class="folding" {...rest}>
  <header>
    <button
      class="toggle"
      aria-expanded={open}
      {...toggle}
      onclick={() => (open = !open)}
    >
      <span class="caret" aria-hidden="true"
        >{#if open}<ChevronDown size={14} />{:else}<ChevronRight
            size={14}
          />{/if}</span
      >
      {title}
      {#if count > 0}<span class="count">{count}</span>{/if}
    </button>
    {#if open}{@render actions?.()}{/if}
  </header>
  {#if open}
    <div class="body">{@render children()}</div>
  {/if}
</section>

<style>
  .folding {
    flex: 0 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border);
  }

  header {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1) var(--space-3);
    background: var(--surface);
  }

  .toggle {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: var(--space-1-5);
    border-color: transparent;
    background: none;
    min-height: 0;
    padding: var(--space-0-5) 0;
    font-weight: var(--weight-semibold);
    text-align: left;
  }

  .caret {
    width: 0.8rem;
    color: var(--muted);
  }

  .count {
    color: var(--muted);
    font-weight: normal;
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .body {
    min-height: 0;
    overflow: auto;
    padding: var(--space-0-5) 0 var(--space-1-5);
  }
</style>
