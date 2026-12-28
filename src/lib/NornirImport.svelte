<script lang="ts">
  // The Nornir import, in its tab (#71; one at a time, as the shell keeps
  // one previewed inventory): files, preview, report. The tree stays in
  // view beside it and updates when the import writes.
  import FolderGives from "./FolderGives.svelte";
  import { giveToView } from "./keys";
  import { ImportState } from "./importState.svelte";
  import "./importView.css";
  import {
    inventory,
    runNornirImport,
    workspaceHere,
  } from "./inventory.svelte";
  import {
    pickNornirFile,
    previewNornir,
    type NornirPreview,
    type NornirPreviewHost,
    type ReportEntry,
  } from "./workspace";

  interface Props {
    /** The folder the hosts go to: the last one the import was opened on
     * (it becomes the target again while no preview is shown). */
    folder: string;
    /** Closes the tab. */
    onclose: () => void;
  }

  let { folder, onclose }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  type InventoryFile = "hosts" | "groups" | "defaults";
  const FILES: [InventoryFile, string, string][] = [
    ["hosts", "Hosts file", "hosts.yaml (required)"],
    ["groups", "Groups file", "groups.yaml (optional)"],
    ["defaults", "Defaults file", "defaults.yaml (optional)"],
  ];

  /** The built-in fields a Nornir host fills, as the interface names them. */
  const FIELD_LABELS: Partial<Record<string, string>> = {
    platform: "Platform",
  };

  const flow = new ImportState<"files", NornirPreview>({
    steps: ["files"],
    from: () => "a Nornir inventory",
    folder: () => folder,
    rows: (preview) => preview.hosts,
  });
  let paths = $state<Record<InventoryFile, string>>({
    hosts: "",
    groups: "",
    defaults: "",
  });
  /** The inventory is an Ansible one (one file), not a Nornir one. */
  let ansible = $state(false);
  /** Keep groups as folders, and which group of a host makes its folder. */
  let groupFolders = $state(false);
  let pick = $state<"first" | "last">("first");
  let hostsInput = $state<HTMLInputElement>();

  $effect(() => {
    hostsInput?.focus();
  });

  async function browse(file: InventoryFile, label: string) {
    const picked = await pickNornirFile(label);
    if (picked !== null) paths[file] = picked;
  }

  const optional = (path: string) => (path.trim() ? path.trim() : null);

  function showPreview() {
    return flow.attempt(async () => {
      const shown = await previewNornir(
        workspace,
        paths.hosts.trim(),
        optional(paths.groups),
        optional(paths.defaults),
        flow.target,
        { ansible, groupFolders: groupFolders ? pick : null },
      );
      flow.show(shown);
    });
  }

  const run = () => flow.run(() => runNornirImport(workspace, flow.confirmed));

  /** The new folder that gives a host below it its port, if one does. */
  function folderPort(folder: string): [string, number] | null {
    for (const [path, { port }] of (flow.preview?.folderSettings ?? [])
      .slice()
      .reverse())
      if (port !== null && `${folder}/`.startsWith(`${path}/`))
        return [path, port];
    return null;
  }

  /** A new folder with the port and platform it gets from its group. */
  function newFolder(path: string): string {
    const [, set] =
      flow.preview?.folderSettings.find(([of]) => of === path) ?? [];
    const values = [
      ...(set?.port != null ? [`Port: ${set.port}`] : []),
      ...(set?.platform != null ? [`Platform: ${set.platform}`] : []),
    ];
    return values.length ? `${path} (${values.join(", ")})` : path;
  }

  function summary(entry: NornirPreviewHost): string {
    const host = entry.host;
    if (!host) return "";
    const { protocol } = host.settings;
    const inherited =
      host.settings.port === null && entry.outcome.kind === "create"
        ? folderPort(host.folder)
        : null;
    return [
      ...(protocol !== null
        ? [
            protocol === "telnet"
              ? "Protocol: telnet (not encrypted)"
              : `Protocol: ${protocol}`,
          ]
        : []),
      ...(host.settings.port !== null ? [`Port: ${host.settings.port}`] : []),
      ...(inherited ? [`Port: ${inherited[1]} (from ${inherited[0]})`] : []),
      ...host.fields.map(
        (f) => `${FIELD_LABELS[f.field] ?? f.field}: ${f.value}`,
      ),
      ...(host.tags.length ? [`Tags: ${host.tags.join(", ")}`] : []),
      ...host.custom.map((c) => `${c.key}: ${c.value}`),
    ].join(" · ");
  }

  function describe(entry: ReportEntry): string {
    const where = entry.line === null ? "" : `Line ${entry.line} · `;
    const what = entry.host ?? entry.name;
    return `${where}${what}${entry.reason ? ` — ${entry.reason}` : ""}`;
  }
