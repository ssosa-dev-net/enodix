<script lang="ts">
  // The Backups side view (#70): the workspace's hosts that have
  // kept configurations, in tree order, each with when it was last backed
  // up and whether that backup changed anything. A host opens its config
  // history in a tab. It refetches whenever a backup keeps or checks a
  // configuration. It offers to back up a folder; with no backups yet it
  // also says how they are made.
  import { backedUpHosts, versionTime, type BackedUpHost } from "./jobs";
  import { liveJobs } from "./jobs.svelte";
  import {
    inventory,
    jobTargetLabel,
    openBackup,
    openConfigHistory,
  } from "./inventory.svelte";
  import { failing, followChecks } from "./checkReport.svelte";
  import FolderSelect from "./FolderSelect.svelte";
  import { openView } from "./views";
  import { hostNames } from "./workspace";

  const workspace = $derived(inventory.workspace);

  const checks = followChecks();
  const fails = $derived(failing(checks.report).size);

  let hosts = $state<BackedUpHost[] | null>(null);
  let error = $state<string | null>(null);
  /** The folder it offers to back up ("" = the workspace). */
  let folder = $state("");

  $effect(() => {
    void liveJobs.configs;
    // The tree too: a host renamed, moved or gone.
    void inventory.workspace?.revision;
    if (!inventory.workspace?.root) {
      hosts = null;
      return;
    }
    let left = false;
    backedUpHosts().then(
      (list) => {
        if (left) return;
        hosts = list;
        error = null;
      },
      (reason) => {
        if (!left) error = String(reason);
      },
    );
    return () => (left = true);
  });

  const LAST = {
    first: "first backup",
    changed: "changed",
    unchanged: "unchanged",
  } as const;

  const LAST_TITLES = {
    first: "The last backup kept this host's first version",
    changed: "The last backup kept a version that differs from the one before",
    unchanged: "The last backup found the configuration unchanged",
  } as const;

  const names = $derived(workspace ? hostNames(workspace.tree) : null);
  const nameOf = (id: string) => names?.get(id) ?? id;

  /** The host's folder path, for telling hosts of one name apart. */
  function folderOf(id: string) {
    const at = id.lastIndexOf("/");
    return at < 0 ? "" : id.slice(0, at);
  }

  function backUp() {
    const target = { kind: "folder" as const, path: folder };
    openBackup(target, jobTargetLabel(target));
  }
</script>

<div class="backups" data-backups-view>
  <header data-window-bar data-tauri-drag-region="deep">
    <h2>Backups</h2>
  </header>

  {#if !workspace}
    <p class="hint" data-needs-workspace>
      Config backups are kept per workspace: open or create one to see its hosts
      backed up here.
    </p>
  {:else if hosts === null}
    <p class="hint">{error ?? "Loading…"}</p>
  {:else}
    <div class="empty" data-backups-empty={hosts.length === 0 ? "" : undefined}>
      {#if hosts.length === 0}
        <p class="hint">
          No backups yet. A backup reads a device's configuration and keeps a
          version each time it changed.
        </p>
      {/if}
      <div class="row">
        <FolderSelect
          tree={workspace.tree}
          name="backups-folder"
          label="Folder to back up"
          bind:value={folder}
        />
        <button
          data-backups-back-up
          title="Back up the configuration of every host in this folder"
          onclick={backUp}>Back up…</button
        >
      </div>
      <div class="row">
        <button
          data-backups-checks
          title="Check the latest backup of each host against your own rules"
          onclick={() => openView("checks")}>Configuration checks</button
        >
        {#if fails > 0}
          <span class="fails" data-backups-fail={fails}
            >{fails === 1 ? "1 host fails" : `${fails} hosts fail`}</span
          >
        {/if}
      </div>
    </div>
    {#if hosts.length > 0}
      <ul aria-label="Hosts with backups" data-backups={hosts.length}>
        {#each hosts as entry (entry.host)}
          <li>
            <button
              class="host"
              data-backup-host={entry.host}
              data-last={entry.last}
              data-versions={entry.versions}
              data-newest={entry.newest}
              title="Open this host's config history in a tab"
              onclick={() => openConfigHistory(entry.host)}
            >
              <span class="title">{nameOf(entry.host)}</span>
              {#if folderOf(entry.host)}
                <span class="meta">{folderOf(entry.host)}</span>
              {/if}
              <span class="meta">
                {versionTime(entry.lastBackup)} ·
                <span
                  class="last {entry.last}"
                  data-last-backup={entry.last}
                  title={LAST_TITLES[entry.last]}>{LAST[entry.last]}</span
                >
                · {entry.versions}
                {entry.versions === 1 ? "version" : "versions"}
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
  {#if error && hosts !== null}
    <p class="error" role="alert" data-backups-error>{error}</p>
  {/if}
</div>

<style>
  .backups {
    height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    font-size: var(--text-sm);
  }

  header {
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--border);
  }

  h2 {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: var(--space-1-5) 0;
    border-top: 1px solid var(--border);
    overflow: auto;
  }

  li {
    display: flex;
    padding: 0 var(--space-2) 0 var(--space-1-5);
  }

  .host {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    text-align: left;
    border-color: transparent;
    background: none;
    gap: 0;
    min-height: 0;
    padding: var(--space-0-5) var(--space-1-5);
  }

  .host:hover {
    background: var(--surface-raised);
  }

  .host > span {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .last.changed {
    color: var(--accent);
    font-weight: var(--weight-semibold);
  }

  .empty {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-1-5) 0;
    line-height: 1.5;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    padding: 0 var(--space-3);
  }

  .fails {
    align-self: center;
    color: var(--danger);
    font-weight: var(--weight-semibold);
  }

  .hint {
    margin: var(--space-1-5) var(--space-3);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .empty .hint {
    margin: 0 var(--space-3);
  }

  .error {
    margin: var(--space-1-5) var(--space-3);
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
</style>
