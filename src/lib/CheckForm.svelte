<script lang="ts">
  // The form for one rule about configurations (#710): the hosts it is for,
  // and for each kind of device the lines that must and must not be there. It
  // can be tried on the backups before it is saved.
  import { untrack } from "svelte";
  import CheckResults from "./CheckResults.svelte";
  import ChangedOnDisk from "./ChangedOnDisk.svelte";
  import {
    draftOf,
    newPart,
    newRule,
    partText,
    PART_WORDS,
    ruleOf,
    runChecks,
    scopeText,
    type CheckReport,
    type CheckRule,
    type PartDraft,
  } from "./checks";
  import { inventory, saveCheckRule, workspaceHere } from "./inventory.svelte";
  import { giveToView } from "./keys";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { followOnDisk } from "./onDisk.svelte";
  import { allFolders, allHosts, sameName } from "./workspace";

  interface Props {
    /** The rule being edited; null for a new one. */
    rule: CheckRule | null;
    /** What a new one starts as. */
    start?: CheckRule;
    onclose: () => void;
  }

  let { rule, start, onclose }: Props = $props();
  const workspace = workspaceHere();

  // The form is for the rule it opened with; what changes on disk reaches it
  // through `followOnDisk`.
  // svelte-ignore state_referenced_locally
  let shown = $state.raw(rule);
  // svelte-ignore state_referenced_locally
  let draft = $state(draftOf(rule ?? start ?? newRule()));
  /** What it opened as: a form that differs has something to lose. */
  // svelte-ignore state_referenced_locally
  let opened = $state.raw(ruleOf(draftOf(rule ?? start ?? newRule())));
  const mine = $derived(ruleOf(draft));
  const edited = () => JSON.stringify(mine) !== JSON.stringify(opened);

  let error = $state<string | null>(null);
  let saving = $state(false);
  let trying = $state(false);
  let tried = $state.raw<{ report: CheckReport; of: string } | null>(null);
  /** Whether what was tried is still what the form says. */
  const current = $derived(tried?.of === JSON.stringify(mine));

  closesWithWorkspace(
    () =>
      shown === null
        ? "the form for a new configuration check"
        : `the form for the configuration check ${shown.name}`,
    edited,
    "checks",
  );

  const disk = followOnDisk<CheckRule>({
    shown: () => shown,
    listed: (name) =>
      inventory.workspace?.check_rules.find((listed) =>
        sameName(listed.rule.name, name),
      )?.rule ?? null,
    mine: () => mine,
    edited: () => shown !== null && edited(),
    saving: () => saving,
    keep(now) {
      shown = now;
      error = null;
    },
    take(now) {
      error = null;
      if (now === null) return onclose();
      shown = now;
      draft = draftOf(now);
      opened = ruleOf(draft);
    },
  });
  const other = $derived(disk.other);

  const VALUES: { label: string; of: (rule: CheckRule) => string }[] = [
    { label: "Name", of: (rule) => rule.name },
    { label: "Why", of: (rule) => rule.why },
    { label: "On", of: (rule) => (rule.enabled ? "yes" : "no") },
    { label: "For", of: (rule) => scopeText(rule.scope) },
    {
      label: "What it asks",
      of: (rule) => rule.parts.map(partText).join("\n\n"),
    },
    {
      label: "Exceptions",
      of: (rule) =>
        rule.exceptions
          .map(({ host, reason }) => `${host}: ${reason}`)
          .join("\n"),
    },
  ];

  const tree = $derived(inventory.workspace?.tree ?? null);
  const folders = $derived(tree ? allFolders(tree) : []);
  const hosts = $derived(tree ? allHosts(tree) : []);
  const filters = $derived(inventory.workspace?.filters ?? []);
  const platforms = $derived(
    inventory.workspace?.platforms.map(({ definition }) => definition.name) ??
      [],
  );
  const definitionOf = (name: string) =>
    inventory.workspace?.platform_names[name.trim().toLowerCase()]?.definition;

  /** The scope as one value of the list. */
  const scope = $derived(
    draft.scope.kind === "folder"
      ? `folder:${draft.scope.path}`
      : `filter:${draft.scope.name}`,
  );
  const scopeThere = $derived(
    draft.scope.kind === "folder"
      ? folders.some(({ path }) => `folder:${path}` === scope)
      : filters.some(({ name }) => `filter:${name}` === scope),
  );
  function chooseScope(value: string) {
    const name = value.slice("folder:".length);
    draft.scope = value.startsWith("folder:")
      ? { kind: "folder", path: name }
      : { kind: "filter", name };
  }

  const has = (part: PartDraft, platform: string) =>
    part.platforms.some(
      (name) => name === platform || definitionOf(name) === platform,
    );
  function choosePlatform(part: PartDraft, platform: string, on: boolean) {
    part.platforms = on
      ? [...part.platforms, platform]
      : part.platforms.filter(
          (name) => name !== platform && definitionOf(name) !== platform,
        );
  }
  /** Those it names that no definition has. */
  const unknown = (part: PartDraft) =>
    part.platforms.filter(
      (name) => !platforms.includes(name) && definitionOf(name) === undefined,
    );

  async function save() {
    if (saving) return;
    saving = true;
    try {
      await saveCheckRule(workspace, shown, mine);
      onclose();
    } catch (failure) {
      error = disk.refused(failure);
    } finally {
      saving = false;
    }
  }

  async function tryIt() {
    if (trying) return;
    trying = true;
    const asked = mine;
    try {
      const report = await runChecks(workspace, [{ ...asked, enabled: true }]);
      tried = { report, of: JSON.stringify(asked) };
      error = null;
    } catch (failure) {
      tried = null;
      error = String(failure);
    } finally {
      trying = false;
    }
  }

  /** Unfolds the conditions of a part that has some, as it appears. */
  const unfoldIfUsed = (part: PartDraft) => (details: HTMLDetailsElement) =>
    untrack(() => {
      details.open = !!(part.each || part.when || part.unless);
    });

  const TEXTS = [
    {
      key: "mustHave",
      hint: "Each of these lines has to be there.",
      placeholder: "ntp server * 10.0.0.1 *",
    },
    {
      key: "mustNotHave",
      hint: "None of these lines may be there.",
      placeholder: "ip http server",
    },
    {
      key: "nothingElse",
      hint: "A line like this has to be one of the lines above.",
      placeholder: "ntp server *",
    },
  ] as const;
  const CONDITIONS = [
    { key: "when", placeholder: "switchport mode access" },
    { key: "unless", placeholder: "shutdown" },
  ] as const;
  const rows = (text: string) => Math.min(8, text.split("\n").length + 1);