</script>

{#snippet dismiss()}
  <button
    type="button"
    data-nornir="cancel"
    disabled={flow.busy}
    onclick={onclose}>Cancel</button
  >
{/snippet}

<div class="import" data-view="nornir-import" data-step={flow.step}>
  <div class="inner">
    <h2>Import hosts from a Nornir inventory</h2>

    {#if flow.step === "files"}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          if (paths.hosts.trim()) void showPreview();
        }}
      >
        <label class="target">
          Inventory
          <select name="nornir-source" bind:value={ansible}>
            <option value={false}>Nornir simple inventory</option>
            <option value={true}>Ansible inventory (YAML or INI)</option>
          </select>
        </label>
        {#each ansible ? FILES.slice(0, 1) : FILES as [file, label, placeholder] (file)}
          <label for="nornir-{file}"
            >{ansible ? "Ansible inventory file" : label}</label
          >
          <div class="row">
            {#if file === "hosts"}
              <input
                id="nornir-{file}"
                name="nornir-{file}"
                bind:this={hostsInput}
                bind:value={paths[file]}
                {placeholder}
                autocomplete="off"
                spellcheck="false"
              />
            {:else}
              <input
                id="nornir-{file}"
                name="nornir-{file}"
                bind:value={paths[file]}
                {placeholder}
                autocomplete="off"
                spellcheck="false"
              />
            {/if}
            <button type="button" onclick={() => browse(file, label)}
              >Browse…</button
            >
          </div>
        {/each}
        <label class="target">
          Import into
          <select name="nornir-target" bind:value={flow.target}>
            {#each flow.folders as path (path)}
              <option value={path}
                >{path === ""
                  ? `${inventory.workspace?.tree.name} (top)`
                  : path}</option
              >
            {/each}
          </select>
        </label>
        <FolderGives folder={flow.target} several />
        <label class="note">
          <input
            type="checkbox"
            name="nornir-group-folders"
            bind:checked={groupFolders}
          />
          Keep groups as folders: each host goes in the folder of one of its groups,
          below the folders of that group's parents
        </label>
        {#if groupFolders}
          <label class="target">
            The group that makes the folder
            <select name="nornir-folder-pick" bind:value={pick}>
              <option value="first">The first group the host names</option>
              <option value="last">The last group the host names</option>
            </select>
          </label>
        {/if}
        <p class="note">
          Hostname, port and platform fill the host's own fields; groups become
          tags and lend their values, then the defaults; entries under
          <code>data</code> become custom fields. Passwords and usernames are never
          imported. Connection options give the port and an SSH or Telnet transport.
        </p>
        <div class="actions">
          {@render dismiss()}
          <button
            type="submit"
            class="primary"
            data-nornir="preview"
            disabled={flow.busy || !paths.hosts.trim()}>Preview</button
          >
        </div>
      </form>
    {:else if flow.step === "preview" && flow.preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {flow.counts.create} new, {flow.counts.exists} already in the workspace,
        {flow.counts.fail} with errors. Nothing is written until you import.
      </p>
      {#if flow.preview.newFolders.length > 0}
        <p class="note" data-preview-folders>
          New folders: {flow.preview.newFolders.map(newFolder).join(", ")}
        </p>
      {/if}
      {#if flow.preview.skipped.length > 0}
        <details
          class="note warning"
          data-preview-skipped={flow.preview.skipped.length}
        >
          <summary
            >{flow.preview.skipped.length} values in the files are not imported</summary
          >
          <ul>
            {#each flow.preview.skipped as entry, index (index)}
              <li data-preview-skipped-entry={entry.name}>{describe(entry)}</li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if flow.existing.length > 0}
        <label class="note">
          <input
            type="checkbox"
            data-replace-all
            checked={flow.confirmed.length === flow.existing.length}
            onchange={(event) => flow.replaceAll(event.currentTarget.checked)}
          />
          Replace the values of all {flow.existing.length} existing hosts (unticked
          ones are skipped)
        </label>
      {/if}
      <div class="scroll">
        <table class="preview">
          <thead>
            <tr>
              <th>Line</th><th></th><th>Name</th><th>Address</th><th>Details</th
              >
            </tr>
          </thead>
          <tbody>
            {#each flow.preview.hosts as entry, index (index)}
              <tr
                data-preview-host={entry.name}
                data-outcome={entry.outcome.kind}
                class={entry.outcome.kind}
              >
                <td>{entry.line ?? ""}</td>
                <td class="outcome">
                  {#if entry.outcome.kind === "create"}New
                  {:else if entry.outcome.kind === "exists"}
                    {@const id = entry.outcome.id}
                    <label title="Replace {id} with these values">
                      <input
                        type="checkbox"
                        data-replace={id}
                        bind:checked={
                          () => flow.replace[id] ?? false,
                          (on) => (flow.replace[id] = on)
                        }
                      />
                      Replace
                    </label>
                  {:else}Error{/if}
                </td>
                <td>{entry.name}</td>
                <td>{entry.host?.address ?? ""}</td>
                <td class="details">
                  {#if entry.outcome.kind === "fail" || entry.outcome.kind === "skip"}
                    {entry.outcome.reason}
                  {:else if entry.outcome.kind === "exists"}
                    exists as {entry.outcome.id}{summary(entry)
                      ? ` · ${summary(entry)}`
                      : ""}
                  {:else}
                    {summary(entry)}
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <div class="actions">
        {@render dismiss()}
        <button type="button" onclick={() => (flow.step = "files")}>Back</button
        >
        <button
          type="button"
          class="primary"
          data-nornir="import"
          disabled={flow.busy ||
            flow.counts.create + flow.confirmed.length === 0}
          title={flow.counts.create + flow.confirmed.length === 0
            ? "Nothing to import: no new host, and no existing one ticked"
            : undefined}
          onclick={run}
          >Import {flow.counts.create + flow.confirmed.length}
          {flow.counts.create + flow.confirmed.length === 1
            ? "host"
            : "hosts"}</button
        >
      </div>
    {:else if flow.step === "report" && flow.report}
      <div class="scroll" tabindex="-1" data-import-report {@attach giveToView}>
        {#each [["created", "Created", flow.report.created], ["updated", "Replaced", flow.report.updated], ["skipped", "Skipped", flow.report.skipped], ["failed", "Failed", flow.report.failed]] as const as [key, title, entries] (key)}
          <section data-report={key} data-count={entries.length}>
            <h3>{title}: {entries.length}</h3>
            {#if entries.length > 0}
              <ul>
                {#each entries as entry, index (index)}
                  <li data-report-entry={entry.name}>{describe(entry)}</li>
                {/each}
              </ul>
            {/if}
          </section>
        {/each}
        {#if flow.report.reloadError}
          <p class="error" data-report-reload-error>
            The hosts were written, but the workspace could not be reloaded:
            {flow.report.reloadError}
          </p>
        {/if}
      </div>
      {#if flow.report.created.length > 0}
        <p class="note" data-report-next>
          Double-click a host to connect. So that they log in without asking
          each time, name a credential profile in the Credential profile setting
          of their folder (its details), or in Workspace settings at the top of
          the Hosts view.
        </p>
      {/if}
      <div class="actions">
        <button
          type="button"
          class="primary"
          data-nornir="close"
          onclick={onclose}>Close</button
        >
      </div>
    {/if}

    {#if flow.error}
      <p class="error" role="alert" data-nornir-error>{flow.error}</p>
    {/if}
  </div>
</div>

<style>
  .target {
    margin-top: var(--space-1);
  }

  details ul {
    margin: 0;
    padding: 0 var(--space-2) var(--space-1) var(--space-5);
  }

  details {
    max-height: 10rem;
    overflow: auto;
  }
</style>
