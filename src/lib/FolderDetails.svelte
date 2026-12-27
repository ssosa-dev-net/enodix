<script lang="ts">
  import Button from "./Button.svelte";
  import MenuButton from "./MenuButton.svelte";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import { folderEntries, importEntries } from "./itemMenus";
  import CopyButton from "./CopyButton.svelte";
  import FolderDescription from "./FolderDescription.svelte";
  import SettingsPanel from "./SettingsPanel.svelte";
  import TagEditor from "./TagEditor.svelte";
  import {
    effectiveSettings,
    inventory,
    newHost,
    openJob,
    renameTo,
    saveFolderSettings,
    setFolderTags,
    workspaceHere,
  } from "./inventory.svelte";
  import { allHosts, type Folder } from "./workspace";

  interface Props {
    folder: Folder;
  }

  let { folder }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const item = $derived({ kind: "folder" as const, path: folder.path });
  const isRoot = $derived(folder.path === "");
  const effective = effectiveSettings(() => item);
  const hostIds = $derived(
    inventory.workspace
      ? allHosts(inventory.workspace.tree).map((host) => host.id)
      : [],
  );

  function countHosts(folder: Folder): number {
    return (
      folder.hosts.length +
      folder.folders.reduce((sum, child) => sum + countHosts(child), 0)
    );
  }
  const hosts = $derived(countHosts(folder));
</script>

<div class="details" aria-label="Folder details">
  <header>
    <h2>{folder.name}</h2>
    <span class="file">
      {isRoot ? inventory.workspace?.root : folder.path}
      · {hosts === 1 ? "1 host" : `${hosts} hosts`}
    </span>
    <div class="actions" aria-label="Actions">
      <Button size="compact" onclick={() => newHost(folder.path)}
        >New host…</Button
      >
      <MenuButton
        label="Import"
        entries={importEntries(() => folder.path)}
        marker="data-folder-import"
        data-folder-import-menu
        title="Import hosts into this folder"
      />
      <Button
        size="compact"
        data-folder-run-snippet
        title="Run a saved snippet on every host in this folder, as a job"
        onclick={() =>
          openJob({ kind: "folder", path: folder.path }, folder.name)}
        >Run snippet…</Button
      >
      <MenuButton
        label="More actions"
        icon={Ellipsis}
        iconOnly
        marker="data-folder-action"
        data-folder-menu
        entries={folderEntries(folder, {})}
      />
    </div>
  </header>

  <section aria-label="Device" data-details-section="device">
    <h3>Device</h3>
    {#if !isRoot}
      <label class="field">
        <span>Name</span>
        <span class="row">
          <input
            name="folder-name"
            value={folder.name}
            spellcheck="false"
            onchange={(event) =>
              renameTo(workspace, item, event.currentTarget.value)}
          />
          <CopyButton value={folder.name} what="name" />
        </span>
      </label>
    {/if}
    <SettingsPanel
      part="device"
      {item}
      settings={folder.settings}
      effective={effective.current}
      {hostIds}
      onchange={(change) => saveFolderSettings(workspace, folder.path, change)}
    />
  </section>

  <section aria-label="Connection" data-details-section="connection">
    <h3>Connection</h3>
    <SettingsPanel
      part="connection"
      {item}
      settings={folder.settings}
      effective={effective.current}
      {hostIds}
      onchange={(change) => saveFolderSettings(workspace, folder.path, change)}
    />
  </section>

  <div data-details-section="tags">
    <TagEditor
      tags={folder.tags}
      effective={effective.current?.tags ?? null}
      {item}
      onchange={(change) => setFolderTags(workspace, folder.path, change)}
    />
  </div>

  <section aria-label="Description" data-details-section="description">
    <h3>Description</h3>
    {#key folder.path}
      <FolderDescription
        {workspace}
        path={folder.path}
        description={folder.description}
      />
    {/key}
  </section>
</div>

<style>
  .details {
    display: grid;
    gap: var(--space-4);
    padding: var(--space-3);
    font-size: var(--text-sm);
  }

  header {
    display: grid;
    gap: var(--space-1);
  }

  h2 {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .file {
    color: var(--muted);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  section {
    display: grid;
    gap: var(--space-1-5);
  }

  h3 {
    margin: 0 0 var(--space-1-5);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    margin-top: var(--space-1);
  }

  .field {
    display: grid;
    gap: var(--space-0-5);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .field > span:first-child {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  .row input {
    flex: 1;
    width: 100%;
  }
</style>
