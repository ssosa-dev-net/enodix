<script lang="ts">
  // The Preferences view's session log section (#151): the folder logs go
  // to and how each file is named, both per computer. A workspace may
  // suggest a folder; logs go there only after this user's yes. Where the
  // organisation's policy says which folder (#176), it is shown locked.
  import { NO_WORKSPACE } from "./madeFor";
  import { approvalChanges, approvalsChanged } from "./approvals.svelte";
  import { inventory, workspaceHere } from "./inventory.svelte";
  import LogCopies from "./LogCopies.svelte";
  import {
    approveLogFolder,
    checkLogs,
    logSettings,
    previewLogFileName,
    type LogCheck,
    type LogNamePreview,
    type LogSettings,
  } from "./logs";
  import { heldPreference, heldText, policy } from "./policy.svelte";
  import { changePreferences, preferences } from "./preferences.svelte";
  import { pickWorkspaceFolder } from "./workspace";
  import { visible } from "./visible";

  const current = $derived(preferences.current);
  const heldFolder = $derived(heldPreference("logFolder"));

  let settings = $state<LogSettings | null>(null);
  /** The workspace whose suggestion `settings` holds (#518). */
  let suggestedBy = NO_WORKSPACE;
  let failed = $state<string | null>(null);
  let template = $state(preferences.current.logFileName);
  let preview = $state<LogNamePreview | null>(null);

  /** The readings asked for: only the last one is shown, since an earlier
   * one can answer after it. */
  let readings = 0;
  async function reload() {
    const mine = ++readings;
    const root = workspaceHere();
    try {
      const found = await logSettings();
      if (mine !== readings || root !== workspaceHere()) return;
      settings = found;
      suggestedBy = root;
      failed = null;
    } catch (error) {
      if (mine === readings) failed = String(error);
    }
  }

  // Again when the open workspace changes (its suggestion is shown), when
  // an approval is taken back in the list below (#211) and when the policy
  // does.
  $effect(() => {
    void inventory.workspace?.root;
    void approvalChanges.count;
    void policy.view;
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
      await approveLogFolder(suggestedBy, path);
      failed = null;
      approvalsChanged();
    } catch (error) {
      failed = String(error);
    }
    await reload();
  }

  // The logs against the record beside them (#154).
  const SHOWN = 20;
  let checking = $state(false);
  let checked = $state<LogCheck | null>(null);
  let checkFailed = $state<string | null>(null);

  async function checkNow() {
    checking = true;
    checked = null;
    checkFailed = null;
    try {
      checked = await checkLogs();
    } catch (error) {
      checkFailed = String(error);
    }
    checking = false;
  }

  const logs = (count: number) => (count === 1 ? "1 log" : `${count} logs`);
  const jobRuns = (count: number) =>
    count === 1 ? "1 job run" : `${count} job runs`;
  const versions = (count: number) =>
    count === 1 ? "1 config version" : `${count} config versions`;
  // The logs, and the job runs (#495) and the versions in the config history
  // (#617) if the record tells of any.
  const unchanged = $derived.by(() => {
    if (!checked) return "";
    const runs = checked.runs.unchanged;
    const configs = checked.configs.unchanged;
    const all = [logs(checked.unchanged)];
    if (runs > 0) all.push(jobRuns(runs));
    if (configs > 0) all.push(versions(configs));
    const last = all.pop();
    return all.length > 0 ? `${all.join(", ")} and ${last}` : `${last}`;
  });
  const runsChanged = $derived(
    checked?.runs.deleted.filter((run) => run.changed).length ?? 0,
  );
  const runsElsewhere = $derived(
    (checked?.runs.elsewhere ?? []).reduce((sum, { runs }) => sum + runs, 0),
  );
  const versionsElsewhere = $derived(
    (checked?.configs.elsewhere ?? []).reduce(
      (sum, { versions }) => sum + versions,
      0,
    ),
  );

  const suggestion = $derived(settings?.root.suggestion ?? null);
  const source = $derived(
    {
      policy: "your own folder in the one your organisation set",
      preference: "the folder you chose",
      workspace: "the folder this workspace suggests, which you approved",
      default: "the app's own folder",
    }[settings?.root.source ?? "default"],
  );
</script>

