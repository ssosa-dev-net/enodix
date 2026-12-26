<script lang="ts">
  // The OpenSSH config import, in its tab (#26; one at a time, as the
  // shell keeps one previewed file): file, preview, report. The tree stays
  // in view beside it and updates when the import writes.
  import { untrack } from "svelte";
  import { giveToView } from "./keys";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { readAgain } from "./readAgain";
  import {
    inventory,
    reveal,
    runSshConfigImport,
    workspaceHere,
  } from "./inventory.svelte";
  import {
    allFolders,
    defaultSshConfigPath,
    pickSshConfigFile,
    previewSshConfig,
    type ImportReport,
    type ProfileChoice,
    type ProfileLogin,
    type ReportEntry,
    type SshConfigPreview,
    type SshConfigPreviewHost,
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

  type Step = "file" | "preview" | "report";

  let step = $state<Step>("file");
  /** Whether the hosts are being written: nothing is lost then. */
  let importing = $state(false);
  /** Chosen for the file read, and not imported yet: asked about before
   * something else closes the tab. */
  const halfDone = $derived(!importing && step === "preview");
  closesWithWorkspace(
    () =>
      halfDone ? "what you chose for the import from an SSH config file" : null,
    () => halfDone,
    "tab",
  );
  let path = $state("");
  let target = $state(untrack(() => folder));
  let preview = $state<SshConfigPreview | null>(null);
  /** The name given to the profile of each login, by `profileKey`. */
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

  // The user's own config file, until another is chosen.
  $effect(() => {
    void defaultSshConfigPath().then(
      (found) => {
        if (found !== null && path === "") path = found;
      },
      () => {
        // No home folder known: the field stays empty.
      },
    );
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

  /** What tells the proposals of one username apart: its login. */
  function profileKey(proposed: {
    username: string;
    login: ProfileLogin | null;
  }): string {
    const login = proposed.login;
    const how =
      login === null ? "" : login.kind === "agent" ? "agent" : login.path;
    return `${proposed.username}\u0000${how}`;
  }

  const profiles = (): ProfileChoice[] =>
    (preview?.proposedProfiles ?? []).flatMap((proposed) => {
      const name = profileNames[profileKey(proposed)];
      return name === undefined
        ? []
        : [{ username: proposed.username, name, login: proposed.login }];
    });

  function how(login: ProfileLogin | null): string {
    if (login === null) return "no login yet: to set up";
    return login.kind === "agent"
      ? "the SSH agent"
      : `the key file ${login.path}`;
  }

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

  async function browse() {
    const picked = await pickSshConfigFile();
    if (picked !== null) path = picked;
  }

  function showPreview() {
    return attempt(async () => {
      profileNames = {};
      let shown = await previewSshConfig(workspace, path.trim(), target, []);
      // A login met for the first time is proposed under its username (or
      // that with a number), until the user types another (or none).
      const added = shown.proposedProfiles.filter(
        (proposed) => !(profileKey(proposed) in profileNames),
      );
      if (added.length > 0) {
        for (const proposed of added) {
          profileNames[profileKey(proposed)] = proposed.suggestedName;
        }
        preview = shown;
        shown = await previewSshConfig(workspace, null, target, profiles());
      }
      preview = shown;
      replace = {};
      step = "preview";
    });
  }

  const previewing = readAgain(async () => {
    preview = await previewSshConfig(workspace, null, target, profiles());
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
        report = await runSshConfigImport(workspace, profiles(), confirmed);
        if (target) reveal(target, true);
        step = "report";
      } finally {
        importing = false;
      }
    });
  }

  function summary(entry: SshConfigPreviewHost): string {
    const host = entry.host;
    if (!host) return "";
    return [
      ...(host.settings.port !== null ? [`Port: ${host.settings.port}`] : []),
      ...(host.settings.jump_host !== null
        ? [`Jump host: ${host.settings.jump_host}`]
        : []),
      ...(host.settings.credential_profile !== null
        ? [`Credential profile: ${host.settings.credential_profile}`]
        : []),
      ...(host.settings.legacy_crypto === true ? ["Legacy crypto"] : []),
      ...(host.settings.forwards.length > 0
        ? [`Forwards: ${host.settings.forwards.length}`]
        : []),
      ...(host.settings.keepalive !== null
        ? [`Keepalive: ${host.settings.keepalive}`]
        : []),
    ].join(" · ");
  }

  function describe(entry: ReportEntry): string {
    const where = entry.line === null ? "" : `Line ${entry.line} · `;
    const what = entry.host ?? entry.name;
    return `${where}${what}${entry.reason ? ` — ${entry.reason}` : ""}`;
  }
</script>

<div class="import" data-view="ssh-config-import" data-step={step}>
  <div class="inner">
    <h2>Import hosts from an SSH config file</h2>

    {#if step === "file"}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          if (path.trim()) void showPreview();
        }}
      >
        <label for="ssh-config-file">SSH config file</label>
        <div class="row">
          <input
            id="ssh-config-file"
            name="ssh-config-file"
            bind:this={fileInput}
            bind:value={path}
            placeholder="~/.ssh/config"
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" onclick={browse}>Browse…</button>
        </div>
        <label class="target">
          Import into
          <select name="ssh-config-target" bind:value={target}>
            {#each folders as path (path)}
              <option value={path}
                >{path === ""
                  ? `${inventory.workspace?.tree.name} (top)`
                  : path}</option
              >
            {/each}
          </select>
        </label>
        <p class="note">
          Each name on a <code>Host</code> line without a wildcard becomes a
          host, with its values worked out as <code>ssh</code> does: HostName is the
          address, Port the port, and a ProxyJump to another host of the file its
          jump host (several hops become a chain). A User, with its IdentityFile or
          the SSH agent when the config shows it, is proposed as a credential profile
          you name in the preview; no key is copied. Include lines are followed, legacy
          algorithms turn legacy crypto on, and forwards and keepalives are kept.
        </p>
        <div class="actions">
          <button
            type="submit"
            class="primary"
            data-ssh-config="preview"
            disabled={busy || !path.trim()}>Preview</button
          >
        </div>
      </form>
    {:else if step === "preview" && preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {counts.create} new, {counts.exists} already in the workspace,
        {counts.fail} with errors. Nothing is written until you import.
      </p>
      {#if preview.skipped.length > 0}
        <details
          class="note warning"
          data-preview-skipped={preview.skipped.length}
        >
          <summary
            >{preview.skipped.length === 1
              ? "1 entry of the file is not imported"
              : `${preview.skipped.length} entries of the file are not imported`}</summary
          >
          <ul>
            {#each preview.skipped as entry, index (index)}
              <li data-preview-skipped-entry={entry.name}>{describe(entry)}</li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if preview.included.length > 0}
        <details class="note" data-preview-included={preview.included.length}>
          <summary
            >{preview.included.length === 1
              ? "1 included file"
              : `${preview.included.length} included files`}</summary
          >
          <ul>
            {#each preview.included as entry, index (index)}
              <li data-preview-included-entry={entry.name}>
                {describe(entry)}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the users of the file. Name the one each
            login uses, or leave the name empty for none. Import creates these
            profiles in your credential store: one that has a key file refers to
            it where it is, one that uses the SSH agent has no key of its own,
            and an existing profile with the same name is never overwritten. A
            login that says no key and no agent is left to set up in
            Credentials. The import copies no key and stores no password.
          </p>
          {#each preview.proposedProfiles as proposed, index (profileKey(proposed))}
            <label
              class="row"
              data-proposed-profile={proposed.username}
              data-problem={proposed.problem ? "" : undefined}
              title={proposed.login === null
                ? "How it logs in is set up in Credentials"
                : `Logs in with ${how(proposed.login)}`}
            >
              <span class="user">{proposed.username}</span>
              <input
                name="ssh-config-profile-{index}"
                aria-label="Profile name for {proposed.username} with {how(
                  proposed.login,
                )}"
                bind:value={profileNames[profileKey(proposed)]}
                onchange={refresh}
                autocomplete="off"
                spellcheck="false"
              />
              <span class="count">
                {how(proposed.login)}, {proposed.rows}
                {proposed.rows === 1 ? "host" : "hosts"}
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
              <th>Line</th><th></th><th>Name</th><th>Address</th><th>Details</th
              >
            </tr>
          </thead>
          <tbody>
            {#each preview.hosts as entry, index (index)}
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
                          () => replace[id] ?? false, (on) => (replace[id] = on)
                        }
                      />
                      Replace
                    </label>
                  {:else}Error{/if}
                </td>
                <td
                  title={entry.file !== null
                    ? `In the included file ${entry.file}`
                    : undefined}>{entry.name}</td
                >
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
                  {#if entry.note}
                    <span data-preview-note>{entry.note}</span>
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
          data-ssh-config="import"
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
                  <li data-report-entry={entry.name}>{describe(entry)}</li>
                {/each}
              </ul>
            {/if}
          </section>
        {/each}
        {#if report.files.length > 0}
          <section data-report-files data-count={report.files.length}>
            <h3>Included files: {report.files.length}</h3>
            <ul>
              {#each report.files as entry, index (index)}
                <li data-report-file={entry.name}>{describe(entry)}</li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if report.profiles.length > 0}
          <section data-report-profiles>
            <h3>Credential profiles</h3>
            <p class="note">
              The import made the profiles that say how they log in. A key file
              is only referred to: if it has a passphrase you are asked for it
              when you connect.
            </p>
            <ul>
              {#each report.profiles as profile (profile.name + " / " + profile.username)}
                <li
                  data-report-profile={profile.name}
                  data-created={profile.created ? "" : undefined}
                >
                  {profile.name} — user {profile.username}, {profile.hosts}
                  {profile.hosts === 1 ? "host" : "hosts"}{profile.login
                    ? `, ${how(profile.login)}`
                    : ""}{profile.created ? " (created)" : " (to set up)"}
                </li>
              {/each}
            </ul>
          </section>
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
        <button
          type="button"
          class="primary"
          data-ssh-config="close"
          onclick={onclose}>Close</button
        >
      </div>
    {/if}

    {#if error}
      <p class="error" role="alert" data-ssh-config-error>{error}</p>
    {/if}
    {#if step !== "report"}
      <footer>
        <button
          type="button"
          data-ssh-config="cancel"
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

  .outcome {
    white-space: nowrap;
  }

  .target {
    display: flex;
    gap: var(--space-2);
    align-items: center;
    margin-top: var(--space-1);
  }

  .profiles {
    display: grid;
    gap: var(--space-1);
  }

  .profiles .row {
    display: grid;
    grid-template-columns: 8rem minmax(10rem, 20rem) 1fr;
    gap: var(--space-2);
    align-items: center;
  }

  .profiles .user {
    font-weight: var(--weight-semibold);
  }

  .profiles .count {
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .note {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }

  .note.warning {
    color: var(--warning);
    line-height: 1.5;
  }

  details ul,
  section ul {
    margin: 0;
    padding: 0 var(--space-2) var(--space-1) var(--space-5);
  }

  details {
    max-height: 10rem;
    overflow: auto;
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
