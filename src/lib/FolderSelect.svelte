<script lang="ts">
  // The folder a job runs on, chosen beside the button that starts it (the
  // Jobs and the Config backups views); "" is the whole workspace.
  import type { Folder } from "./workspace";

  interface Props {
    tree: Folder;
    value: string;
    name: string;
    label: string;
  }

  let { tree, value = $bindable(), name, label }: Props = $props();

  /** Every folder below `folder`, itself first. */
  function folders(folder: Folder): Folder[] {
    return [folder, ...folder.folders.flatMap(folders)];
  }
  const all = $derived(folders(tree));

  // The folder is gone: back to the whole workspace, as the list shows.
  $effect(() => {
    if (!all.some(({ path }) => path === value)) value = "";
  });
</script>

<select {name} aria-label={label} bind:value>
  {#each all as entry (entry.path)}
    <option value={entry.path}
      >{entry.path === "" ? `${entry.name} (all hosts)` : entry.path}</option
    >
  {/each}
</select>

<style>
  select {
    flex: 1;
    min-width: 0;
  }
</style>
