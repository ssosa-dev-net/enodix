<script lang="ts" module>
  import type { MenuItem } from "./Menu.svelte";

  /** One of a session's actions, as its header's menu, its tab's context
   * menu and the palette offer them (#67). */
  export interface SessionAction extends MenuItem {
    /** Its `data-session-action`. */
    id: string;
  }

  /** A way the window offers to move a session to another window (#84,
   * #85), shown as one of its actions. */
  export interface SessionMove extends Omit<SessionAction, "disabled"> {
    /** What it does, as the entry's tooltip while it is allowed (its id
     * is also a `data-<id>` marker). */
    title: string;
    /** Why the window cannot make it now, beyond the session's own
     * reasons; null: it can. */
    refusal?: () => string | null;
  }
</script>

<script lang="ts">
  import Menu from "./Menu.svelte";

  interface Props {
    entries: SessionAction[];
    /** Where it opens: its top left corner, kept inside the window. */
    x: number;
    y: number;
    /** `x` is its right edge instead. */
    alignRight?: boolean;
    /** The control that opens it, whose own click toggles it. */
    opener?: Element | null;
    onclose: () => void;
  }

  let { entries, x, y, alignRight, opener = null, onclose }: Props = $props();
</script>

<Menu
  {entries}
  {x}
  {y}
  {alignRight}
  {opener}
  {onclose}
  label="Session"
  marker="data-session-action"
  attributes={{ "data-session-actions": "" }}
/>
