<script lang="ts">
  // Configuration checks, in their tab (#710): the workspace's rules, each
  // with what it found in the newest backup of its hosts, and the form that
  // makes or changes one. It checks again by itself when a backup or the
  // workspace changes; nothing here connects to a device.
  import { save } from "@tauri-apps/plugin-dialog";
  import { SvelteSet } from "svelte/reactivity";
  import CheckForm from "./CheckForm.svelte";
  import { followChecks } from "./checkReport.svelte";
  import CheckResults from "./CheckResults.svelte";
  import {
    exampleRules,
    exportChecks,
    scopeText,
    type CheckRule,
    type ListedCheck,
    type Outcome,
    type RuleReport,
  } from "./checks";
  import {
    inventory,
    removeCheckRule,
    saveCheckRule,
    workspaceHere,
  } from "./inventory.svelte";
  import { visible } from "./visible";

  const workspace = workspaceHere();
  const rules = $derived(inventory.workspace?.check_rules ?? []);

  const checks = followChecks();
  const report = $derived(checks.report);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let query = $state("");
  /** The rules whose hosts are shown, by name. */
  const unfolded = new SvelteSet<string>();
  /** The rule in the form (null: a new one, that starts as `start`). */
  let form = $state.raw<{ rule: CheckRule | null; start?: CheckRule } | null>(
    null,
  );
  /** The examples, while the user picks what a new rule starts as. */
  let examples = $state.raw<CheckRule[] | null>(null);

  const reports = $derived(
    new Map(report?.rules.map((found) => [found.rule, found]) ?? []),
  );

  const count = (found: RuleReport, outcome: Outcome) =>
    found.results.filter((result) => result.outcome === outcome).length;
  /** How many hosts fail it since their last backup. */
  const fresh = (found: RuleReport) =>
    found.results.filter((result) => result.new).length;
  const COUNTS: { outcome: Outcome; words: string }[] = [
    { outcome: "failed", words: "failed" },
    { outcome: "passed", words: "passed" },
    { outcome: "notChecked", words: "not checked" },
    { outcome: "excepted", words: "excepted" },
  ];

  /** Saves `rule` over the one listed; whether it was. */
  async function change(listed: ListedCheck, rule: CheckRule) {
    try {
      await saveCheckRule(workspace, $state.snapshot(listed.rule), rule);
      error = null;
      return true;
    } catch (reason) {
      error = String(reason);
      return false;
    }
  }

  async function toggle(listed: ListedCheck, box: HTMLInputElement) {
    const rule = $state.snapshot(listed.rule);
    if (!(await change(listed, { ...rule, enabled: box.checked })))
      box.checked = listed.rule.enabled;
  }

  function except(listed: ListedCheck, host: string, reason: string) {
    const rule = $state.snapshot(listed.rule);
    const exceptions = [...rule.exceptions, { host, reason }];
    return change(listed, { ...rule, exceptions });
  }

  async function add() {
    notice = null;
    try {
      examples = await exampleRules();
      error = null;
    } catch (reason) {
      error = String(reason);
    }
  }

  function open(rule: CheckRule | null, start?: CheckRule) {
    examples = null;
    error = null;
    notice = null;
    form = { rule: rule && $state.snapshot(rule), start };
  }

  async function exportCsv() {
    notice = null;
    try {
      const path = await save({
        title: "Save what the checks found as",
        defaultPath: "configuration-checks.csv",
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (path === null) return;
      await exportChecks(workspace, path);
      notice = `Saved to ${path}`;
      error = null;
    } catch (reason) {
      error = String(reason);
    }
  }

  function fold(name: string) {
    if (!unfolded.delete(name)) unfolded.add(name);
  }

  // Escape goes back from choosing an example; a form with something typed
  // is left by its own button.
  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && examples) examples = null;
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="view"
  data-view="checks"
  data-checks-run={report === null || checks.running ? undefined : ""}
  {onkeydown}
>
  <section class="inner" aria-labelledby="checks-title">
    <h2 id="checks-title">Configuration checks</h2>
    {#if form}
      {#key form}
        <CheckForm
          rule={form.rule}
          start={form.start}
          onclose={() => (form = null)}
        />
      {/key}
    {:else if examples}
      <p class="note">
        Start from an example and put your own values in it, or from an empty
        rule. An example is not a rule of yours until you save it.
      </p>
      <ul class="examples">
        {#each examples as example (example.name)}
          <li>
            <button
              type="button"
              data-check-example={example.name}
              onclick={() => open(null, example)}
            >
              <strong>{example.name}</strong>
              <span class="note">{example.why}</span>
            </button>
          </li>
        {/each}
      </ul>
      <div class="bar">
        <button type="button" data-checks="empty" onclick={() => open(null)}
          >Empty rule</button
        >
        <button type="button" onclick={() => (examples = null)}>Cancel</button>
      </div>
    {:else}
      <p class="note">
        Rules of your own, checked on the latest backup of each host: what must
        be in a configuration, and what must not. Nothing connects to a device.
        The rules are kept in the workspace (<code>_checks.yaml</code>).
      </p>
      <div class="bar">
        <button
          type="button"
          class:primary={rules.length === 0}
          data-checks="new"
          onclick={add}>New rule…</button
        >
        {#if rules.length > 0}
          <button
            type="button"
            data-checks="export"
            title="Save every host's result as a CSV file"
            onclick={exportCsv}>Save as CSV…</button
          >
          <input
            type="search"
            name="checks-query"
            aria-label="Filter the hosts"
            placeholder="Filter by host"
            autocomplete="off"
            spellcheck="false"
            bind:value={query}
          />
        {/if}
      </div>
      {#if rules.length === 0}
        <p class="note" data-checks-empty>No rules yet.</p>
      {/if}
      <ul>
        {#each rules as listed (listed.rule.name)}
          {@const rule = listed.rule}
          {@const found = rule.enabled ? reports.get(rule.name) : undefined}
          {@const open_ = unfolded.has(rule.name)}
          <li class="rule" data-check-rule={rule.name}>
            <div class="row">
              <input
                type="checkbox"
                name="check-on"
                aria-label="Check {rule.name}"
                title={rule.enabled ? "Turn the rule off" : "Turn the rule on"}
                checked={rule.enabled}
                onchange={(event) => void toggle(listed, event.currentTarget)}
              />
              <button
                type="button"
                class="title"
                data-check-fold={rule.name}
                aria-expanded={open_}
                disabled={!found}
                onclick={() => fold(rule.name)}
              >
                <strong class:off={!rule.enabled}>{visible(rule.name)}</strong>
                <span class="note"
                  >{visible(scopeText(rule.scope))}{rule.why
                    ? `: ${visible(rule.why)}`
                    : ""}</span
                >
              </button>
              <span class="counts">
                {#if !rule.enabled}
                  <span class="note">off</span>
                {:else if found}
                  {#each COUNTS as { outcome, words } (outcome)}
                    {@const n = count(found, outcome)}
                    {#if n > 0}
                      <span class={outcome} data-check-count={outcome}
                        >{n}
                        {words}{outcome === "failed" && fresh(found) > 0
                          ? ` (${fresh(found)} new)`
                          : ""}</span
                      >
                    {/if}
                  {/each}
                {/if}
              </span>
              <button
                type="button"
                class="small"
                data-check="edit"
                onclick={() => open(rule)}>Edit</button
              >
              <button
                type="button"
                class="small"
                data-check="delete"
                onclick={() => removeCheckRule($state.snapshot(rule))}
                >Delete</button
              >
            </div>
            {#if listed.problem}
              <p class="error" data-check-problem>{visible(listed.problem)}</p>
            {/if}
            {#if open_ && found && report}
              <div class="found">
                <CheckResults
                  report={found}
                  backups={report.backups}
                  {query}
                  onexcept={(host, reason) => except(listed, host, reason)}
                />
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if notice}
      <p class="note" role="status" data-checks-notice>{notice}</p>
    {/if}
    {#if error ?? checks.error}
      <p class="error" role="alert" data-checks-error>
        {error ?? checks.error}
      </p>
    {/if}
  </section>
</div>

<style>
  .view {
    height: 100%;
    min-height: 0;
    overflow: auto;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .inner {
    max-width: 64rem;
    display: grid;
    align-content: start;
    gap: var(--space-3);
    padding: var(--space-3);
  }

  h2,
  p {
    margin: 0;
  }

  h2 {
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  .note {
    color: var(--muted);
    line-height: 1.5;
  }

  .bar,
  .row,
  .counts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .bar input {
    flex: 1;
    min-width: 12rem;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }

  .rule {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .title,
  .examples button {
    display: grid;
    justify-content: start;
    justify-items: start;
    gap: 0;
    min-height: 0;
    padding: var(--space-0-5) var(--space-1);
    text-align: left;
    overflow-wrap: anywhere;
  }

  .title {
    flex: 1;
    min-width: 12rem;
    border-color: transparent;
    background: none;
    color: inherit;
    opacity: 1;
  }

  .examples button {
    width: 100%;
    padding: var(--space-1-5) var(--space-2);
  }

  /* A rule turned off is quieter, still readable. */
  .off {
    color: var(--muted);
  }

  .counts .failed {
    color: var(--danger);
    font-weight: var(--weight-semibold);
  }

  .counts .notChecked,
  .counts .excepted {
    color: var(--muted);
  }

  .small {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
  }

  .found {
    padding: var(--space-2) var(--space-1) var(--space-1);
    border-top: 1px solid var(--border);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
