<script lang="ts">
  // The files of a device with no SFTP whose folders the app reads from its
  // `dir` (#689, IOS and IOS-XE): asked for by the user, one login each time.
  // Read-only: a file is fetched from its row, nothing is changed. An answer
  // the core does not understand whole is shown as the device wrote it.
  import { timeOfDay } from "./when";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import Download from "@lucide/svelte/icons/download";
  import FileIcon from "@lucide/svelte/icons/file";
  import Folder from "@lucide/svelte/icons/folder";
  import Link from "@lucide/svelte/icons/link";
  import FreeSpace from "./FreeSpace.svelte";
  import { joinPath, listByCommand, sizeText, type Dir } from "./files";

  interface Props {
    /** The browser asked; its answers count only while it is the tab's. */
    browser: number | null;
    /** The folder listed, or to list: typed over by the user. */
    path: string;
    /** What the device answered last, kept by the tab. */
    dir: Dir | null;
    /** Fetches the file at `path` on the device. */
    onfetch: (path: string) => void;
  }

  let {
    browser,
    path = $bindable(),
    dir = $bindable(),
    onfetch,
  }: Props = $props();

  let busy = $state(false);
  let error = $state<string | null>(null);

  const listing = $derived(dir?.answer.kind === "listed" ? dir.answer : null);
  const unread = $derived(dir?.answer.kind === "unread" ? dir.answer : null);

  async function list(folder: string) {
    const id = browser;
    const wanted = folder.trim();
    if (id === null || busy || !wanted) return;
    busy = true;
    error = null;
    try {
      const answer = await listByCommand(id, wanted);
      if (browser !== id) return;
      dir = { answer, at: new Date() };
      path = answer.kind === "listed" ? answer.listing.folder : wanted;
    } catch (reason) {
      if (browser === id) error = String(reason);
    } finally {
      busy = false;
    }
  }
</script>

<form
  data-files-dir={busy ? "busy" : (dir?.answer.kind ?? "none")}
  onsubmit={(event) => {
    event.preventDefault();
    void list(path);
  }}
>
  <h3>Files on the device</h3>
  <label>
    Folder
    <span class="row">
      {#if listing}
        <button
          type="button"
          class="icon"
          data-files-dir-action="up"
          title="Up to the folder above"
          disabled={busy || !listing.listing.parent}
          onclick={() =>
            listing?.listing.parent && void list(listing.listing.parent)}
          ><ArrowUp size={15} aria-hidden="true" /><span class="visually-hidden"
            >Up</span
          ></button
        >
      {/if}
      <input
        name="files-dir-path"
        readonly={busy}
        bind:value={path}
        autocomplete="off"
        spellcheck="false"
        placeholder="flash:"
      />
      <button
        type="submit"
        data-files-dir-action="list"
        disabled={busy || browser === null || !path.trim()}
        >{busy ? "Listing…" : "List files"}</button
      >
    </span>
  </label>
  <p class="note">
    Logs in once more and runs <code>dir</code> on the device. Nothing is changed
    there.
  </p>
  {#if error}
    <p class="error" role="alert" data-files-dir-error>{error}</p>
  {/if}
  {#if dir && (listing || unread)}
    <p class="note" data-files-dir-at>
      As it was at {timeOfDay(dir.at)}
    </p>
  {/if}
  {#if listing}
    {#if listing.listing.space}
      <FreeSpace space={listing.listing.space} />
    {/if}
    <div class="table" data-files-dir-folder={listing.listing.folder}>
      <table>
        <thead>
          <tr>
            <th scope="col">Name</th>
            <th scope="col" class="number">Size</th>
            <th scope="col">Modified</th>
            <th scope="col"><span class="visually-hidden">Actions</span></th>
          </tr>
        </thead>
        <tbody>
          {#each listing.listing.entries as entry (entry.name)}
            {@const where = joinPath(listing.listing.folder, entry.name)}
            <tr data-files-dir-entry={entry.name} data-kind={entry.kind}>
              <td class="name">
                {#if entry.kind === "folder"}
                  <button
                    type="button"
                    class="link"
                    title="List this folder"
                    data-files-dir-open={entry.name}
                    disabled={busy}
                    onclick={() => void list(where)}
                    ><Folder size={14} aria-hidden="true" />{entry.name}</button
                  >
                {:else}
                  <span class="plain" title={entry.name}>
                    {#if entry.kind === "link"}
                      <Link size={14} aria-hidden="true" />
                    {:else}
                      <FileIcon size={14} aria-hidden="true" />
                    {/if}{entry.name}</span
                  >
                {/if}
              </td>
              <td class="number"
                >{entry.kind === "folder" ? "" : sizeText(entry.size)}</td
              >
              <td title="By the device's own clock">{entry.modified ?? ""}</td>
              <td class="actions">
                {#if entry.kind === "file"}
                  <button
                    type="button"
                    data-files-dir-action="fetch"
                    title="Fetch this file into the local folder below"
                    aria-label="Fetch {entry.name}"
                    onclick={() => onfetch(where)}
                    ><Download size={12} aria-hidden="true" />Fetch</button
                  >
                {/if}
              </td>
            </tr>
          {:else}
            <tr
              ><td colspan="4" class="muted" data-files-dir-empty
                >This folder is empty.</td
              ></tr
            >
          {/each}
        </tbody>
      </table>
    </div>
  {:else if unread}
    <p class="note" data-files-dir-unread>
      The app could not read this answer with certainty ({unread.reason}), so
      here it is as the device wrote it. To fetch a file, type its path below.
    </p>
    <pre data-files-dir-text>{unread.text}</pre>
  {/if}
</form>

<style>
  form {
    display: grid;
    /* A long name is cut in its cell, not the form widened. */
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  h3,
  p {
    margin: 0;
  }

  h3 {
    font-size: var(--text-sm);
  }

  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .row {
    display: flex;
    gap: var(--space-1-5);
  }

  .row input {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono);
  }

  .note,
  .muted {
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .error {
    font-size: var(--text-sm);
    color: var(--danger);
  }

  .table,
  pre {
    max-height: 24rem;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .table {
    /* Its sticky header stays under the forms over the tab. */
    isolation: isolate;
  }

  pre {
    margin: 0;
    padding: var(--space-2);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th {
    position: sticky;
    top: 0;
    z-index: 1;
    text-align: left;
    font-weight: var(--weight-semibold);
    color: var(--muted);
    background: var(--surface);
  }

  th,
  td {
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }

  .number {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }

  td.name {
    width: 100%;
    min-width: 8rem;
    max-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .link,
  .plain {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .link {
    min-height: 0;
    padding: 0;
    color: var(--accent);
    background: none;
    border: none;
    text-align: left;
  }

  td.actions button {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }
</style>
