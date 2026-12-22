<script lang="ts">
  // The Preferences view's session log section (#151): the folder logs go
  // to and how each file is named, both per computer. A workspace may
  // suggest a folder; logs go there only after this user's yes.
  import { approvalChanges, approvalsChanged } from "./approvals.svelte";
  import { inventory } from "./inventory.svelte";
  import {
    approveLogFolder,
    logSettings,
    previewLogFileName,
    type LogNamePreview,
    type LogSettings,
  } from "./logs";
  import { changePreferences, preferences } from "./preferences.svelte";
  import { pickWorkspaceFolder } from "./workspace";
  import { visible } from "./visible";

  const current = $derived(preferences.current);

  let settings = $state<LogSettings | null>(null);
  let failed = $state<string | null>(null);
  let template = $state(preferences.current.logFileName);
  let preview = $state<LogNamePreview | null>(null);

  async function reload() {
    try {
      settings = await logSettings();
      failed = null;
    } catch (error) {
      failed = String(error);
    }
  }

  // Again when the open workspace changes (its suggestion is shown) and
  // when an approval is taken back in the list below (#211).
  $effect(() => {
    void inventory.workspace?.root;
    void approvalChanges.count;
    void reload();
  });

  // The template as the core reads it, as it is typed.
  let latest = 0;
  async function check(text: string) {
    const mine = ++latest;
    try {
      const answer = await previewLogFileName(text);
      if (mine === latest) preview = answer;
    } catch {
      if (mine === latest) preview = null;
    }
  }
  $effect(() => {
    void check(template);
  });

  async function chooseFolder(folder: string) {
    await changePreferences({ logFolder: folder.trim() });
    await reload();
  }

  async function browse() {
    const folder = await pickWorkspaceFolder(
      "Choose the folder for session logs",
    );
    if (folder) await chooseFolder(folder);
  }

  async function saveTemplate() {
    // A template the core refuses is not saved: the example says why.
    const text = template;
    try {
      const answer = await previewLogFileName(text);
      preview = answer;
      if (answer.error) return;
    } catch {
      return;
    }
    await changePreferences({ logFileName: text.trim() });
    await reload();
  }

  async function approve(path: string) {
    try {
      await approveLogFolder(path);
      failed = null;
      approvalsChanged();
    } catch (error) {
      failed = String(error);
    }
    await reload();
  }

  const suggestion = $derived(settings?.root.suggestion ?? null);
  const source = $derived(
    settings?.root.source === "preference"
      ? "the folder you chose"
      : settings?.root.source === "workspace"
        ? "the folder this workspace suggests, which you approved"
        : "the app's own folder",
  );
</script>

<section class="logs" data-log-settings>
  <h3>Session logs</h3>
  <div class="fields">
    <label for="preference-log-folder">Log folder</label>
    <span class="row">
      <input
        id="preference-log-folder"
        type="text"
        name="preference-log-folder"
        placeholder={settings?.defaultFolder ?? "The app's own folder"}
        value={current.logFolder}
        title="A full path on this computer. Empty: the app's own folder. Logs are kept below it, one folder per workspace."
        onchange={(event) => void chooseFolder(event.currentTarget.value)}
      />
      <button type="button" data-log-folder-browse onclick={browse}
        >Browse…</button
      >
    </span>

    <label for="preference-log-file-name">File name</label>
    <input
      id="preference-log-file-name"
      type="text"
      name="preference-log-file-name"
      placeholder={settings?.defaultTemplate ?? "{date}_{time}"}
      bind:value={template}
      title="Text and fields in braces. The extension .log is added."
      onchange={() => void saveTemplate()}
    />
  </div>

  {#if preview?.error}
    <p class="problem" role="alert" data-log-name-error>{preview.error}.</p>
  {:else if preview?.example}
    <p class="hint" data-log-name-example>
      Example: <code>{preview.example}</code>
    </p>
  {/if}
  {#if settings}
    <p class="hint" data-log-fields>
      Fields:
      {#each settings.fields as [name, what], index (name)}
        <span title={what}><code>{`{${name}}`}</code></span>{index <
        settings.fields.length - 1
          ? ", "
          : "."}
      {/each}
      The ticket is asked when a session opens. Anything a field holds that a file
      name cannot is replaced by an underscore.
    </p>
    <p class="hint" data-log-folder-now>
      Logs go to <code>{settings.root.folder}</code> ({source}), in a folder per
      workspace and host.
    </p>
    {#if settings.root.problem}
      <p class="problem" role="alert" data-log-folder-problem>
        {settings.root.problem}.
      </p>
    {/if}
    {#if suggestion}
      {#if suggestion.problem}
        <p class="hint" data-log-suggestion-problem>
          This workspace suggests <code>{visible(suggestion.path)}</code> for
          its logs, which cannot be used: {suggestion.problem}.
        </p>
      {:else if suggestion.approved}
        <p class="hint" data-log-suggestion="approved">
          This workspace suggests <code>{visible(suggestion.path)}</code> for its
          logs, and you approved it.
        </p>
      {:else}
        <div class="suggestion" data-log-suggestion="asking">
          <p>
            This workspace suggests keeping its logs in
            <code>{visible(suggestion.path)}</code>. Logs can hold what a device
            shows, secrets included, so they go there only if you say yes. Until
            then they go to {settings.root.folder}.
          </p>
          <button
            type="button"
            data-log-suggestion-approve
            onclick={() => void approve(suggestion.path)}
            >Use this folder</button
          >
        </div>
      {/if}
    {/if}
  {/if}
  {#if failed}
    <p class="problem" role="alert" data-log-settings-error>{failed}</p>
  {/if}
</section>

<style>
  .logs {
    display: grid;
    gap: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  p {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  code {
    font-family: var(--font-mono);
  }

  .fields {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }

  .fields > label {
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .row {
    display: flex;
    gap: var(--space-2);
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--danger);
  }

  .suggestion {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border-strong);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
</style>