</script>

<form
  data-check-form
  onsubmit={(event) => {
    event.preventDefault();
    void save();
  }}
>
  <h3>{shown === null ? "New rule" : `Rule ${shown.name}`}</h3>
  {#if other}
    <ChangedOnDisk
      title={other.now === null
        ? `The rule ${shown?.name} is no longer on disk, or cannot be read there. Keep yours to save it as a new one, or take theirs to drop it.`
        : `The rule ${shown?.name ?? other.now.name} changed on disk since the form was opened. Nothing is saved until you choose.`}
      changes={[
        {
          id: "rule",
          label: null,
          values: VALUES.map(({ label, of }) => ({
            label,
            mine: of(mine),
            theirs: other.now ? of(other.now) : "",
          })).filter((value) => other.now && value.mine !== value.theirs),
        },
      ]}
      onchoose={(_, keep) => disk.choose(keep)}
    />
  {/if}

  <div class="fields">
    <label for="check-name">Name</label>
    <input
      id="check-name"
      name="check-name"
      autocomplete="off"
      bind:value={draft.name}
      {@attach giveToView}
    />
    <label for="check-why">Why</label>
    <input
      id="check-why"
      name="check-why"
      autocomplete="off"
      placeholder="Shown with a host that fails (optional)"
      bind:value={draft.why}
    />
    <label for="check-scope">For</label>
    <select
      id="check-scope"
      name="check-scope"
      value={scope}
      onchange={(event) => chooseScope(event.currentTarget.value)}
    >
      {#if !scopeThere}
        <option value={scope}>{scopeText(draft.scope)} (gone)</option>
      {/if}
      {#each folders as folder (folder.path)}
        <option value="folder:{folder.path}"
          >{folder.path === "" ? "Every host" : folder.path}</option
        >
      {/each}
      {#if filters.length > 0}
        <optgroup label="Saved filters">
          {#each filters as filter (filter.name)}
            <option value="filter:{filter.name}">{filter.name}</option>
          {/each}
        </optgroup>
      {/if}
    </select>
    <span></span>
    <label class="check">
      <input
        type="checkbox"
        name="check-enabled"
        bind:checked={draft.enabled}
      />
      On
    </label>
  </div>

  <p class="hint">
    Write one line of the configuration per row, without its indentation. A <code
      >*</code
    >
    on its own stands for any words, or none; inside a word for any text (<code
      >10.0.0.*</code
    >). Capital letters make no difference.
  </p>

  {#each draft.parts as part, index (index)}
    <fieldset data-check-part={index}>
      <legend>On these platforms</legend>
      <div class="platforms">
        {#each platforms as platform (platform)}
          <label class="check">
            <input
              type="checkbox"
              name="check-platform-{index}"
              value={platform}
              checked={has(part, platform)}
              disabled={!has(part, platform) &&
                draft.parts.some((other) => has(other, platform))}
              onchange={(event) =>
                choosePlatform(part, platform, event.currentTarget.checked)}
            />
            {platform}
          </label>
        {/each}
        {#each unknown(part) as platform (platform)}
          <label class="check error">
            <input
              type="checkbox"
              checked
              onchange={() => choosePlatform(part, platform, false)}
            />
            {platform} (no such platform)
          </label>
        {/each}
      </div>
      <div class="fields">
        {#each TEXTS as { key, hint, placeholder } (key)}
          <label for="check-{key}-{index}">{PART_WORDS[key]}</label>
          <span class="text">
            <textarea
              id="check-{key}-{index}"
              name="check-{key}-{index}"
              class="mono"
              rows={rows(part[key])}
              spellcheck="false"
              {placeholder}
              bind:value={part[key]}></textarea>
            <small>{hint}</small>
          </span>
        {/each}
      </div>
      <details {@attach unfoldIfUsed(part)}>
        <summary>Only in some blocks, or on some conditions</summary>
        <div class="fields">
          <label for="check-each-{index}">{PART_WORDS.each}</label>
          <span class="text">
            <input
              id="check-each-{index}"
              name="check-each-{index}"
              class="mono"
              spellcheck="false"
              autocomplete="off"
              placeholder="interface *"
              bind:value={part.each}
            />
            <small
              >Then the lines above are looked for in each block on its own: the
              line and what is indented below it.</small
            >
          </span>
          {#each CONDITIONS as { key, placeholder } (key)}
            <label for="check-{key}-{index}">{PART_WORDS[key]}</label>
            <textarea
              id="check-{key}-{index}"
              name="check-{key}-{index}"
              class="mono"
              rows={rows(part[key])}
              spellcheck="false"
              {placeholder}
              bind:value={part[key]}></textarea>
          {/each}
        </div>
      </details>
      {#if draft.parts.length > 1}
        <button
          type="button"
          class="small"
          data-check-part-remove={index}
          onclick={() => draft.parts.splice(index, 1)}
          >Remove these platforms</button
        >
      {/if}
    </fieldset>
  {/each}
  <button
    type="button"
    class="small"
    data-check="add-part"
    title="The same rule as other platforms write it"
    onclick={() => draft.parts.push(newPart())}>Add other platforms</button
  >

  <fieldset>
    <legend>Exceptions</legend>
    {#each draft.exceptions as exception, index (index)}
      <div class="exception" data-check-exception={exception.host}>
        <input
          name="check-exception-host-{index}"
          aria-label="Host left out"
          list="check-hosts"
          autocomplete="off"
          spellcheck="false"
          placeholder="Host"
          bind:value={exception.host}
        />
        <input
          name="check-exception-reason-{index}"
          aria-label="Why it is left out"
          autocomplete="off"
          placeholder="Why it is left out"
          bind:value={exception.reason}
        />
        <button
          type="button"
          class="small"
          onclick={() => draft.exceptions.splice(index, 1)}>Remove</button
        >
      </div>
    {/each}
    <datalist id="check-hosts">
      {#each hosts as host (host.id)}
        <option value={host.id}>{host.name}</option>
      {/each}
    </datalist>
    <button
      type="button"
      class="small"
      data-check="add-exception"
      onclick={() => draft.exceptions.push({ host: "", reason: "" })}
      >Leave out a host</button
    >
  </fieldset>

  {#if error}
    <p class="error" role="alert" data-check-form-error>{error}</p>
  {/if}
  <div class="actions">
    <button
      type="button"
      data-check="try"
      disabled={trying}
      title="Check the latest backups with the rule as it is here; nothing is saved"
      onclick={tryIt}>Try it</button
    >
    <span class="spacer"></span>
    <button type="button" data-check="cancel" onclick={onclose}>Cancel</button>
    <button type="submit" class="primary" data-check="save" disabled={saving}
      >Save</button
    >
  </div>
  {#if tried}
    <section class="tried" data-check-tried aria-label="What it finds">
      {#if !current}
        <p class="hint">The rule was changed since it was tried.</p>
      {/if}
      {#each tried.report.rules as report (report.rule)}
        {#if report.problem}
          <p class="error">{report.problem}</p>
        {/if}
        <CheckResults {report} backups={tried.report.backups} />
      {/each}
    </section>
  {/if}
</form>

<style>
  form,
  fieldset,
  .tried {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
    min-width: 0;
  }

  form {
    max-width: 52rem;
    font-size: var(--text-sm);
  }

  form > :global(*) {
    max-width: 100%;
  }

  h3,
  p {
    margin: 0;
  }

  h3 {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }

  fieldset {
    width: 100%;
    box-sizing: border-box;
    margin: 0;
    padding: var(--space-2) var(--space-3) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  legend {
    padding: 0 var(--space-1);
    font-weight: var(--weight-semibold);
  }

  .fields {
    width: 100%;
    display: grid;
    grid-template-columns: minmax(6rem, 11rem) minmax(0, 1fr);
    align-items: start;
    gap: var(--space-2) var(--space-3);
  }

  .fields > label:not(.check) {
    padding-top: var(--space-1);
  }

  .text {
    display: grid;
    gap: var(--space-0-5);
  }

  textarea,
  .text input {
    width: 100%;
    box-sizing: border-box;
  }

  textarea {
    resize: vertical;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .platforms,
  .exception,
  .actions {
    width: 100%;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
  }

  .exception input {
    flex: 1;
    min-width: 10rem;
  }

  .check {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }

  details {
    width: 100%;
  }

  summary {
    cursor: pointer;
  }

  details[open] summary {
    margin-bottom: var(--space-2);
  }

  small,
  .hint {
    color: var(--muted);
    line-height: 1.5;
  }

  .small {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
  }

  .spacer {
    flex: 1;
  }

  .tried {
    width: 100%;
    padding-top: var(--space-3);
    border-top: 1px solid var(--border);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
