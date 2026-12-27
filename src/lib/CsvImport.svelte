<script lang="ts">
  // The CSV import, in its tab (#71; one at a time, as the shell keeps one
  // read file): file, column mapping, preview, report. The tree stays in
  // view beside it and updates when the import writes.
  import { untrack } from "svelte";
  import { giveToView } from "./keys";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { readAgain } from "./readAgain";
  import {
    inventory,
    reveal,
    runCsvImport,
    workspaceHere,
  } from "./inventory.svelte";
  import {
    allFolders,
    allHosts,
    pickCsvFile,
    previewCsv,
    readCsv,
    type ColumnTarget,
    type CsvFileView,
    type HostField,
    type ImportPreview,
    type ImportReport,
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

  const SETTINGS: [ImportSetting, string][] = [
    ["protocol", "Protocol"],
    ["port", "Port"],
    ["credential_profile", "Credential profile"],
    ["jump_host", "Jump host"],
    ["environment", "Environment"],
    ["legacy_crypto", "Legacy crypto"],
    ["terminal_type", "Terminal type"],
    ["logging", "Logging"],
    ["serial_port", "Serial port"],
    ["baud_rate", "Baud rate"],
    ["data_bits", "Data bits"],
    ["parity", "Parity"],
    ["stop_bits", "Stop bits"],
    ["flow_control", "Flow control"],
  ];

  type Step = "file" | "map" | "preview" | "report";
  let step = $state<Step>("file");
  /** Whether the hosts are being written: nothing is lost then. */
  let importing = $state(false);
  /** Chosen for the file read, and not imported yet: asked about before
   * something else closes the tab. */
  const halfDone = $derived(
    !importing && (step === "map" || step === "preview"),
  );
  closesWithWorkspace(
    () => (halfDone ? "what you chose for the import from CSV" : null),
    () => halfDone,
    "tab",
  );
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
  let target = $state(untrack(() => folder));
  let preview = $state<ImportPreview | null>(null);
  /** Existing hosts the user confirmed to replace, by id. */
  let replace = $state<Record<string, boolean>>({});
  let report = $state<ImportReport | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let fileInput = $state<HTMLInputElement>();

  $effect(() => {
    fileInput?.focus();
  });

  // Opened again on another folder: that folder becomes the target, unless
  // a preview (made for the target it shows) is on screen.
  $effect(() => {
    const opened = folder;
    untrack(() => {
      if (step === "file" || step === "map") target = opened;
    });
  });

  const folders = $derived(
    inventory.workspace
      ? allFolders(inventory.workspace.tree).map((f) => f.path)
      : [],
  );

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

  const existing = $derived(
    preview?.rows.flatMap((row) =>
      row.outcome.kind === "exists" ? [row.outcome.id] : [],
    ) ?? [],
  );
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
  const confirmed = $derived(existing.filter((id) => replace[id]));
  const counts = $derived.by(() => {
    const count = { create: 0, exists: 0, skip: 0, fail: 0 };
    for (const row of preview?.rows ?? []) count[row.outcome.kind] += 1;
    return count;
  });

  async function attempt(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await action();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function browse() {
    const picked = await pickCsvFile();
    if (picked !== null) path = picked;
  }

  function read() {
    return attempt(async () => {
      const view = await readCsv(path.trim());
      file = view;
      profileNames = {};
      choices = view.suggested.map(choiceOf);
      keys = view.suggested.map((target, column) =>
        target.kind === "custom" ? target.key : view.headers[column],
      );
      step = "map";
    });
  }

  function showPreview() {
    return attempt(async () => {
      let shown = await previewCsv(
        workspace,
        mapping,
        target,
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
          target,
          splitPort,
          profiles(),
        );
      }
      preview = shown;
      replace = {};
      step = "preview";
    });
  }

  const previewing = readAgain(async () => {
    preview = await previewCsv(
      workspace,
      mapping,
      target,
      splitPort,
      profiles(),
    );
  });

  /** The preview again, after a profile was named; the ticks are kept. */
  function refresh() {
    if (busy) previewing.changed();
    else void attempt(previewing.run);
  }

  function run() {
    return attempt(async () => {
      importing = true;
      try {
        report = await runCsvImport(
          workspace,
          mapping,
          target,
          splitPort,
          profiles(),
          confirmed,
        );
        if (target) reveal(target, true);
        step = "report";
      } finally {
        importing = false;
      }
    });
  }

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
  <button type="button" data-csv="cancel" disabled={busy} onclick={onclose}
    >Cancel</button
  >
{/snippet}

<div class="import" data-view="csv-import" data-step={step}>
  <div class="inner">
    <h2>Import hosts from CSV</h2>

    {#if step === "file"}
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
          <button type="submit" data-csv="read" disabled={busy || !path.trim()}
            >Next</button
          >
        </div>
      </form>
    {:else if step === "map" && file}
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
                        {#each SETTINGS as [key, label] (key)}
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
        <select name="csv-target" bind:value={target}>
          {#each folders as path (path)}
            <option value={path}
              >{path === ""
                ? `${inventory.workspace?.tree.name} (top)`
                : path}</option
            >
          {/each}
        </select>
      </label>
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
        <button type="button" onclick={() => (step = "file")}>Back</button>
        <button
          type="button"
          class="primary"
          data-csv="preview"
          disabled={busy}
          onclick={showPreview}>Preview</button
        >
      </div>
    {:else if step === "preview" && preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {counts.create} new, {counts.exists} already in the workspace,
        {counts.fail} with errors, {counts.skip} empty. Nothing is written until you
        import.
      </p>
      {#if preview.newFolders.length > 0}
        <p class="note" data-preview-folders>
          New folders: {preview.newFolders.join(", ")}
        </p>
      {/if}
      {#each preview.skippedColumns as column (column.name)}
        <p class="note warning" data-preview-skipped-column={column.name}>
          Column “{column.name}”: {column.reason}.
        </p>
      {/each}
      {#if preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the usernames of the file. Name the one each
            username logs in with, or leave the name empty for none. Nothing but
            the name is written to the hosts: the import stores no password, so
            you set the profiles up in Logins afterwards.
          </p>
          {#each preview.proposedProfiles as proposed, index (proposed.username)}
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
      {#if existing.length > 0}
        <label class="note">
          <input
            type="checkbox"
            data-replace-all
            checked={confirmed.length === existing.length}
            onchange={(event) => {
              const on = event.currentTarget.checked;
              replace = Object.fromEntries(existing.map((id) => [id, on]));
            }}
          />
          Replace the values of all {existing.length} existing hosts (unticked ones
          are skipped)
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
            {#each preview.rows as row (row.line)}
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
                          () => replace[id] ?? false, (on) => (replace[id] = on)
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
        <button type="button" onclick={() => (step = "map")}>Back</button>
        <button
          type="button"
          class="primary"
          data-csv="import"
          disabled={busy || counts.create + confirmed.length === 0}
          title={counts.create + confirmed.length === 0
            ? "Nothing to import: no new host, and no existing one ticked"
            : undefined}
          onclick={run}
          >Import {counts.create + confirmed.length}
          {counts.create + confirmed.length === 1 ? "host" : "hosts"}</button
        >
      </div>
    {:else if step === "report" && report}
      <div class="scroll" tabindex="-1" data-import-report {@attach giveToView}>
        {#each [["created", "Created", report.created], ["updated", "Replaced", report.updated], ["skipped", "Skipped", report.skipped], ["failed", "Failed", report.failed]] as const as [key, title, entries] (key)}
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
        {#if report.profiles.length > 0}
          <section data-report-profiles>
            <h3>Credential profiles to set up</h3>
            <p class="note">
              Set these up in Logins with their password or key: the import
              stored none.
            </p>
            <ul>
              {#each report.profiles as profile (profile.name + " / " + profile.username)}
                <li data-report-profile={profile.name}>
                  {profile.name} — user {profile.username}, {profile.hosts}
                  {profile.hosts === 1 ? "host" : "hosts"}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if report.createdFolders.length > 0}
          <p class="note" data-report-folders>
            New folders: {report.createdFolders.join(", ")}
          </p>
        {/if}
        {#if report.reloadError}
          <p class="error" data-report-reload-error>
            The hosts were written, but the workspace could not be reloaded:
            {report.reloadError}
          </p>
        {/if}
      </div>
      {#if report.created.length > 0}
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

    {#if error}
      <p class="error" role="alert" data-csv-error>{error}</p>
    {/if}
  </div>
</div>

<style>
  .import {
    height: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .inner {
    height: 100%;
    max-width: 70rem;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
  }

  /* A step has the keyboard as it appears, for Tab to go on from. */
  [tabindex="-1"]:focus {
    outline: none;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  h3 {
    margin: var(--space-1-5) 0 var(--space-0-5);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  form {
    display: grid;
    gap: var(--space-1);
  }

  .row {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .scroll {
    overflow: auto;
    min-height: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th,
  td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    vertical-align: middle;
  }

  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    font-weight: var(--weight-semibold);
  }

  .header {
    font-weight: var(--weight-semibold);
    white-space: nowrap;
  }

  .sample,
  .details {
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  tr.fail td {
    color: var(--danger);
  }

  tr.exists .outcome {
    color: var(--warning);
  }

  .same {
    color: var(--warning);
  }

  tr.skip td {
    color: var(--muted);
  }

  .outcome {
    white-space: nowrap;
  }

  .target {
    display: flex;
    gap: var(--space-2);
    align-items: center;
  }

  .note {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }

  .profiles {
    display: grid;
    gap: var(--space-1);
  }

  .profiles .user {
    min-width: 8rem;
    font-weight: var(--weight-semibold);
  }

  .profiles .count {
    color: var(--muted);
    white-space: nowrap;
  }

  .note.warning {
    color: var(--warning);
    line-height: 1.5;
  }

  section ul {
    margin: 0;
    padding: 0 var(--space-2) var(--space-1) var(--space-5);
  }

  section {
    padding: 0 var(--space-2);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
