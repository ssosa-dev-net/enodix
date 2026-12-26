<script lang="ts">
  // The import of another terminal's sessions (SecureCRT #138, MobaXterm #140, PuTTY
  // #139), in its tab (one per tool): file, preview,
  // report. The tree stays in view beside it and updates when the import
  // writes.
  import { untrack } from "svelte";
  import { giveToView } from "./keys";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { readAgain } from "./readAgain";
  import {
    inventory,
    reveal,
    runSessionImport,
    workspaceHere,
    type SessionTool,
  } from "./inventory.svelte";
  import {
    allFolders,
    pickSessionPath,
    previewSessions,
    readSessions,
    type ImportReport,
    type ProfileChoice,
    type ReportEntry,
    type SessionPreview,
    type SessionPreviewHost,
  } from "./workspace";

  interface Props {
    /** The tool whose sessions are imported. */
    tool: SessionTool;
    /** The folder the hosts go to: the last one the import was opened on
     * (it becomes the target again while no preview is shown). */
    folder: string;
    /** Closes the tab. */
    onclose: () => void;
  }

  let { tool, folder, onclose }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const TOOLS = {
    putty: {
      name: "PuTTY or KiTTY",
      folder: true,
      what: ".reg export or sessions folder",
      help: "Choose a .reg export of PuTTY's or KiTTY's Sessions registry key, PuTTY's ~/.putty/sessions folder or KiTTY's Sessions folder; on Windows, Registry reads PuTTY's own sessions, then KiTTY's. Each SSH, Telnet or Serial session gives its host, port, username, terminal type, Backspace key and serial line; Legacy crypto is turned on only when an algorithm list asks for an old one before PuTTY's warning line. Key files and proxies are listed (an SSH proxy that is another session becomes its jump host), and stored passwords are never read: the username proposes a credential profile. Raw and Rlogin sessions are listed as not supported.",
    },
    mobaxterm: {
      name: "MobaXterm",
      folder: false,
      what: "export (.mxtsessions) or MobaXterm.ini",
      help: "Choose a .mxtsessions export (Sessions, Export) or MobaXterm.ini. Folders become folders. Each SSH, Telnet or Serial session gives its host, port, username, terminal type and comment; an SSH gateway that is another session of the file becomes the jump host. Key files are listed, not imported, and passwords are never read: the username proposes a credential profile. Other kinds of session (RDP, VNC, SFTP...) are listed as not supported.",
    },
    securecrt: {
      name: "SecureCRT",
      folder: true,
      what: "export or Sessions folder",
      help: "Choose the XML export (Tools, Export Settings) or the Sessions folder of .ini files. Folders become folders. Each session gives its host name, port, protocol (SSH2, Telnet or Serial with its line), emulation and description (Legacy crypto is never turned on for you; an old-only algorithm list is said); a firewall of the kind Session: becomes the jump host. A stored password or passphrase is never read: it is left behind, and the username proposes a credential profile.",
    },
  } as const;
  const info = $derived(TOOLS[tool]);

  type Step = "file" | "preview" | "report";

  let step = $state<Step>("file");
  /** Whether the hosts are being written: nothing is lost then. */
  let importing = $state(false);
  /** Chosen for the file read, and not imported yet: asked about before
   * something else closes the tab. */
  const halfDone = $derived(!importing && step === "preview");
  closesWithWorkspace(
    () => (halfDone ? `what you chose for the import from ${info.name}` : null),
    () => halfDone,
    "tab",
  );
  let path = $state("");
  let target = $state(untrack(() => folder));
  let preview = $state<SessionPreview | null>(null);
  /** The credential profile named for each username of the sessions. */
  let profileNames = $state<Record<string, string>>({});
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
      if (step === "file") target = opened;
    });
  });

  const folders = $derived(
    inventory.workspace
      ? allFolders(inventory.workspace.tree).map((f) => f.path)
      : [],
  );

  const profiles = (): ProfileChoice[] =>
    Object.entries(profileNames).map(([username, name]) => ({
      username,
      name,
    }));

  const existing = $derived(
    preview?.hosts.flatMap((host) =>
      host.outcome.kind === "exists" ? [host.outcome.id] : [],
    ) ?? [],
  );
  const confirmed = $derived(existing.filter((id) => replace[id]));
  const counts = $derived.by(() => {
    const count = { create: 0, exists: 0, skip: 0, fail: 0 };
    for (const host of preview?.hosts ?? []) count[host.outcome.kind] += 1;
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

  async function browse(directory: boolean) {
    const picked = await pickSessionPath(
      directory,
      directory
        ? `${info.name} Sessions folder`
        : `${info.name} export to import`,
    );
    if (picked !== null) path = picked;
  }

  function showPreview() {
    return attempt(async () => {
      await readSessions(tool, path.trim());
      profileNames = {};
      let shown = await previewSessions(workspace, tool, target, profiles());
      // A username met for the first time is proposed under its own name,
      // until the user types another (or none).
      const added = shown.proposedProfiles.filter(
        (proposed) => !(proposed.username in profileNames),
      );
      if (added.length > 0) {
        for (const proposed of added) {
          profileNames[proposed.username] = proposed.suggestedName;
        }
        shown = await previewSessions(workspace, tool, target, profiles());
      }
      preview = shown;
      replace = {};
      step = "preview";
    });
  }

  const previewing = readAgain(async () => {
    preview = await previewSessions(workspace, tool, target, profiles());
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
        report = await runSessionImport(
          workspace,
          tool,
          target,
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

  function summary(entry: SessionPreviewHost): string {
    const host = entry.host;
    if (!host) return "";
    const set = host.settings;
    return [
      ...(set.protocol !== null ? [`Protocol: ${set.protocol}`] : []),
      ...(set.port !== null ? [`Port: ${set.port}`] : []),
      ...(set.credential_profile !== null
        ? [`Credential profile: ${set.credential_profile}`]
        : []),
      ...(set.jump_host !== null ? [`Jump host: ${set.jump_host}`] : []),
      ...(set.terminal_type !== null ? [`Terminal: ${set.terminal_type}`] : []),
      ...(set.legacy_crypto ? ["Legacy crypto"] : []),
      ...(set.serial.port !== null ? [`Serial: ${set.serial.port}`] : []),
    ].join(" · ");
  }

  function describe(entry: ReportEntry): string {
    const where = entry.line === null ? "" : `Row ${entry.line} · `;
    const what = entry.host ?? entry.name;
    return `${where}${what}${entry.reason ? ` — ${entry.reason}` : ""}`;
  }
</script>

<div class="import" data-view="{tool}-import" data-step={step}>
  <div class="inner">
    <h2>Import hosts from {info.name}</h2>

    {#if step === "file"}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          if (path.trim()) void showPreview();
        }}
      >
        <label for="session-file">{info.name} {info.what}</label>
        <div class="row">
          <input
            id="session-file"
            name="session-file"
            bind:this={fileInput}
            bind:value={path}
            placeholder="Path to the {info.what}"
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" onclick={() => browse(false)}>File…</button>
          {#if info.folder}
            <button type="button" onclick={() => browse(true)}>Folder…</button>
          {/if}
          {#if tool === "putty"}
            <button
              type="button"
              data-session-import="registry"
              disabled={busy}
              title="Read PuTTY's and KiTTY's sessions from the registry (Windows)"
              onclick={() => {
                path = "";
                void showPreview();
              }}>Registry</button
            >
          {/if}
        </div>
        <label class="target">
          Import into
          <select name="session-target" bind:value={target}>
            {#each folders as path (path)}
              <option value={path}
                >{path === ""
                  ? `${inventory.workspace?.tree.name} (top)`
                  : path}</option
              >
            {/each}
          </select>
        </label>
        <p class="note">{info.help}</p>
        <div class="actions">
          <button
            type="submit"
            class="primary"
            data-session-import="preview"
            disabled={busy || !path.trim()}>Preview</button
          >
        </div>
      </form>
    {:else if step === "preview" && preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {counts.create} new, {counts.exists} already in the workspace,
        {counts.fail} with errors, {counts.skip} not supported. Nothing is written
        until you import.
      </p>
      {#if preview.newFolders.length > 0}
        <p class="note" data-preview-folders>
          New folders: {preview.newFolders.join(", ")}
        </p>
      {/if}
      {#if preview.skipped.length > 0}
        <details
          class="note warning"
          data-preview-skipped={preview.skipped.length}
        >
          <summary
            >{preview.skipped.length === 1
              ? "1 thing of the sessions is left out"
              : `${preview.skipped.length} things of the sessions are left out`}</summary
          >
          <ul>
            {#each preview.skipped as entry, index (index)}
              <li data-preview-skipped-entry={entry.name}>{describe(entry)}</li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the usernames of the sessions. Name the one
            each username logs in with, or leave the name empty for none. Only
            the name is written to the hosts: no password is imported, so you
            set the profiles up in Credentials afterwards.
          </p>
          {#each preview.proposedProfiles as proposed, index (proposed.username)}
            <label
              class="row"
              data-proposed-profile={proposed.username}
              data-problem={proposed.problem ? "" : undefined}
              title="{proposed.rows} {proposed.rows === 1
                ? 'session'
                : 'sessions'}"
            >
              <span class="user">{proposed.username}</span>
              <input
                name="session-profile-{index}"
                aria-label="Profile name for {proposed.username}"
                bind:value={profileNames[proposed.username]}
                onchange={refresh}
                autocomplete="off"
                spellcheck="false"
              />
              <span class="count">
                {proposed.rows}
                {proposed.rows === 1 ? "session" : "sessions"}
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
            {#each preview.hosts as entry (entry.line)}
              <tr
                data-preview-host={entry.name}
                data-outcome={entry.outcome.kind}
                class={entry.outcome.kind}
              >
                <td>{entry.line}</td>
                <td class="outcome">
                  {#if entry.outcome.kind === "create"}New
                  {:else if entry.outcome.kind === "exists"}
                    {@const id = entry.outcome.id}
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
                  {:else if entry.outcome.kind === "skip"}Not supported
                  {:else}Error{/if}
                </td>
                <td>{entry.name}</td>
                <td>{entry.host?.address ?? ""}</td>
                <td>{entry.host?.folder ?? ""}</td>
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
        <button type="button" onclick={() => (step = "file")}>Back</button>
        <button
          type="button"
          class="primary"
          data-session-import="import"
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
        {#each [["created", "Created", report.created], ["updated", "Replaced", report.updated], ["skipped", "Left out", report.skipped], ["failed", "Failed", report.failed]] as const as [key, title, entries] (key)}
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
        {#if report.profiles.length > 0}
          <section data-report-profiles>
            <h3>Credential profiles to set up</h3>
            <p class="note">
              Set these up in Credentials with their password or key: the import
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
      <div class="actions">
        <button
          type="button"
          class="primary"
          data-session-import="close"
          onclick={onclose}>Close</button
        >
      </div>
    {/if}

    {#if error}
      <p class="error" role="alert" data-session-import-error>{error}</p>
    {/if}
    {#if step !== "report"}
      <footer>
        <button
          type="button"
          data-session-import="cancel"
          disabled={busy}
          onclick={onclose}>Cancel</button
        >
      </footer>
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

  .actions,
  footer {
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
