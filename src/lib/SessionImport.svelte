<script lang="ts">
  // The import of another terminal's sessions (SecureCRT #138, MobaXterm #140, PuTTY
  // #139), in its tab (one per tool): file, preview,
  // report. The tree stays in view beside it and updates when the import
  // writes.
  import FolderGives from "./FolderGives.svelte";
  import { giveToView } from "./keys";
  import { ImportState } from "./importState.svelte";
  import "./importView.css";
  import {
    inventory,
    runSessionImport,
    workspaceHere,
    type SessionTool,
  } from "./inventory.svelte";
  import {
    pickSessionPath,
    previewSessions,
    readSessions,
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

  const flow = new ImportState<"file", SessionPreview>({
    steps: ["file"],
    from: () => info.name,
    folder: () => folder,
    rows: (preview) => preview.hosts,
  });
  let path = $state("");
  /** The credential profile named for each username of the sessions. */
  let profileNames = $state<Record<string, string>>({});
  let fileInput = $state<HTMLInputElement>();

  $effect(() => {
    fileInput?.focus();
  });

  const profiles = (): ProfileChoice[] =>
    Object.entries(profileNames).map(([username, name]) => ({
      username,
      name,
    }));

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
    return flow.attempt(async () => {
      await readSessions(tool, path.trim());
      profileNames = {};
      let shown = await previewSessions(
        workspace,
        tool,
        flow.target,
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
        shown = await previewSessions(workspace, tool, flow.target, profiles());
      }
      flow.show(shown);
    });
  }

  /** The preview again, after a profile was named; the ticks are kept. */
  const refresh = flow.refresher(() =>
    previewSessions(workspace, tool, flow.target, profiles()),
  );

  const run = () =>
    flow.run(() =>
      runSessionImport(
        workspace,
        tool,
        flow.target,
        profiles(),
        flow.confirmed,
      ),
    );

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

{#snippet dismiss()}
  <button
    type="button"
    data-session-import="cancel"
    disabled={flow.busy}
    onclick={onclose}>Cancel</button
  >
{/snippet}

<div class="import" data-view="{tool}-import" data-step={flow.step}>
  <div class="inner">
    <h2>Import hosts from {info.name}</h2>

    {#if flow.step === "file"}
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
              disabled={flow.busy}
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
          <select name="session-target" bind:value={flow.target}>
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
        <p class="note">{info.help}</p>
        <div class="actions">
          {@render dismiss()}
          <button
            type="submit"
            class="primary"
            data-session-import="preview"
            disabled={flow.busy || !path.trim()}>Preview</button
          >
        </div>
      </form>
    {:else if flow.step === "preview" && flow.preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {flow.counts.create} new, {flow.counts.exists} already in the workspace,
        {flow.counts.fail} with errors, {flow.counts.skip} not supported. Nothing
        is written until you import.
      </p>
      {#if flow.preview.newFolders.length > 0}
        <p class="note" data-preview-folders>
          New folders: {flow.preview.newFolders.join(", ")}
        </p>
      {/if}
      {#if flow.preview.skipped.length > 0}
        <details
          class="note warning"
          data-preview-skipped={flow.preview.skipped.length}
        >
          <summary
            >{flow.preview.skipped.length === 1
              ? "1 thing of the sessions is left out"
              : `${flow.preview.skipped.length} things of the sessions are left out`}</summary
          >
          <ul>
            {#each flow.preview.skipped as entry, index (index)}
              <li data-preview-skipped-entry={entry.name}>{describe(entry)}</li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if flow.preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the usernames of the sessions. Name the one
            each username logs in with, or leave the name empty for none. Only
            the name is written to the hosts: no password is imported, so you
            set the profiles up in Logins afterwards.
          </p>
          {#each flow.preview.proposedProfiles as proposed, index (proposed.username)}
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
            {#each flow.preview.hosts as entry (entry.line)}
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
                          () => flow.replace[id] ?? false,
                          (on) => (flow.replace[id] = on)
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
        {@render dismiss()}
        <button type="button" onclick={() => (flow.step = "file")}>Back</button>
        <button
          type="button"
          class="primary"
          data-session-import="import"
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
        {#each [["created", "Created", flow.report.created], ["updated", "Replaced", flow.report.updated], ["skipped", "Left out", flow.report.skipped], ["failed", "Failed", flow.report.failed]] as const as [key, title, entries] (key)}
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
      <div class="actions">
        <button
          type="button"
          class="primary"
          data-session-import="close"
          onclick={onclose}>Close</button
        >
      </div>
    {/if}

    {#if flow.error}
      <p class="error" role="alert" data-session-import-error>{flow.error}</p>
    {/if}
  </div>
</div>

<style>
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
