<script lang="ts">
  // A text file on the device, edited in the Files tab (#167). It opens
  // through the core (refused, with the reason, when the file is binary or
  // over the limit) and is written back through the core's transfer
  // engine: under a temporary name and a rename where the device can,
  // directly where it cannot (said, and asked first where there is a
  // choice). Save asks before overwriting a file that changed on the device
  // since it was opened, or that the device would not give back to compare,
  // and, on a production host, before every write.
  // Close asks before dropping unsaved changes. Cancel has the focus in
  // each question.
  import { onMount, tick } from "svelte";
  import {
    formatText,
    openForEdit,
    saveEdit,
    sizeText,
    type EditOpened,
    type FileVersion,
    type SaveOptions,
  } from "./files";
  import { focusUncovered } from "./overWindow";

  interface Props {
    /** The Files tab's browser; null while it reconnects (the text stays,
     * Save says the connection is not open). */
    browser: number | null;
    /** The file's path on the device. */
    path: string;
    /** The host's name, for the questions. */
    host: string;
    production?: boolean;
    /** Whether there are unsaved changes (for the tab to ask on close). */
    ondirty?: (dirty: boolean) => void;
    onclose: () => void;
  }

  let {
    browser,
    path,
    host,
    production = false,
    ondirty,
    onclose,
  }: Props = $props();

  const NOT_CONNECTED =
    "The connection to the device is not open: wait for it to reconnect, then save.";

  let opened = $state<EditOpened | null>(null);
  /** Why it did not open. */
  let refused = $state<string | null>(null);
  /** The text as saved last (or as opened). */
  let saved = $state("");
  let text = $state("");
  let version = $state<FileVersion | null>(null);
  let saving = $state(false);
  let error = $state<string | null>(null);
  /** What the last save said about how it wrote, when worth saying. */
  let note = $state<string | null>(null);
  let question = $state<
    | { kind: "production" }
    // `agreed` is what this save was told already: each answer adds to it
    // (#525), so neither question comes back for want of the other.
    | { kind: "changed"; reason: string; agreed: SaveOptions }
    | { kind: "unread"; reason: string; agreed: SaveOptions }
    | { kind: "direct"; reason: string; agreed: SaveOptions }
    | { kind: "discard" }
    | null
  >(null);
  /** Whether a save went through since it opened. */
  let wrote = $state(false);
  let cancelButton = $state<HTMLButtonElement>();
  let area = $state<HTMLTextAreaElement>();

  const dirty = $derived(opened !== null && text !== saved);
  $effect(() => {
    ondirty?.(dirty);
  });

  onMount(() => {
    let gone = false;
    if (browser === null) {
      refused = NOT_CONNECTED;
      return;
    }
    openForEdit(browser, path).then(
      (file) => {
        if (gone) return;
        opened = file;
        saved = file.text;
        text = file.text;
        version = file.version;
        void tick().then(() => focusUncovered(area));
      },
      (reason) => {
        if (!gone) refused = String(reason);
      },
    );
    return () => {
      gone = true;
      ondirty?.(false);
    };
  });

  /** Asks `kind`, with Cancel focused. */
  async function ask(next: NonNullable<typeof question>) {
    question = next;
    await tick();
    focusUncovered(cancelButton);
  }

  function save() {
    if (!opened || saving || !dirty) return;
    if (production) void ask({ kind: "production" });
    else void write({ overwrite: false, direct: false });
  }

  async function write(options: SaveOptions) {
    if (!opened || !version) return;
    const file = opened;
    question = null;
    error = null;
    if (browser === null) {
      error = NOT_CONNECTED;
      return;
    }
    saving = true;
    const sent = text;
    try {
      const outcome = await saveEdit(
        browser,
        path,
        sent,
        file.format,
        version,
        options,
      );
      if (outcome.kind === "saved") {
        saved = sent;
        version = outcome.version;
        note = outcome.note;
        wrote = true;
      } else if (outcome.kind === "changed" || outcome.kind === "unread") {
        await ask({
          kind: outcome.kind,
          reason: outcome.reason,
          agreed: options,
        });
      } else {
        await ask({
          kind: "direct",
          reason: outcome.reason,
          agreed: options,
        });
      }
    } catch (reason) {
      error = String(reason);
    } finally {
      saving = false;
    }
  }

  function close() {
    if (dirty) void ask({ kind: "discard" });
    else onclose();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && question) {
      event.preventDefault();
      event.stopPropagation();
      question = null;
      void tick().then(() => area?.focus());
    } else if (
      event.key.toLowerCase() === "s" &&
      (event.ctrlKey || event.metaKey) &&
      opened
    ) {
      event.preventDefault();
      save();
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  class="editor"
  aria-label="Edit {path}"
  data-files-editor={refused ? "refused" : opened ? "open" : "loading"}
  data-files-editor-path={path}
  data-files-editor-dirty={dirty || undefined}
  {onkeydown}
>
  <header>
    <h3>{opened?.name ?? path}</h3>
    <span class="path" title={path}>{path}</span>
    <span class="actions">
      <button
        type="button"
        data-files-editor-action="save"
        title="Write the file back to the device (Ctrl+S)"
        disabled={!dirty || saving}
        onclick={save}>{saving ? "Saving…" : "Save"}</button
      >
      <button
        type="button"
        data-files-editor-action="close"
        disabled={saving}
        onclick={close}>Close</button
      >
    </span>
  </header>

  {#if refused}
    <p class="error" role="alert" data-files-editor-refused>{refused}</p>
  {:else if !opened}
    <p class="muted" role="status" data-files-editor-loading>Opening…</p>
  {:else}
    {#if opened.notice}
      <p class="muted" data-files-editor-notice>{opened.notice}</p>
    {/if}
    <textarea
      bind:this={area}
      bind:value={text}
      data-files-editor-text
      aria-label="Contents of {opened.name}"
      spellcheck="false"
      autocomplete="off"
      autocapitalize="off"
      wrap="off"
      readonly={saving}></textarea>
    <p class="status" role="status" data-files-editor-status>
      <span data-files-editor-format>{formatText(opened.format)}</span>
      <span>{sizeText(version?.size ?? opened.version.size)}</span>
      <span data-files-editor-state>
        {#if saving}Saving…{:else if dirty}Unsaved changes{:else if wrote}Saved{:else}No
          changes{/if}
      </span>
    </p>
    {#if note}
      <p class="muted" data-files-editor-note>{note}</p>
    {/if}
  {/if}
  {#if error}
    <p class="error" role="alert" data-files-editor-error>{error}</p>
  {/if}

  {#if question}
    <div
      class="question"
      role="alertdialog"
      aria-labelledby="files-editor-question"
      data-files-editor-question={question.kind}
      data-environment={question.kind === "production"
        ? "production"
        : undefined}
    >
      {#if question.kind === "production"}
        <h4 id="files-editor-question">Write {opened?.name} on {host}?</h4>
        <p>{host} is a production host.</p>
      {:else if question.kind === "changed"}
        <h4 id="files-editor-question">
          {opened?.name} changed on the device
        </h4>
        <p>
          Since you opened it, {question.reason}. Saving replaces what is there
          now with your text; nothing was written yet.
        </p>
      {:else if question.kind === "unread"}
        <h4 id="files-editor-question">
          Overwrite {opened?.name} without checking it?
        </h4>
        <p>
          The device refused to give the file back, so whether it changed or is
          gone is not known: {question.reason}
        </p>
        <p>
          Saving replaces whatever is there now with your text; nothing was
          written yet.
        </p>
      {:else if question.kind === "direct"}
        <h4 id="files-editor-question">Write {opened?.name} directly?</h4>
        <p>{question.reason}</p>
        <p>
          Saving would write the file in place: a failure part-way leaves it
          partly written.
        </p>
      {:else}
        <h4 id="files-editor-question">Discard your changes?</h4>
        <p>
          {opened?.name} has changes that are not saved. Closing the editor drops
          them.
        </p>
      {/if}
      <div class="actions">
        <button
          type="button"
          data-files-editor-confirm="cancel"
          bind:this={cancelButton}
          onclick={() => {
            question = null;
            void tick().then(() => area?.focus());
          }}>Cancel</button
        >
        {#if question.kind === "production"}
          <button
            type="button"
            class="danger"
            data-files-editor-confirm="confirm"
            onclick={() => void write({ overwrite: false, direct: false })}
            >Save</button
          >
        {:else if question.kind === "changed" || question.kind === "unread"}
          {@const agreed = question.agreed}
          <button
            type="button"
            class="danger"
            data-files-editor-confirm="confirm"
            onclick={() => void write({ ...agreed, overwrite: true })}
            >Overwrite</button
          >
        {:else if question.kind === "direct"}
          {@const agreed = question.agreed}
          <button
            type="button"
            class="danger"
            data-files-editor-confirm="confirm"
            onclick={() => void write({ ...agreed, direct: true })}
            >Write directly</button
          >
        {:else}
          <button
            type="button"
            class="danger"
            data-files-editor-confirm="confirm"
            onclick={() => {
              question = null;
              onclose();
            }}>Discard</button
          >
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .editor {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: baseline;
  }

  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  h4 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .path {
    flex: 1;
    min-width: 0;
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .actions {
    display: flex;
    gap: var(--space-2);
    margin-left: auto;
  }

  textarea {
    flex: 1;
    min-height: 8rem;
    box-sizing: border-box;
    resize: none;
    padding: var(--space-2);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    line-height: 1.5;
    tab-size: 4;
    color: var(--text);
    background: var(--input);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
  }

  .status {
    display: flex;
    gap: var(--space-3);
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .muted {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .question {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-small);
  }

  .question[data-environment="production"] {
    border-color: var(--env-production);
  }

  .question p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .question .actions {
    justify-content: flex-end;
    margin-left: 0;
  }
</style>
