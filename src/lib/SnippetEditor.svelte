<script lang="ts">
  // The snippet editor tab (#10, item 8): a snippet's name, group and text
  // with room to read it, at least 80 columns without wrapping, line
  // numbers, and the variables found in the text listed beside it.
  // Subject: the snippet's name; null for a new snippet; a recording's key
  // (`recorded:<n>`, #162) for a new snippet holding the steps a session's
  // recording made. Saved, a new (or renamed) snippet's tab moves to the
  // snippet's name, so a tab is never about a name that is gone.
  import { onDestroy, untrack } from "svelte";
  import Button from "./Button.svelte";
  import ChangedOnDisk from "./ChangedOnDisk.svelte";
  import { inventory, saveSnippet, workspaceHere } from "./inventory.svelte";
  import {
    NEW_SNIPPET,
    registerSnippet,
    unregisterSnippet,
  } from "./snippetDrafts.svelte";
  import { notSaved } from "./lostComments.svelte";
  import { followOnDisk } from "./onDisk.svelte";
  import { variablesOf } from "./snippets.svelte";
  import {
    forgetRecorded,
    isRecorded,
    looksRecorded,
    recordedOf,
  } from "./recordedSnippets";
  import { checkSteps, stepsText, type StepProblem } from "./steps";
  import StepsEditor from "./StepsEditor.svelte";
  import { fromText, toDraft, toSteps, type DraftSteps } from "./stepsDraft";
  import { openView } from "./views";
  import { sameName, type Snippet, type SnippetSteps } from "./workspace";

  interface Props {
    /** The tab that shows this editor, to be asked about when it closes. */
    tab: number;
    /** The snippet's name; null: a new snippet. */
    subject: string | null;
    onclose: () => void;
  }

  let { tab, subject, onclose }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  /** The key of the recording this tab shows (#162), if it does. */
  const recordKey = untrack(() => (isRecorded(subject) ? subject : null));
  /** What a recording made, for a new snippet. */
  const recorded = recordKey === null ? null : recordedOf(recordKey);
  /** The snippet called `name` as the workspace lists it. */
  const listed = (name: string) =>
    (inventory.workspace?.snippets ?? []).find((s) => sameName(s.name, name)) ??
    null;
  /** The snippet as this tab was last shown it; null: a new one. */
  let shown = $state.raw(
    untrack(() =>
      subject === null || recorded !== null
        ? null
        : ($state.snapshot(listed(subject)) as Snippet | null),
    ),
  );
  const original = untrack(() => shown);

  const fields = (snippet: Snippet | null) => ({
    name: snippet?.name ?? "",
    group: snippet?.group ?? "",
    text: snippet?.text ?? "",
  });
  const stepsOf = (snippet: Snippet | null) =>
    snippet?.steps ? JSON.stringify(toSteps(toDraft(snippet.steps))) : "";

  // Edited here; the tab starts from the snippet as it was when opened.
  const draft = $state(fields(original));
  /** A snippet's steps (#23, written here: #162); null: it has a text. */
  let stepsDraft = $state<DraftSteps | null>(
    untrack(() => {
      const steps = recorded?.steps ?? original?.steps;
      return steps ? toDraft(steps) : null;
    }),
  );
  const stepsNow = $derived(stepsDraft ? toSteps(stepsDraft) : null);
  const stepsJson = $derived(stepsNow ? JSON.stringify(stepsNow) : "");
  /** The steps as last saved (or opened). */
  let savedSteps = $state(stepsOf(original));
  /** What the core finds wrong with the steps as written. */
  let problems = $state<StepProblem[]>([]);
  let checks = 0;
  /** What was last saved, to tell whether there is anything to save. */
  let savedAs = $state({ ...draft });
  const previous = $derived(shown?.name ?? null);
  let error = $state<string | null>(null);
  let saving = $state(false);
  let nameInput = $state<HTMLInputElement>();
  let area = $state<HTMLTextAreaElement>();
  let gutter = $state<HTMLElement>();

  const changed = $derived(
    draft.name !== savedAs.name ||
      draft.group !== savedAs.group ||
      draft.text !== savedAs.text ||
      stepsJson !== savedSteps,
  );
  /** The snippet as the editor would save it. */
  const mine = $derived<Snippet>({
    name: draft.name,
    group: draft.group.trim() === "" ? null : draft.group,
    ...(stepsNow ? { text: "", steps: stepsNow } : { text: draft.text }),
  });

  /** Takes note that the file holds `now`. */
  function showed(now: Snippet | null) {
    shown = now;
    savedAs = fields(now);
    savedSteps = stepsOf(now);
    error = null;
  }

  const disk = followOnDisk<Snippet>({
    shown: () => shown,
    listed,
    mine: () => mine,
    edited: () => changed,
    saving: () => saving,
    keep: showed,
    take(now) {
      if (now === null) return onclose();
      showed(now);
      Object.assign(draft, fields(now));
      stepsDraft = now.steps ? toDraft(now.steps) : null;
    },
  });
  /** The snippet on disk while the user is to choose (#521). */
  const other = $derived(changed ? disk.other : null);
  const otherTitle = $derived(
    other === null
      ? null
      : other.now === null
        ? `The snippet ${previous} is no longer on disk, or cannot be read there. Keep yours to save it as a new one, or take theirs to drop it.`
        : `The snippet ${previous ?? other.now.name} changed on disk since it was opened here. Nothing is saved until you choose.`,
  );
  /** How long the steps wait, which `stepsText` leaves out. */
  const waits = ({ steps, timeoutSecs }: SnippetSteps) =>
    [
      `each wait ${timeoutSecs} s`,
      ...steps.flatMap((step, index) =>
        step.timeoutSecs === null
          ? []
          : `step ${index + 1} ${step.timeoutSecs} s`,
      ),
    ].join(", ");
  /** What differs between the two, in words. */
  const otherValues = $derived.by(() => {
    const theirs = other?.now;
    if (!theirs) return [];
    const words = ({ name, group, text, steps }: Snippet) => [
      ["Name", name],
      ["Group", group ?? "none"],
      steps
        ? ["Steps", [waits(steps), stepsText(steps)].join("\n")]
        : ["Text", text],
    ];
    const ours = words(mine);
    return words(theirs).flatMap(([label, value], index) => {
      const [ourLabel, ourValue] = ours[index];
      if (label === ourLabel && value === ourValue) return [];
      return [{ label, mine: ourValue, theirs: value }];
    });
  });

  const missing = $derived(
    recorded === null &&
      (subject !== null && original === null
        ? shown === null
        : !changed && disk.other !== null && disk.other.now === null),
  );
  const lines = $derived(draft.text.split(/\r\n|\n|\r/).length);
  const variables = $derived(
    stepsNow
      ? variablesOf(
          [
            ...stepsNow.steps.map((step) => step.send ?? ""),
            ...stepsNow.answers.map((answer) => answer.send),
          ].join("\n"),
        ).filter(
          // The values the steps keep themselves are not asked for.
          (name) =>
            !stepsNow.steps.some((step) =>
              (step.capture ?? []).some(
                (capture) =>
                  capture.name.trim().toLowerCase() ===
                  name.trim().toLowerCase(),
              ),
            ),
        )
      : variablesOf(draft.text),
  );

  const groups = $derived([
    ...new Set(
      (inventory.workspace?.snippets ?? []).flatMap((s) =>
        s.group === null ? [] : [s.group],
      ),
    ),
  ]);

  // Take the keyboard from whatever had it (the terminal, say), but only as
  // the tab opens: the form comes back when a snippet gone from the disk does.
  let focused = false;
  $effect(() => {
    if (!nameInput || focused) return;
    focused = true;
    nameInput.focus();
  });

  // The core checks the steps as they are written; only the latest answer
  // counts.
  $effect(() => {
    const written = stepsNow;
    if (!written) {
      problems = [];
      return;
    }
    const mine = ++checks;
    checkSteps(written).then(
      (found) => {
        if (mine === checks) problems = found ?? [];
      },
      (failure) => {
        // Not checked is not fine: show it and keep Save off.
        if (mine === checks)
          problems = [
            {
              field: { kind: "steps" },
              message: `the steps could not be checked: ${failure}`,
            },
          ];
      },
    );
  });

  /** Writes plain text as steps, one line each. */
  function useSteps() {
    stepsDraft = fromText(draft.text);
    draft.text = "";
  }

  function syncGutter() {
    if (gutter && area) gutter.scrollTop = area.scrollTop;
  }

  /**
   * Saves the snippet. Resolves to whether it did. A renamed snippet's tab
   * follows its new name unless `follow` is false (the window saves it
   * before closing this very tab, which must not leave another behind).
   */
  async function save(follow = true): Promise<boolean> {
    if (missing) return true;
    if (saving) return false;
    saving = true;
    // What is sent: typing while it saves stays unsaved.
    const sent = { ...draft };
    const snippet = $state.snapshot(mine) as Snippet;
    const sentSteps = stepsNow;
    const sentJson = stepsJson;
    try {
      if (sentSteps) {
        // Asked again, so that what is refused is what the core says now.
        const found = await checkSteps(sentSteps);
        if (found.length > 0) {
          problems = found;
          error = `the steps have ${found.length === 1 ? "a problem" : `${found.length} problems`}: ${found[0].message}`;
          return false;
        }
      }
      const saved = await saveSnippet(workspace, shown, snippet);
      error = null;
      shown = saved;
      savedSteps = sentJson;
      // Saved: the workspace has the steps now.
      if (recordKey !== null) forgetRecorded(recordKey);
      savedAs = sent;
      if (follow && saved.name !== subject && !changed) {
        // The tab follows the snippet's new name.
        openView("snippet", saved.name);
        onclose();
      }
      return true;
    } catch (failure) {
      error = disk.refused(failure);
      return false;
    } finally {
      saving = false;
    }
  }

  // Listed so that closing the tab, quitting, opening another workspace or a layout
  // asks about unsaved changes first.
  $effect(() => {
    registerSnippet(tab, {
      name: draft.name.trim() === "" ? NEW_SNIPPET : draft.name.trim(),
      changed,
      save: () => save(false),
      error: () => otherTitle ?? error,
    });
  });
  onDestroy(() => {
    unregisterSnippet(tab);
    // The tab is gone: so are the recorded steps it was not saved with.
    if (recordKey !== null) forgetRecorded(recordKey);
  });

  function onkeydown(event: KeyboardEvent) {
    if (
      event.key.toLowerCase() === "s" &&
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      !event.altKey
    ) {
      event.preventDefault();
      void save();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="view"
  data-view="snippet"
  data-snippet-editor={previous ?? ""}
  data-unsaved={changed || undefined}
  data-steps-problems={problems.length || undefined}
  {onkeydown}
>
  {#if missing}
    <p class="empty">
      {looksRecorded(subject)
        ? "This recording was closed without being saved, so its steps are gone."
        : "This snippet is no longer in the workspace."}
      <Button size="compact" onclick={onclose}>Close tab</Button>
    </p>
  {:else}
    <form
      data-snippet-form
      data-snippet-editing={previous ?? ""}
      aria-label={previous === null ? "New snippet" : `Edit ${previous}`}
      onsubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <div class="bar">
        <span class="state" aria-live="polite">
          {#if changed}Unsaved changes{:else if previous !== null}Saved{/if}
        </span>
        <Button
          size="compact"
          data-snippet-cancel
          title="Close this tab, dropping unsaved changes"
          onclick={onclose}>{changed ? "Cancel" : "Close"}</Button
        >
        <Button
          size="compact"
          variant="primary"
          type="submit"
          data-snippet-save
          disabled={saving ||
            (!changed && previous !== null) ||
            problems.length > 0}
          title="Write the snippet to the workspace (Ctrl+S)">Save</Button
        >
      </div>
      {#if error}
        <p class="error" role="alert" data-snippet-error>{notSaved(error)}</p>
      {/if}
      {#if otherTitle}
        <ChangedOnDisk
          title={otherTitle}
          changes={[{ id: "snippet", label: null, values: otherValues }]}
          onchoose={(_, keep) => disk.choose(keep)}
        />
      {/if}
      <div class="body">
        <div class="fields">
          <label for="snippet-name">Name</label>
          <input
            id="snippet-name"
            name="snippet-name"
            autocomplete="off"
            bind:this={nameInput}
            bind:value={draft.name}
          />
          <label for="snippet-group">Group</label>
          <input
            id="snippet-group"
            name="snippet-group"
            autocomplete="off"
            placeholder="None"
            list="snippet-groups"
            bind:value={draft.group}
          />
          <datalist id="snippet-groups">
            {#each groups as group (group)}
              <option value={group}></option>
            {/each}
          </datalist>
        </div>
        <div class="split">
          {#if stepsDraft}
            <div class="text" data-snippet-steps-text>
              <span class="label">Steps</span>
              {#if recorded}
                <p class="note recorded" data-snippet-recorded>
                  Recorded from a session: each line typed is a step, waiting
                  for the prompt seen after it. Check the waits (loosen one to
                  the platform's prompt if it names the device), and fill in the
                  answers given as {"{{password}}"} or {"{{secret}}"}: what was
                  typed without echo was never recorded. Nothing is saved until
                  you save.
                </p>
                {#if recorded.notes.length > 0}
                  <ul class="note recorded-notes" data-snippet-recorded-notes>
                    {#each recorded.notes as note, index (index)}
                      <li data-snippet-recorded-note={index}>{note}</li>
                    {/each}
                  </ul>
                {/if}
              {/if}
              <p class="note">
                This snippet runs step by step on the open session, waiting for
                the device. Running it still shows what it will do first, and
                asks first on production.
              </p>
              <StepsEditor bind:draft={stepsDraft} {problems} />
            </div>
          {:else}
            <div class="text">
              <label for="snippet-text">Text</label>
              <div class="editor">
                <div class="gutter" aria-hidden="true" bind:this={gutter}>
                  {#each { length: lines }, index (index)}
                    <div>{index + 1}</div>
                  {/each}
                </div>
                <textarea
                  id="snippet-text"
                  name="snippet-text"
                  wrap="off"
                  spellcheck="false"
                  autocomplete="off"
                  placeholder={"show interface {{interface}}"}
                  bind:this={area}
                  bind:value={draft.text}
                  onscroll={syncGutter}></textarea>
              </div>
              <div>
                <Button
                  size="compact"
                  data-snippet-use-steps
                  title="Send each line in turn, waiting for the device, with questions answered and conditions"
                  onclick={useSteps}>Run as steps instead</Button
                >
              </div>
            </div>
          {/if}
          <aside class="found" data-snippet-found>
            <h3>
              Variables
              <span class="count" data-snippet-variable-count
                >{variables.length}</span
              >
            </h3>
            {#if variables.length === 0}
              <p class="none">None found yet. Write one as {"{{name}}"}.</p>
            {:else}
              <ul>
                {#each variables as name (name.toLowerCase())}
                  <li>
                    <code data-snippet-found-variable={name}>{name}</code>
                  </li>
                {/each}
              </ul>
            {/if}
            <details>
              <summary>How variables work</summary>
              <p>
                Each line is sent as a line of its own. Host fields fill
                variables: <code>{"{{name}}"}</code>,
                <code>{"{{address}}"}</code>, <code>{"{{site}}"}</code>,
                <code>{"{{custom.circuit}}"}</code> and so on. You are asked for
                any other <code>{"{{variable}}"}</code>, and for fields the host
                leaves empty, when the snippet is sent. Names are matched
                ignoring case and the blanks inside the braces. Snippets are
                kept in the workspace (<code>_snippets.yaml</code>).
              </p>
            </details>
          </aside>
        </div>
      </div>
    </form>
  {/if}
</div>

<style>
  .view {
    height: 100%;
    background: var(--bg);
    container-type: inline-size;
  }

  form {
    display: flex;
    flex-direction: column;
    height: 100%;
    font-size: var(--text-sm);
  }

  .bar {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-4);
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }

  .state {
    margin-right: auto;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .error {
    margin: 0;
    padding: var(--space-2) var(--space-4);
    color: var(--danger);
    border-bottom: 1px solid var(--border);
    background: var(--surface);
    overflow-wrap: anywhere;
  }

  .body {
    flex: 1;
    min-height: 0;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-4);
  }

  .fields {
    display: grid;
    grid-template-columns: 6rem minmax(0, 24rem);
    justify-content: start;
    align-items: center;
    gap: var(--space-1-5) var(--space-3);
  }

  label {
    color: var(--muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }

  .split {
    flex: 1;
    min-height: 20rem;
    display: flex;
    gap: var(--space-4);
    align-items: stretch;
  }

  /* No min-width: 0: the text keeps its 82 columns and the tab scrolls. */
  .text {
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .text .label {
    color: var(--muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }

  .note {
    margin: 0;
    max-width: 60ch;
    font-size: var(--text-sm);
  }

  .editor {
    flex: 1;
    min-height: 16rem;
    display: flex;
    background: var(--input);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
  }

  .editor:focus-within {
    border-color: var(--accent);
  }

  .gutter,
  textarea {
    margin: 0;
    padding: var(--space-2) 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .gutter {
    flex: none;
    min-width: 4ch;
    padding-right: var(--space-2);
    padding-left: var(--space-2);
    overflow: hidden;
    text-align: right;
    color: var(--muted);
    background: var(--surface);
    border-right: 1px solid var(--border);
    /* The gap to the text sits outside the textarea, so it stays when the
       text scrolls sideways (padding inside would scroll away with it). */
    margin-right: var(--space-3);
    user-select: none;
    font-variant-numeric: tabular-nums;
  }

  textarea {
    flex: 1;
    min-width: 82ch;
    padding-left: 0;
    padding-right: var(--space-2);
    border: 0;
    border-radius: 0;
    background: none;
    resize: none;
    white-space: pre;
    overflow: auto;
    outline: none;
  }

  .found {
    flex: 0 0 16rem;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .count {
    margin-left: var(--space-1);
    color: var(--muted);
    font-weight: normal;
    font-size: var(--text-xs);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }

  li code {
    overflow-wrap: anywhere;
  }

  .none,
  details p {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  summary {
    cursor: pointer;
    color: var(--text);
    font-size: var(--text-xs);
    margin-bottom: var(--space-1);
  }

  .empty {
    padding: var(--space-6) var(--space-4);
    color: var(--muted);
    line-height: 1.5;
  }

  /* Narrow tabs: the variables go below the text. */
  @container (max-width: 70rem) {
    .split {
      flex-direction: column;
    }

    .found {
      flex: none;
    }
  }
</style>
