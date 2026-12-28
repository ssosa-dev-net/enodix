<script lang="ts">
  // The OpenSSH config import, in its tab (#26; one at a time, as the
  // shell keeps one previewed file): file, preview, report. The tree stays
  // in view beside it and updates when the import writes.
  import FolderGives from "./FolderGives.svelte";
  import { giveToView } from "./keys";
  import { ImportState } from "./importState.svelte";
  import "./importView.css";
  import {
    inventory,
    runSshConfigImport,
    workspaceHere,
  } from "./inventory.svelte";
  import {
    defaultSshConfigPath,
    pickSshConfigFile,
    previewSshConfig,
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

  const flow = new ImportState<"file", SshConfigPreview>({
    steps: ["file"],
    from: () => "an SSH config file",
    folder: () => folder,
    rows: (preview) => preview.hosts,
  });
  let path = $state("");
  /** The name given to the profile of each login, by `profileKey`. */
  let profileNames = $state<Record<string, string>>({});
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
    (flow.preview?.proposedProfiles ?? []).flatMap((proposed) => {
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

  async function browse() {
    const picked = await pickSshConfigFile();
    if (picked !== null) path = picked;
  }

  function showPreview() {
    return flow.attempt(async () => {
      profileNames = {};
      let shown = await previewSshConfig(
        workspace,
        path.trim(),
        flow.target,
        [],
      );
      // A login met for the first time is proposed under its username (or
      // that with a number), until the user types another (or none).
      const added = shown.proposedProfiles.filter(
        (proposed) => !(profileKey(proposed) in profileNames),
      );
      if (added.length > 0) {
        for (const proposed of added) {
          profileNames[profileKey(proposed)] = proposed.suggestedName;
        }
        flow.preview = shown;
        shown = await previewSshConfig(
          workspace,
          null,
          flow.target,
          profiles(),
        );
      }
      flow.show(shown);
    });
  }

  /** The preview again, after a profile was named; the ticks are kept. */
  const refresh = flow.refresher(() =>
    previewSshConfig(workspace, null, flow.target, profiles()),
  );

  const run = () =>
    flow.run(() => runSshConfigImport(workspace, profiles(), flow.confirmed));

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

{#snippet dismiss()}
  <button
    type="button"
    data-ssh-config="cancel"
    disabled={flow.busy}
    onclick={onclose}>Cancel</button
  >
{/snippet}

<div class="import" data-view="ssh-config-import" data-step={flow.step}>
  <div class="inner">
    <h2>Import hosts from an SSH config file</h2>

    {#if flow.step === "file"}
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
          <select name="ssh-config-target" bind:value={flow.target}>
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
          {@render dismiss()}
          <button
            type="submit"
            class="primary"
            data-ssh-config="preview"
            disabled={flow.busy || !path.trim()}>Preview</button
          >
        </div>
      </form>
    {:else if flow.step === "preview" && flow.preview}
      <p class="note" tabindex="-1" data-preview-summary {@attach giveToView}>
        {flow.counts.create} new, {flow.counts.exists} already in the workspace,
        {flow.counts.fail} with errors. Nothing is written until you import.
      </p>
      {#if flow.preview.skipped.length > 0}
        <details
          class="note warning"
          data-preview-skipped={flow.preview.skipped.length}
        >
          <summary
            >{flow.preview.skipped.length === 1
              ? "1 entry of the file is not imported"
              : `${flow.preview.skipped.length} entries of the file are not imported`}</summary
          >
          <ul>
            {#each flow.preview.skipped as entry, index (index)}
              <li data-preview-skipped-entry={entry.name}>{describe(entry)}</li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if flow.preview.included.length > 0}
        <details
          class="note"
          data-preview-included={flow.preview.included.length}
        >
          <summary
            >{flow.preview.included.length === 1
              ? "1 included file"
              : `${flow.preview.included.length} included files`}</summary
          >
          <ul>
            {#each flow.preview.included as entry, index (index)}
              <li data-preview-included-entry={entry.name}>
                {describe(entry)}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
      {#if flow.preview.proposedProfiles.length > 0}
        <div class="profiles" data-proposed-profiles>
          <p class="note">
            Credential profiles for the users of the file. Name the one each
            login uses, or leave the name empty for none. Import creates these
            profiles in your credential store: one that has a key file refers to
            it where it is, one that uses the SSH agent has no key of its own,
            and an existing profile with the same name is never overwritten. A
            login that says no key and no agent is left to set up in Logins. The
            import copies no key and stores no password.
          </p>
          {#each flow.preview.proposedProfiles as proposed, index (profileKey(proposed))}
            <label
              class="row"
              data-proposed-profile={proposed.username}
              data-problem={proposed.problem ? "" : undefined}
              title={proposed.login === null
                ? "How it logs in is set up in Logins"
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
        {@render dismiss()}
        <button type="button" onclick={() => (flow.step = "file")}>Back</button>
        <button
          type="button"
          class="primary"
          data-ssh-config="import"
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
        {#if flow.report.files.length > 0}
          <section data-report-files data-count={flow.report.files.length}>
            <h3>Included files: {flow.report.files.length}</h3>
            <ul>
              {#each flow.report.files as entry, index (index)}
                <li data-report-file={entry.name}>{describe(entry)}</li>
              {/each}
            </ul>
          </section>
        {/if}
        {#if flow.report.profiles.length > 0}
          <section data-report-profiles>
            <h3>Credential profiles</h3>
            <p class="note">
              The import made the profiles that say how they log in. A key file
              is only referred to: if it has a passphrase you are asked for it
              when you connect.
            </p>
            <ul>
              {#each flow.report.profiles as profile (profile.name + " / " + profile.username)}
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
          data-ssh-config="close"
          onclick={onclose}>Close</button
        >
      </div>
    {/if}

    {#if flow.error}
      <p class="error" role="alert" data-ssh-config-error>{flow.error}</p>
    {/if}
  </div>
</div>

<style>
  .target {
    margin-top: var(--space-1);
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

  details ul {
    margin: 0;
    padding: 0 var(--space-2) var(--space-1) var(--space-5);
  }

  details {
    max-height: 10rem;
    overflow: auto;
  }
</style>
