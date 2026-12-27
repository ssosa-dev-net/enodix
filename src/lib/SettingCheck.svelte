<script lang="ts">
  // A setting that is on or off: a tick, said in words beside it.
  import type { Snippet } from "svelte";
  import SettingRow from "./SettingRow.svelte";

  interface Props {
    label: string;
    name: string;
    checked: boolean;
    title?: string;
    onchange: (checked: boolean) => void;
    children: Snippet;
    /** What stands behind the words (a button). */
    after?: Snippet;
  }

  let { label, name, checked, title, onchange, children, after }: Props =
    $props();
</script>

<SettingRow {label} for={name}>
  <div class="line">
    <label {title}>
      <input
        id={name}
        {name}
        type="checkbox"
        {checked}
        onchange={(event) => onchange(event.currentTarget.checked)}
      />
      <span>{@render children()}</span>
    </label>
    {@render after?.()}
  </div>
</SettingRow>

<style>
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    min-height: 28px;
  }

  label {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    line-height: 1.5;
  }

  input {
    flex: none;
    translate: 0 1px;
  }
</style>
