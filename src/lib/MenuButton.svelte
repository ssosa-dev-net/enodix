<script lang="ts" module>
  export type {
    MenuEntry,
    MenuGroup,
    MenuItem,
    MenuSeparator,
  } from "./Menu.svelte";
</script>

<script lang="ts">
  // A button that opens a menu of actions (#10). Enter, Space or the Down
  // or Up arrow open it with the first (or last) entry focused; the rest is
  // the menu's own (Menu.svelte).
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import type { HTMLButtonAttributes } from "svelte/elements";
  import Button from "./Button.svelte";
  import Menu, { type MenuEntry, type MenuItem } from "./Menu.svelte";

  interface Props extends Omit<HTMLButtonAttributes, "children"> {
    /** The button's text. */
    label: string;
    entries: MenuEntry[];
    variant?: "primary" | "secondary" | "ghost" | "danger";
    size?: "default" | "compact";
    /** A lucide icon before the text. */
    icon?: MenuItem["icon"];
    /** Only the icon shows; the text is its name and tooltip. */
    iconOnly?: boolean;
    /** The attribute that holds each entry's id. */
    marker?: `data-${string}`;
    /** Attributes of the menu itself. */
    menuAttributes?: Record<`data-${string}`, string>;
  }

  let {
    label,
    entries,
    variant = "secondary",
    size = "compact",
    icon: Icon,
    iconOnly = false,
    marker,
    menuAttributes,
    ...rest
  }: Props = $props();

  /** Where the menu is open, and which entry takes the keys first. */
  let open = $state<{
    x: number;
    y: number;
    above: number;
    opening: "first" | "last";
  } | null>(null);
  let trigger = $state<HTMLButtonElement | null>(null);

  function openMenu(opening: "first" | "last") {
    if (!trigger) return;
    // The menu gives the keys back to what has them now.
    trigger.focus();
    const from = trigger.getBoundingClientRect();
    open = { x: from.left, y: from.bottom + 2, above: from.top - 2, opening };
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      openMenu(event.key === "ArrowDown" ? "first" : "last");
    }
  }
</script>

<Button
  bind:element={trigger}
  {variant}
  {size}
  title={iconOnly ? label : undefined}
  aria-label={iconOnly ? label : undefined}
  {...rest}
  aria-haspopup="menu"
  aria-expanded={open !== null}
  onclick={() => (open ? (open = null) : openMenu("first"))}
  {onkeydown}
>
  {#if Icon}<Icon size={iconOnly ? 16 : 14} aria-hidden="true" />{/if}
  {#if !iconOnly}
    <span class="menu-label">{label}</span>
    <ChevronDown size={12} aria-hidden="true" />
  {/if}
</Button>
{#if open}
  <Menu
    {entries}
    {label}
    {marker}
    attributes={menuAttributes}
    {...open}
    opener={trigger}
    onclose={() => (open = null)}
  />
{/if}

<style>
  :global(.btn[aria-haspopup="menu"]) {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .menu-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
