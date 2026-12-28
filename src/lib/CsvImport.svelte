<script lang="ts">
  // The CSV import, in its tab (#71; one at a time, as the shell keeps one
  // read file): file, column mapping, preview, report. The tree stays in
  // view beside it and updates when the import writes.
  import { giveToView } from "./keys";
  import { ImportState } from "./importState.svelte";
  import "./importView.css";
  import FolderGives from "./FolderGives.svelte";
  import { inventory, runCsvImport, workspaceHere } from "./inventory.svelte";
  import {
    allHosts,
    pickCsvFile,
    previewCsv,
    readCsv,
    SETTING_LABELS,
    type ColumnTarget,
    type CsvFileView,
    type HostField,
    type ImportPreview,
    type ImportSetting,
    type PreviewRow,
    type ProfileChoice,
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

  const FIELDS: [HostField, string][] = [
    ["name", "Name"],
    ["address", "Management address"],
    ["vendor", "Vendor"],
    ["platform", "Platform"],
    ["model", "Model"],
    ["serial_number", "Serial number"],
    ["site", "Site"],
    ["building", "Building"],
    ["room", "Room"],
    ["rack", "Rack"],
    ["rack_unit", "Rack unit"],
    ["role", "Role"],
    ["description", "Description"],
  ];
  const fieldLabel = (field: HostField) =>
    FIELDS.find(([key]) => key === field)?.[1] ?? field;

  const flow = new ImportState<"file" | "map", ImportPreview>({
    steps: ["file", "map"],
    from: () => "CSV",
    folder: () => folder,
    rows: (preview) => preview.rows,
  });
  let path = $state("");
  let file = $state<CsvFileView | null>(null);
  /** Per column: `ignore`, `tags`, `folderPath`, `username`, `custom`,
   * `field:<key>` or `setting:<key>`. */
  let choices = $state<string[]>([]);
  /** A port written after the address becomes the Port setting. */
  let splitPort = $state(false);
  /** The credential profile named for each username of the file. */
  let profileNames = $state<Record<string, string>>({});
  /** Per column: the custom field's key, when `custom`. */
  let keys = $state<string[]>([]);
  let fileInput = $state<HTMLInputElement>();

  $effect(() => {
    fileInput?.focus();
  });

  function choiceOf(target: ColumnTarget): string {
    if (target.kind === "field") return `field:${target.field}`;
    if (target.kind === "setting") return `setting:${target.setting}`;
    return target.kind;
  }

  const mapping = $derived(
    choices.map((choice, column): ColumnTarget => {
      if (choice.startsWith("field:")) {
        return { kind: "field", field: choice.slice(6) as HostField };
      }
      if (choice.startsWith("setting:")) {
        return { kind: "setting", setting: choice.slice(8) as ImportSetting };
      }
      if (choice === "custom") return { kind: "custom", key: keys[column] };
      return {
        kind: choice as "tags" | "folderPath" | "username" | "ignore",
      };
    }),
  );

  const profiles = (): ProfileChoice[] =>
    Object.entries(profileNames).map(([username, name]) => ({
      username,
      name,
    }));

  /** The hosts of the workspace by address: a row that is new by its name
   * may be a host you already have under another one. */
  const byAddress = $derived.by(() => {
    const tree = inventory.workspace?.tree;
    return new Map(
      (tree ? allHosts(tree) : [])
        .filter((host) => host.address)
        .map((host) => [host.address, host]),
    );
  });
  async function browse() {
    const picked = await pickCsvFile();
    if (picked !== null) path = picked;
  }

  function read() {
    return flow.attempt(async () => {
      const view = await readCsv(path.trim());
      file = view;
      profileNames = {};
      choices = view.suggested.map(choiceOf);
      keys = view.suggested.map((target, column) =>
        target.kind === "custom" ? target.key : view.headers[column],
      );
      flow.step = "map";
    });
  }

  function showPreview() {
    return flow.attempt(async () => {
      let shown = await previewCsv(
        workspace,
        mapping,
        flow.target,
        splitPort,
        profiles(),
      );
      // A username met for the first time is proposed under its own name,
      // until the user types another (or none).
      const added = shown.proposedProfiles.filter(
        (proposed) => !(proposed.username in profileNames),
      );
      if (added.length > 0) {
        for (const proposed of added) {
          profileNames[proposed.username] = proposed.suggestedName;
        }
        shown = await previewCsv(
          workspace,
          mapping,
          flow.target,
          splitPort,
          profiles(),
        );
      }
      flow.show(shown);
    });
  }

  /** The preview again, after a profile was named; the ticks are kept. */
  const refresh = flow.refresher(() =>
    previewCsv(workspace, mapping, flow.target, splitPort, profiles()),
  );

  const run = () =>
    flow.run(() =>
      runCsvImport(
        workspace,
        mapping,
        flow.target,
        splitPort,
        profiles(),
        flow.confirmed,
      ),
    );

  function summary(row: PreviewRow): string {
    const host = row.host;
    if (!host) return "";
    const set = host.settings;
    const settings: [string, unknown][] = [
      ["Protocol", set.protocol],
      ["Port", set.port],
      ["Credential profile", set.credential_profile],
      ["Jump host", set.jump_host],
      ["Environment", set.environment],
      ["Legacy crypto", set.legacy_crypto],
      ["Terminal type", set.terminal_type],
      ["Logging", set.logging],
      ["Serial port", set.serial.port],
      ["Baud rate", set.serial.baud_rate],
      ["Data bits", set.serial.data_bits],
      ["Parity", set.serial.parity],
      ["Stop bits", set.serial.stop_bits],
      ["Flow control", set.serial.flow_control],
    ];
    return [
      ...host.fields.map((f) => `${fieldLabel(f.field)}: ${f.value}`),
      ...settings
        .filter(([, value]) => value !== null && value !== undefined)
        .map(([label, value]) => `${label}: ${value}`),
      ...(host.tags.length ? [`Tags: ${host.tags.join(", ")}`] : []),
      ...host.custom.map((c) => `${c.key}: ${c.value}`),
    ].join(" · ");
  }

  function describe(entry: ReportEntry): string {
    const where = entry.line === null ? "File" : `Row ${entry.line}`;
    const what = entry.host ?? entry.name;
    return `${where}${what ? ` · ${what}` : ""}${entry.reason ? ` — ${entry.reason}` : ""}`;
  }
</script>

{#snippet dismiss()}
  <button type="button" data-csv="cancel" disabled={flow.busy} onclick={onclose}
    >Cancel</button
  >
{/snippet}

<div class="import" data-view="csv-import" data-step={flow.step}>
  <div class="inner">
    <h2>Import hosts from CSV</h2>

    {#if flow.step === "file"}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          if (path.trim()) void read();
        }}
      >
        <label for="csv-file">CSV file</label>
        <div class="row">
          <input
            id="csv-file"
            name="csv-file"
            bind:this={fileInput}
            bind:value={path}
            placeholder="Path to a .csv file"
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" onclick={browse}>Browse…</button>
        </div>
        <p class="note">
          The first row names the columns. Commas or semicolons, quoted values
          and UTF-8 or Windows-1252 text are all fine.
        </p>
        <div class="actions">
          {@render dismiss()}
          <button
            type="submit"
            data-csv="read"
            disabled={flow.busy || !path.trim()}>Next</button
          >
        </div>
      </form>
    {:else if flow.step === "map" && file}
      <p class="note" tabindex="-1" {@attach giveToView}>
        {file.rows === 1 ? "1 row" : `${file.rows} rows`}, separated by
        {file.separator === "comma" ? "commas" : "semicolons"}. Choose what each
        column fills.
      </p>
      <div class="scroll">
        <table class="mapping">
          <thead>
            <tr><th>Column</th><th>Values</th><th>Fills</th></tr>
          </thead>
          <tbody>
            {#each file.headers as header, column (column)}
              <tr data-csv-column={column}>
                <td class="header">{header || `Column ${column + 1}`}</td>
                <td class="sample">
                  {file.sample
                    .map((row) => row[column] ?? "")
                    .filter(Boolean)
                    .join(" · ")}
                </td>
                <td>
                  <div class="row">
                    <select
                      name="csv-column-{column}"
                      aria-label="What {header} fills"
                      bind:value={choices[column]}
                    >
                      <option value="ignore">Ignore</option>
                      <optgroup label="Field">
                        {#each FIELDS as [key, label] (key)}
                          <option value="field:{key}">{label}</option>
                        {/each}
                      </optgroup>
                      <optgroup label="Setting">
                        {#each SETTING_LABELS as [key, label] (key)}
                          <option value="setting:{key}">{label}</option>
                        {/each}
                      </optgroup>
                      <option value="username"
                        >Username (proposes profiles)</option
                      >
                      <option value="custom">Custom field…</option>
                      <option value="tags">Tags</option>
                      <option value="folderPath">Folder path</option>
                    </select>
                    {#if choices[column] === "custom"}
                      <input
                        name="csv-custom-{column}"
                        aria-label="Custom field name"
                        bind:value={keys[column]}
                        autocomplete="off"
                        spellcheck="false"
                      />
                    {/if}
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <label class="target">
        Import into
        <select name="csv-target" bind:value={flow.target}>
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
      <label class="target">
        <input
          type="checkbox"
          name="csv-split-port"
          data-csv-split-port
          bind:checked={splitPort}
        />
        Split a port written after the address (<code>10.0.0.1:2222</code>) into
        the Port setting
      </label>
      <p class="note">
        Tags may be separated by commas, semicolons or |. A folder path such as
        <code>Europe/Madrid</code> is created under the folder imported into. A jump
        host is the id or the name of a host of the workspace or of the file. A username
        column proposes one credential profile per username, which you name on the
        next step. Password columns are never imported.
      </p>
      <div class="actions">
        {@render dismiss()}
        <button type="button" onclick={() => (flow.step = "file")}>Back</button>
        <button
          type="button"
          class="primary"
          data-csv="preview"
          disabled={flow.busy}
          onclick={showPreview}>Preview</button
        >
      </div>
    {:else if flow.step === "preview" && flow.preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {flow.counts.create} new, {flow.counts.exists} already in the workspace,
        {flow.counts.fail} with errors, {flow.counts.skip} empty. Nothing is written
        until you import.
      </p>
      {#if flow.preview.newFolders.length > 0}
        <p class="note" data-preview-folders>
          New folders: {flow.preview.newFolders.join(", ")}
        </p>
      {/if}
      {#each flow.preview.skippedColumns as column (column.name)}
        <p class="note warning" data-preview-skipped-column={column.name}>
          Column “{column.name}”: {column.reason}.
        </p>
      {/each}
      {#if flow.preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the usernames of the file. Name the one each
            username logs in with, or leave the name empty for none. Nothing but
            the name is written to the hosts: the import stores no password, so
            you set the profiles up in Logins afterwards.
          </p>
          {#each flow.preview.proposedProfiles as proposed, index (proposed.username)}
            <label
              class="row"
              data-proposed-profile={proposed.username}
              data-problem={proposed.problem ? "" : undefined}
              title="{proposed.rows} {proposed.rows === 1 ? 'row' : 'rows'}"
            >
              <span class="user">{proposed.username}</span>
              <input
                name="csv-profile-{index}"
                aria-label="Profile name for {proposed.username}"
                bind:value={profileNames[proposed.username]}
                onchange={refresh}
                autocomplete="off"
                spellcheck="false"
              />
              <span class="count">
                {proposed.rows}
                {proposed.rows === 1 ? "row" : "rows"}
              </span>
            </label>
            {#if proposed.problem}
              <p class="note warning" data-proposed-problem={proposed.username}>
                {proposed.problem}
              </p>
            {:else if proposed.exists}
              <p class="note" data-proposed-exists={proposed.username}>
                An existing profile: the hosts use it as it is.
              </p>
            {/if}
          {/each}
        </div>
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
              <th>Row</th><th></th><th>Name</th><th>Address</th><th>Folder</th
              ><th>Details</th>
            </tr>
          </thead>
          <tbody>
            {#each flow.preview.rows as row (row.line)}
              <tr
                data-preview-row={row.line}
                data-outcome={row.outcome.kind}
                class={row.outcome.kind}
              >
                <td>{row.line}</td>
                <td class="outcome">
                  {#if row.outcome.kind === "create"}New
                  {:else if row.outcome.kind === "exists"}
                    {@const id = row.outcome.id}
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
                  {:else if row.outcome.kind === "skip"}Skip
                  {:else}Error{/if}
                </td>
                <td>{row.name}</td>
                <td>{row.host?.address ?? ""}</td>
                <td>{row.host?.folder ?? ""}</td>
                <td class="details">
                  {#if row.outcome.kind === "fail" || row.outcome.kind === "skip"}
                    {row.outcome.reason}
                  {:else if row.outcome.kind === "exists"}
                    exists as {row.outcome.id}{summary(row)
                      ? ` · ${summary(row)}`
                      : ""}
                  {:else}
                    {@const same = byAddress.get(row.host?.address ?? "")}
                    {#if same}
                      <span class="same" data-same-address={same.id}
                        >Same address as {same.name}, which you already have</span
                      >{summary(row) ? " · " : ""}
                    {/if}
                    {summary(row)}
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <div class="actions">
        {@render dismiss()}
        <button type="button" onclick={() => (flow.step = "map")}>Back</button>
        <button
          type="button"
          class="primary"
          data-csv="import"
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
                  <li data-report-line={entry.line ?? "file"}>
                    {describe(entry)}
                  </li>
                {/each}
              </ul>
            {/if}
          </section>
        {/each}
        {#if flow.report.profiles.length > 0}
          <section data-report-profiles>
            <h3>Credential profiles to set up</h3>
            <p class="note">
              Set these up in Logins with their password or key: the import
              stored none.
            </p>
            <ul>
              {#each flow.report.profiles as profile (profile.name + " / " + profile.username)}
                <li data-report-profile={profile.name}>
                  {profile.name} — user {profile.username}, {profile.hosts}
                  {profile.hosts === 1 ? "host" : "hosts"}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if flow.report.createdFolders.length > 0}
          <p class="note" data-report-folders>
            New folders: {flow.report.createdFolders.join(", ")}
          </p>
        {/if}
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
        <button type="button" class="primary" data-csv="close" onclick={onclose}
          >Close</button
        >
      </div>
    {/if}

    {#if flow.error}
      <p class="error" role="alert" data-csv-error>{flow.error}</p>
    {/if}
  </div>
</div>

<style>
  .header {
    font-weight: var(--weight-semibold);
    white-space: nowrap;
  }

  .sample {
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .same {
    color: var(--warning);
  }

  tr.skip td {
    color: var(--muted);
  }

  .profiles .user {
    min-width: 8rem;
    font-weight: var(--weight-semibold);
  }

  .profiles .count {
    color: var(--muted);
    white-space: nowrap;
  }
</style>
