<script lang="ts">
  // A host's config history, in its tab (#70; one tab per host): the kept
  // versions, what each changed (a diff of any two), its text, copy, save to
  // a folder and back up now. It opens on what the newest version changed. It refetches whenever a backup keeps or checks a
  // configuration. It can open in a window of its own and dock back (#78).
  import { tick, untrack } from "svelte";
  import ConfigSearchPanel from "./ConfigSearchPanel.svelte";
  import { visible } from "./visible";
  import {
    backedUpHosts,
    compareHostConfigs,
    configVersion,
    configVersions,
    diffConfigs,
    exportConfig,
    configTextForExport,
    versionTime,
    type BackedUpHost,
    type ConfigVersion,
    type DiffLine,
  } from "./jobs";
  import { liveJobs } from "./jobs.svelte";
  import {
    configAt,
    inventory,
    openBackup,
    openConfigHistory,
    workspaceHere,
  } from "./inventory.svelte";
  import { findHost, hostNames, pickWorkspaceFolder } from "./workspace";
  import { backUpInMainWindow, detachConfigs, dockBack } from "./windows";

  interface Props {
    /** The host whose history is shown. */
    host: string;
    /** Shown in a window of its own (#78): it docks back, and Back up now
     * opens the backup's tab in the main window. */
    detached?: boolean;
    /** Closes its tab (after it opened in a window). */
    onclose?: () => void;
  }

  let { host, detached = false, onclose }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const name = $derived(
    (inventory.workspace && findHost(inventory.workspace.tree, host)?.name) ??
      host,
  );

  let versions = $state<ConfigVersion[] | null>(null);
  /** The version whose text is shown. */
  let selected = $state<string | null>(null);
  let text = $state("");
  /** The version `text` holds ("" while it loads). */
  let textOf = $state("");
  /** Whether the changes are shown, not the text. */
  let changes = $state(true);
  /** Counts the times the versions' diff was asked for again. */
  let asked = $state(0);
  let diffBox = $state<HTMLElement>();
  /** The line it was opened at (from 1), and the version that has it. */
  let marked = $state<{ version: string; line: number } | null>(null);
  let markedLine = $state<HTMLElement>();
  /** The text around the marked line. */
  const parts = $derived.by(() => {
    if (marked === null || marked.version !== textOf) return null;
    const lines = text.split("\n");
    const at = marked.line - 1;
    if (at < 0 || at >= lines.length) return null;
    return {
      before: lines
        .slice(0, at)
        .map((line) => `${line}\n`)
        .join(""),
      line: lines[at],
      after: lines
        .slice(at + 1)
        .map((line) => `\n${line}`)
        .join(""),
    };
  });
  /** The two versions to diff: older, then newer. */
  let older = $state("");
  let newer = $state("");
  let diff = $state<DiffLine[] | null>(null);
  /** What a diff of two hosts compares (none for two versions of one). */
  let diffCaption = $state<string | null>(null);
  /** The search over every host's latest configuration is open. */
  let searching = $state(false);
  /** The other hosts with a backup, to compare this one's latest with. */
  let others = $state<BackedUpHost[]>([]);
  let otherHost = $state("");
  let exportFolder = $state("");
  let notice = $state<string | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);

  async function attempt(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = null;
    notice = null;
    try {
      await action();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  // Refetched when a backup kept or checked a configuration.
  $effect(() => {
    void liveJobs.configs;
    let left = false;
    configVersions(workspace, host).then(
      (list) => {
        if (left) return;
        untrack(() => {
          const newest = list[0]?.id ?? "";
          // A new version (or the first list): show it, and compare it
          // with the one before.
          if (newest !== (versions?.[0]?.id ?? null)) {
            selected = newest || null;
            newer = newest;
            older = list[1]?.id ?? newest;
            changes = list.length > 1;
          }
          if (!list.some((v) => v.id === selected)) selected = newest || null;
          if (!list.some((v) => v.id === newer)) newer = newest;
          if (!list.some((v) => v.id === older)) older = list[1]?.id ?? newest;
          versions = list;
        });
      },
      (reason) => {
        if (!left) error = String(reason);
      },
    );
    return () => (left = true);
  });

  // Opened at a line (a finding of a check): its version's text, marked there.
  $effect(() => {
    const at = configAt.current;
    if (at?.host !== host || versions === null) return;
    const { version, line } = at;
    untrack(() => {
      configAt.current = null;
      if (!versions?.some((kept) => kept.id === version)) return;
      choose(version);
      changes = false;
      marked = { version, line };
    });
  });
  $effect(() => {
    if (parts !== null && !changes)
      markedLine?.scrollIntoView({ block: "center" });
  });

  // The selected version's text.
  $effect(() => {
    const id = host;
    const version = selected;
    text = "";
    textOf = "";
    if (!version) return;
    configVersion(workspace, id, version).then(
      (body) => {
        if (host === id && selected === version) {
          text = body;
          textOf = version;
        }
      },
      (reason) => (error = String(reason)),
    );
  });

  // What changed between the two versions chosen.
  $effect(() => {
    const id = host;
    const [from, to] = [older, newer];
    void asked;
    untrack(() => {
      diff = null;
      diffCaption = null;
    });
    if (!from || !to || from === to) return;
    error = null;
    let stale = false;
    diffConfigs(workspace, id, from, to).then(
      (lines) => {
        // Two hosts were compared meanwhile: that is what is shown.
        if (stale || diffCaption !== null) return;
        diff = lines;
        void showFirstChange();
      },
      (reason) => {
        if (!stale) error = String(reason);
      },
    );
    return () => (stale = true);
  });

  // A host comparison shown belongs to the host it was made with.
  $effect(() => {
    void otherHost;
    untrack(() => {
      if (diffCaption !== null) asked += 1;
    });
  });

  /** Scrolls the diff to its first change, a few lines above it. */
  async function showFirstChange() {
    await tick();
    const first = diffBox?.querySelector<HTMLElement>(".line:not(.same)");
    if (diffBox && first)
      diffBox.scrollTop = Math.max(
        0,
        first.offsetTop - diffBox.offsetTop - 3 * first.offsetHeight,
      );
  }

  /** Shows the version `id`, and what it changed. */
  function choose(id: string) {
    selected = id;
    const at = versions?.findIndex((version) => version.id === id) ?? -1;
    newer = id;
    older = versions?.[at + 1]?.id ?? id;
    if (diffCaption !== null) asked += 1;
  }

  function showChanges() {
    changes = true;
    if (diffCaption !== null) asked += 1;
    else void showFirstChange();
  }

  // The hosts this one can be compared with: the others that have a
  // backup (refetched with the versions).
  $effect(() => {
    void liveJobs.configs;
    void inventory.workspace?.revision;
    const id = host;
    backedUpHosts().then(
      (list) => {
        if (host !== id) return;
        others = list.filter((entry) => entry.host !== id);
        if (!others.some((entry) => entry.host === otherHost)) {
          otherHost = others[0]?.host ?? "";
        }
      },
      () => (others = []),
    );
  });

  const names = $derived(
    inventory.workspace ? hostNames(inventory.workspace.tree) : null,
  );
  const nameOf = (id: string) => names?.get(id) || id;

  function compareHosts() {
    const id = host;
    const other = otherHost;
    if (!other) return;
    return attempt(async () => {
      const result = await compareHostConfigs(workspace, id, other);
      diff = result.lines;
      diffCaption = `${nameOf(id)} (${versionTime(result.oldVersion)}) and ${nameOf(other)} (${versionTime(result.newVersion)}), the latest of each`;
      changes = true;
      void showFirstChange();
    });
  }

  function copy() {
    return attempt(async () => {
      const version = selected;
      if (!version) return;
      const leaving = await configTextForExport(workspace, host, version);
      await navigator.clipboard.writeText(leaving);
      notice = `Version ${versionTime(selected ?? "")} copied`;
    });
  }

  async function browse() {
    const folder = await pickWorkspaceFolder(
      "Save the configuration to a folder",
    );
    if (folder) exportFolder = folder;
  }

  function save() {
    const id = host;
    const version = selected;
    if (!version || !exportFolder.trim()) return;
    return attempt(async () => {
      const copy = await exportConfig(
        workspace,
        id,
        version,
        exportFolder.trim(),
      );
      notice = `Saved to ${copy}`;
    });
  }

  function backUp() {
    if (detached) void attempt(() => backUpInMainWindow());
    else openBackup({ kind: "hosts", ids: [host] }, name);
  }

  function detach() {
    return attempt(async () => {
      await detachConfigs(workspace, host);
      onclose?.();
    });
  }

  function dock() {
    return attempt(() => dockBack());
  }
</script>

<div class="history" data-view="config-history" data-host={host}>
  <div class="inner">
    <header>
      <h2>Config history of {name}</h2>
      {#if versions !== null && versions.length > 0}
        <span class="meta"
          >{versions.length}
          {versions.length === 1 ? "version" : "versions"}</span
        >
      {/if}
      <span class="spacer"></span>
      <button
        type="button"
        data-config-action="search-toggle"
        aria-pressed={searching}
        title="Search the latest configuration of every host"
        onclick={() => (searching = !searching)}>Search all hosts</button
      >
      {#if detached}
        <button
          type="button"
          class="primary"
          data-config-action="dock"
          title="Show the history as a tab in the main window; this window closes"
          disabled={busy}
          onclick={dock}>Dock back</button
        >
      {:else}
        <button
          type="button"
          data-config-action="detach"
          title="Show the history in a window of its own; this tab closes"
          disabled={busy}
          onclick={detach}>Open in window</button
        >
      {/if}
    </header>
    <p class="note" data-config-sensitive>
      Backups are kept on this computer, outside the workspace, unencrypted, and
      never deleted automatically. They are as sensitive as the configurations
      themselves: passwords and keys in a configuration are in its backups too.
    </p>

    {#if searching}
      <ConfigSearchPanel
        onopen={detached ? undefined : (id) => openConfigHistory(id)}
      />
    {/if}

    {#if versions === null}
      <p class="note">Loading…</p>
    {:else if versions.length === 0}
      <p class="note" data-config-empty>
        No configuration of {name} has been backed up yet.
      </p>
      <div class="row">
        <button type="button" data-config-action="back-up" onclick={backUp}
          >Back up now…</button
        >
      </div>
    {:else}
      <div class="columns">
        <ul class="versions" aria-label="Versions, newest first">
          {#each versions as version (version.id)}
            <li>
              <button
                type="button"
                class:selected={version.id === selected}
                data-config-version={version.id}
                onclick={() => choose(version.id)}
              >
                <span class="title">{versionTime(version.id)}</span>
                <span class="meta"
                  >{version.lines}
                  {version.lines === 1 ? "line" : "lines"}</span
                >
              </button>
            </li>
          {/each}
        </ul>

        <section class="version">
          <div class="row">
            <div class="switch" role="group" aria-label="What is shown">
              <button
                type="button"
                data-config-action="show-changes"
                aria-pressed={changes}
                onclick={showChanges}>Changes</button
              >
              <button
                type="button"
                data-config-action="show-text"
                aria-pressed={!changes}
                onclick={() => (changes = false)}>Full text</button
              >
            </div>
            <span class="spacer"></span>
            <button
              type="button"
              data-config-action="copy"
              disabled={busy || !selected || textOf !== selected}
              onclick={copy}>Copy text</button
            >
            <button type="button" data-config-action="back-up" onclick={backUp}
              >Back up now…</button
            >
          </div>

          <pre
            class="text"
            data-config-text={textOf}
            hidden={changes}>{#if parts}{parts.before}<mark
                data-config-line={marked?.line}
                bind:this={markedLine}>{parts.line}</mark
              >{parts.after}{:else}{text}{/if}</pre>

          {#if others.length > 0}
            <div class="row">
              <label>
                Compare the latest with that of
                <select name="config-other-host" bind:value={otherHost}>
                  {#each others as other (other.host)}
                    <option value={other.host}>{nameOf(other.host)}</option>
                  {/each}
                </select>
              </label>
              <button
                type="button"
                data-config-action="compare-host"
                disabled={busy || !otherHost}
                onclick={compareHosts}>Compare hosts</button
              >
            </div>
          {/if}
          {#if changes}
            <div class="row">
              <label>
                From
                <select name="config-old" bind:value={older}>
                  {#each versions as version (version.id)}
                    <option value={version.id}>{versionTime(version.id)}</option
                    >
                  {/each}
                </select>
              </label>
              <label>
                to
                <select name="config-new" bind:value={newer}>
                  {#each versions as version (version.id)}
                    <option value={version.id}>{versionTime(version.id)}</option
                    >
                  {/each}
                </select>
              </label>
            </div>
            {#if diff !== null && diffCaption}
              <p class="note" data-diff-caption>{visible(diffCaption)}</p>
            {/if}
            {#if diff !== null}
              <div
                class="diff"
                data-diff
                data-diff-changes={diff.filter((line) => line.kind !== "same")
                  .length}
                bind:this={diffBox}
              >
                {#each diff as line, index (index)}
                  <div class="line {line.kind}" data-diff-line={line.kind}>
                    <span class="number"
                      >{line.kind === "added" ? "" : line.old}</span
                    >
                    <span class="number"
                      >{line.kind === "removed" ? "" : line.new}</span
                    >
                    <span class="sign"
                      >{line.kind === "added"
                        ? "+"
                        : line.kind === "removed"
                          ? "−"
                          : " "}</span
                    >
                    <span class="text">{visible(line.text)}</span>
                  </div>
                {/each}
              </div>
            {:else if older === newer}
              <p class="note" data-config-first>
                {versions.length === 1
                  ? "The only version so far: the next backup that finds a change shows it here."
                  : newer === versions[versions.length - 1].id
                    ? "The oldest version: there is none before it to compare with."
                    : "Choose two different versions to compare."}
              </p>
            {/if}
          {/if}

          <form
            class="row"
            data-config-export
            onsubmit={(event) => {
              event.preventDefault();
              void save();
            }}
          >
            <input
              name="config-export-folder"
              placeholder="Save the version of {versionTime(
                selected ?? '',
              )} to a folder"
              aria-label="Folder to save this version to"
              bind:value={exportFolder}
              autocomplete="off"
              spellcheck="false"
            />
            <button type="button" onclick={browse}>Browse…</button>
            <button
              type="submit"
              data-config-action="save"
              disabled={busy || !selected || !exportFolder.trim()}
              >Save to…</button
            >
          </form>
        </section>
      </div>
    {/if}

    {#if notice}
      <p class="note" data-config-notice>{notice}</p>
    {/if}
    {#if error}
      <p class="error" role="alert" data-config-error>{error}</p>
    {/if}
  </div>
</div>

<style>
  .history {
    height: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .inner {
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
  }

  header {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
  }

  .spacer {
    flex: 1;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  .columns {
    display: grid;
    grid-template-columns: minmax(12rem, 16rem) 1fr;
    gap: var(--space-2);
    min-height: 0;
    flex: 1;
    overflow: hidden;
  }

  @media (max-width: 720px) {
    .columns {
      grid-template-columns: 1fr;
      overflow: auto;
    }
  }

  .versions {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .versions li > button {
    display: grid;
    gap: var(--space-0-5);
    width: 100%;
    min-height: 0;
    justify-content: normal;
    padding: var(--space-1-5) var(--space-2);
    text-align: left;
    background: none;
    border: none;
    border-bottom: 1px solid var(--border);
    border-radius: 0;
    color: inherit;
  }

  .versions button.selected {
    background: var(--selected);
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-sm);
  }

  .version {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
    min-height: 0;
    overflow: auto;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5);
    align-items: center;
  }

  .row input {
    flex: 1;
    min-width: 10rem;
    padding: var(--space-1) var(--space-2);
  }

  .row label {
    display: flex;
    gap: var(--space-1);
    align-items: center;
  }

  pre {
    margin: 0;
    padding: var(--space-1-5) var(--space-2);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--surface);
    border-radius: var(--radius-sm);
  }

  pre.text {
    flex: 1 0 9rem;
    overflow: auto;
  }

  pre.text mark {
    color: inherit;
    background: var(--selected);
    outline: 1px solid var(--accent);
  }

  pre.text[hidden] {
    display: none;
  }

  .switch {
    display: flex;
  }

  .switch button:first-child {
    border-radius: var(--radius-sm) 0 0 var(--radius-sm);
  }

  .switch button:last-child {
    border-left: none;
    border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
  }

  .switch button[aria-pressed="true"] {
    background: var(--selected);
    font-weight: var(--weight-semibold);
  }

  .diff {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    flex: 1 0 9rem;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .diff .line {
    display: grid;
    grid-template-columns: 3.5em 3.5em 1.2em 1fr;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .diff .number {
    color: var(--muted);
    text-align: right;
    padding-right: 0.4em;
  }

  .diff .added {
    background: color-mix(in srgb, var(--ok) 18%, transparent);
  }

  .diff .removed {
    background: color-mix(in srgb, var(--danger) 18%, transparent);
  }

  .note {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
