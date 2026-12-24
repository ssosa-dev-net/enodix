<script lang="ts">
  import Archive from "@lucide/svelte/icons/archive";
  import FileCode from "@lucide/svelte/icons/file-code";
  import FileDown from "@lucide/svelte/icons/file-down";
  import FileInput from "@lucide/svelte/icons/file-input";
  import FileUp from "@lucide/svelte/icons/file-up";
  import FolderInput from "@lucide/svelte/icons/folder-input";
  import FolderPlus from "@lucide/svelte/icons/folder-plus";
  import Play from "@lucide/svelte/icons/play";
  import ScanSearch from "@lucide/svelte/icons/scan-search";
  import ServerPlus from "@lucide/svelte/icons/server-plus";
  import Table from "@lucide/svelte/icons/table";
  import Trash from "@lucide/svelte/icons/trash";
  import IconButton from "./IconButton.svelte";
  import CopyButton from "./CopyButton.svelte";
  import SettingsPanel from "./SettingsPanel.svelte";
  import TagEditor from "./TagEditor.svelte";
  import {
    effectiveSettings,
    inventory,
    move,
    newFolder,
    newHost,
    openBackup,
    openEnrich,
    openCsvImport,
    openJob,
    openScript,
    openFetchFile,
    openSendFile,
    openNornirImport,
    openSessionImport,
    openSshConfigImport,
    remove,
    renameTo,
    saveFolderSettings,
    setFolderDescription,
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

  /**
   * Saves the description typed in `box`; afterwards that shows what the
   * file holds, which is the old one if the edit was refused.
   */
  async function saveDescription(box: HTMLTextAreaElement) {
    await setFolderDescription(workspace, folder.path, box.value);
    // Another item may be shown by now, or none.
    if (box.isConnected) box.value = folder.description ?? "";
  }
</script>

<div class="details" aria-label="Folder details">
  <header>
    <h2>{folder.name}</h2>
    <span class="file">
      {isRoot ? inventory.workspace?.root : folder.path}
      · {hosts === 1 ? "1 host" : `${hosts} hosts`}
    </span>
    <div class="actions more" aria-label="Actions">
      <IconButton
        icon={FolderPlus}
        label="New folder…"
        title="New folder in this folder"
        onclick={() => newFolder(folder.path)}
      />
      <IconButton
        icon={ServerPlus}
        label="New host…"
        title="New host in this folder"
        onclick={() => newHost(folder.path)}
      />
      <IconButton
        icon={Table}
        label="Import CSV…"
        data-folder-import
        title="Import hosts from a CSV file into this folder"
        onclick={() => openCsvImport(folder.path)}
      />
      <IconButton
        icon={FileInput}
        label="Import Nornir…"
        data-folder-nornir-import
        title="Import hosts from a Nornir inventory into this folder"
        onclick={() => openNornirImport(folder.path)}
      />
      <IconButton
        icon={FileInput}
        label="Import SSH config…"
        data-folder-ssh-config-import
        title="Import hosts from an OpenSSH config file (~/.ssh/config) into this folder"
        onclick={() => openSshConfigImport(folder.path)}
      />
      <IconButton
        icon={FileInput}
        label="Import SecureCRT…"
        data-folder-securecrt-import
        title="Import sessions from a SecureCRT export or Sessions folder into this folder"
        onclick={() => openSessionImport("securecrt", folder.path)}
      />
      <IconButton
        icon={FileInput}
        label="Import MobaXterm…"
        data-folder-mobaxterm-import
        title="Import sessions from a MobaXterm export or MobaXterm.ini into this folder"
        onclick={() => openSessionImport("mobaxterm", folder.path)}
      />
      <IconButton
        icon={FileInput}
        label="Import PuTTY or KiTTY…"
        data-folder-putty-import
        title="Import sessions from PuTTY or KiTTY into this folder"
        onclick={() => openSessionImport("putty", folder.path)}
      />
      <IconButton
        icon={Play}
        label="Run snippet…"
        data-folder-run-snippet
        title="Run a saved snippet on every host in this folder, as a job"
        onclick={() =>
          openJob({ kind: "folder", path: folder.path }, folder.name)}
      />
      <IconButton
        icon={FileCode}
        label="Run script…"
        data-folder-run-script
        title="Run a Python script of the workspace for every host in this folder, as a job"
        onclick={() =>
          openScript({ kind: "folder", path: folder.path }, folder.name)}
      />
      <IconButton
        icon={FileUp}
        label="Send file…"
        data-folder-send-file
        title="Send a file from this computer to every host in this folder, as a job"
        onclick={() =>
          openSendFile({ kind: "folder", path: folder.path }, folder.name)}
      />
      <IconButton
        icon={FileDown}
        label="Fetch file…"
        data-folder-fetch-file
        title="Fetch a named file from every host in this folder into a folder on this computer, as a job"
        onclick={() =>
          openFetchFile({ kind: "folder", path: folder.path }, folder.name)}
      />
      <IconButton
        icon={Archive}
        label="Back up configs"
        data-folder-back-up
        title="Fetch the configuration of every host in this folder and keep each in its host's config history if it changed"
        onclick={() =>
          openBackup({ kind: "folder", path: folder.path }, folder.name)}
      />
      <IconButton
        icon={ScanSearch}
        label="Fill in from devices…"
        data-folder-enrich
        title="Ask every host in this folder for its vendor, model, serial number and OS version (NAPALM), then review what to fill in"
        onclick={() =>
          openEnrich({ kind: "folder", path: folder.path }, folder.name)}
      />
      {#if !isRoot}
        <button title="Move this folder" onclick={() => move(item)}
          ><FolderInput size={15} aria-hidden="true" /><span
            class="visually-hidden">Move…</span
          ></button
        >
        <IconButton
          icon={Trash}
          variant="danger"
          label="Delete"
          title="Delete this folder"
          onclick={() => remove(item)}
        />
      {/if}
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
    <span class="row">
      <textarea
        name="folder-description"
        aria-label="Description"
        rows="4"
        value={folder.description ?? ""}
        onchange={(event) => saveDescription(event.currentTarget)}></textarea>
      <CopyButton value={folder.description ?? ""} what="description" />
    </span>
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

  /* One quiet row of icons: each button keeps its name for screen readers
     and shows it as its tooltip. */
  .actions.more {
    gap: var(--space-0-5);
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

  .row input,
  .row textarea {
    flex: 1;
    width: 100%;
  }

  textarea {
    resize: vertical;
  }
</style>