{#snippet more(count: number)}
  {#if count > SHOWN}
    <p class="hint">
      And {count - SHOWN} more: the command line's
      <code>logs check</code> lists them all.
    </p>
  {/if}
{/snippet}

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
        value={heldText("logFolder") ?? current.logFolder}
        disabled={heldFolder !== null}
        aria-describedby={heldFolder ? "held-log-folder" : undefined}
        title="A full path on this computer. Empty: the app's own folder. Logs are kept below it, one folder per workspace."
        onchange={(event) => void chooseFolder(event.currentTarget.value)}
      />
      <button
        type="button"
        data-log-folder-browse
        disabled={heldFolder !== null}
        onclick={browse}>Browse…</button
      >
    </span>
    {#if heldFolder}
      <span></span>
      <p class="hint" id="held-log-folder" data-held={heldFolder.setting}>
        {heldFolder.note}
      </p>
    {/if}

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
    <div class="check">
      <button
        type="button"
        disabled={checking}
        title="Compares each log, and each job run kept here, with the hashes the app wrote down beside the logs. Reads them all."
        data-log-check-run
        onclick={() => void checkNow()}
        >{checking ? "Checking…" : "Check the logs"}</button
      >
      {#if checkFailed}
        <p class="problem" role="alert" data-log-check="failed">
          {checkFailed}
        </p>
      {:else if checked && checked.days === 0}
        <p class="hint" role="status" data-log-check="none">
          Nothing was logged to {checked.folder} with a record yet, so there is nothing
          to check.
        </p>
      {:else if checked}
        <div
          role="status"
          data-log-check={checked.passed ? "passed" : "differs"}
        >
          {#if checked.passed}
            <p>
              {unchanged} unchanged since written, and the record holds together.
            </p>
          {:else}
            <p class="problem">
              {checked.findings.length === 1
                ? "1 thing is"
                : `${checked.findings.length} things are`} not as recorded; {unchanged}
              unchanged.
            </p>
            <ul>
              {#each checked.findings.slice(0, SHOWN) as finding, index (index)}
                <li data-log-check-finding={finding.kind}>
                  <strong>{finding.kind}</strong>
                  <code>{visible(finding.file)}</code>: {visible(
                    finding.detail,
                  )}.
                </li>
              {/each}
            </ul>
            {@render more(checked.findings.length)}
          {/if}
          {#if checked.unfinished.length > 0}
            <div class="hint" data-log-check-uncovered>
              <p>
                Not checked: {logs(checked.unfinished.length)} with no end recorded
                (open now, or cut short by a crash).
              </p>
              <ul>
                {#each checked.unfinished.slice(0, SHOWN) as name (name)}
                  <li><code>{visible(name)}</code></li>
                {/each}
              </ul>
              {@render more(checked.unfinished.length)}
            </div>
          {/if}
          {#if checked.notCopied.length > 0}
            <div class="hint" data-log-check-not-copied>
              <p>
                Not copied, as they were never finished: {logs(
                  checked.notCopied.length,
                )}.
              </p>
              <ul>
                {#each checked.notCopied.slice(0, SHOWN) as name (name)}
                  <li><code>{visible(name)}</code></li>
                {/each}
              </ul>
              {@render more(checked.notCopied.length)}
            </div>
          {/if}
          {#if checked.earlier.length > 0}
            <p class="hint" data-log-check-earlier>
              {checked.copy ? "Not copied" : "Not checked"}: {logs(
                checked.earlier.length,
              )} from before the record began, which it only names.
            </p>
          {/if}
          {#if checked.deleted.length > 0}
            <p class="hint">
              {logs(checked.deleted.length)} deleted by the app by age (Keep logs),
              as the record says.
            </p>
          {/if}
          {#if checked.runs.unfinished.length > 0}
            <p class="hint" data-log-check-runs="unfinished">
              {jobRuns(checked.runs.unfinished.length)} with no end recorded (still
              going, or cut short): only the hosts that ended were checked.
            </p>
          {/if}
          {#if checked.runs.notWhole.length > 0}
            <p class="hint" data-log-check-runs="not-whole">
              {jobRuns(checked.runs.notWhole.length)} with a file that could not be
              written at the end: the record has no hash of it, only of the others.
            </p>
          {/if}
          {#if checked.runs.deleted.length > 0}
            <p class="hint" data-log-check-runs="deleted">
              {jobRuns(checked.runs.deleted.length)} deleted by hand or by age, as
              the record says{runsChanged > 0
                ? `, ${runsChanged} of them after its description was changed`
                : ""}.
            </p>
          {/if}
          {#if runsElsewhere > 0}
            <p class="hint" data-log-check-runs="elsewhere">
              Not checked: {jobRuns(runsElsewhere)} kept on another computer or in
              another folder.
            </p>
          {/if}
          {#if checked.runs.notRecorded > 0}
            <p class="hint" data-log-check-runs="not-recorded">
              Not checked: {jobRuns(checked.runs.notRecorded)} this record does not
              tell of, from before it did or recorded in another log folder.
            </p>
          {/if}
          {#if checked.configs.gone.length > 0}
            <div class="hint" data-log-check-configs="gone">
              <p>
                Gone: {versions(checked.configs.gone.length)}. Whether the app
                deleted them is in the record of the log folder that took over
                since.
              </p>
              <ul>
                {#each checked.configs.gone.slice(0, SHOWN) as name (name)}
                  <li><code>{visible(name)}</code></li>
                {/each}
              </ul>
              {@render more(checked.configs.gone.length)}
            </div>
          {/if}
          {#if checked.configs.deleted.length > 0}
            <p class="hint" data-log-check-configs="deleted">
              {versions(checked.configs.deleted.length)} deleted by the app (a host's
              setting "Keep backup versions"), as the record says.
            </p>
          {/if}
          {#if versionsElsewhere > 0}
            <p class="hint" data-log-check-configs="elsewhere">
              Not checked: {versions(versionsElsewhere)} kept on another computer
              or in another folder.
            </p>
          {/if}
          {#if checked.configs.notRecorded > 0}
            <p class="hint" data-log-check-configs="not-recorded">
              Not checked: {versions(checked.configs.notRecorded)} this record does
              not tell of: from before it did, recorded in another log folder, or
              put there by somebody else.
            </p>
          {/if}
          {#if checked.last}
            <p class="hint" data-log-check-last>
              The record has {checked.entries === 1
                ? "1 entry"
                : `${checked.entries} entries`} of {checked.days === 1
                ? "1 day"
                : `${checked.days} days`}. It is not signed, so this does not
              find a change by someone who rewrote it too. Keep its last hash
              (in {checked.last.file}) somewhere else to check against later:
              <code>{checked.last.hash}</code>
            </p>
          {/if}
        </div>
      {/if}
    </div>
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
  <LogCopies {settings} {reload} />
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

  .check {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }

  .check ul {
    margin: var(--space-1) 0;
    padding-left: var(--space-4);
    line-height: 1.5;
    overflow-wrap: anywhere;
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
