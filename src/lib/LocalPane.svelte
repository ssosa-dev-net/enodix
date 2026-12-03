<script lang="ts">
  // The local pane of the Files tab (#167): a folder of this computer beside
  // the device's. It lists, browses and selects; it moves nothing itself.
  // Upload sends the files ticked here to the device's folder, and the
  // tab's Download puts the device's selection into the folder shown here,
  // both through the tab's own transfers and their questions (files of the
  // same name are asked about, a production host asks first).
  import { onMount } from "svelte";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import Download from "@lucide/svelte/icons/download";
  import FileIcon from "@lucide/svelte/icons/file";
  import Folder from "@lucide/svelte/icons/folder";
  import RefreshCw from "@lucide/svelte/icons/refresh-cw";
  import Upload from "@lucide/svelte/icons/upload";
  import {
    listLocal,
    localRoots,
    sizeText,
    timeText,
    type LocalListing,
  } from "./files";

  interface Props {
    /** The folder shown; the tab downloads into it. */
    folder?: string | null;
    /** The tab can transfer (connected). */
    connected: boolean;
    /** The device's name and folder, for the buttons' words. */
    deviceName: string;
    deviceFolder: string | null;
    /** How many files are ticked on the device. */
    downloadCount: number;
    /** Changes when the folder should be listed again (a transfer ended). */
    refresh?: number;
    onupload: (paths: string[]) => void;
    ondownload: () => void;
  }

  let {
    folder = $bindable(null),
    connected,
    deviceName,
    deviceFolder,
    downloadCount,
    refresh = 0,
    onupload,
    ondownload,
  }: Props = $props();

  let listing = $state<LocalListing | null>(null);
  let roots = $state<string[]>([]);
  let path = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** The last listing failed: the box shows a path the folder is not. */
  let failed = $state(false);
  /** The files ticked, by path. */
  let selected = $state<string[]>([]);
  /** Counts listings asked, so a late answer to an older one is dropped. */
  let asked = 0;

  onMount(() => {
    void go("");
    void localRoots()
      .then((found) => (roots = found ?? []))
      .catch(() => {});
  });

  let seen: number | null = null;
  $effect(() => {
    const now = refresh;
    const first = seen === null;
    const same = now === seen;
    seen = now;
    // The first run is the mount's, which lists by itself.
    if (first || same) return;
    void go("", true);
  });

  /** Lists `to` (typed, or a whole path), from the folder shown; "" lists it
   * again. Ticks stay only when it is the same folder. */
  async function go(to: string, again = false) {
    const mine = ++asked;
    busy = true;
    try {
      const next = await listLocal(listing?.folder ?? null, to);
      if (mine !== asked) return;
      error = null;
      failed = false;
      const kept = listing?.folder === next.folder;
      listing = next;
      folder = next.folder;
      path = next.folder;
      const here = new Set(next.entries.map((entry) => entry.path));
      selected = kept || again ? selected.filter((p) => here.has(p)) : [];
    } catch (reason) {
      if (mine === asked) {
        error = String(reason);
        failed = true;
      }
    } finally {
      if (mine === asked) busy = false;
    }
  }

  function toggle(file: string) {
    selected = selected.includes(file)
      ? selected.filter((each) => each !== file)
      : [...selected, file];
  }

  const files = $derived(
    (listing?.entries ?? []).filter((entry) => entry.kind === "file"),
  );
</script>

<section
  class="local"
  aria-label="This computer"
  data-local-pane
  data-local-folder={listing?.folder}
>
  <form
    class="bar"
    onsubmit={(event) => {
      event.preventDefault();
      void go(path);
    }}
  >
    <button
      type="button"
      class="icon"
      data-local-action="up"
      title="Up to the folder above"
      disabled={busy || !listing?.parent}
      onclick={() => listing?.parent && go(listing.parent)}
      ><ArrowUp size={15} aria-hidden="true" /><span class="visually-hidden"
        >Up</span
      ></button
    >
    {#if roots.length > 1}
      <select
        aria-label="Drive"
        data-local-root
        value=""
        onchange={(event) => {
          const root = event.currentTarget.value;
          event.currentTarget.value = "";
          if (root) void go(root);
        }}
      >
        <option value="">Drive…</option>
        {#each roots as root (root)}
          <option value={root}>{root}</option>
        {/each}
      </select>
    {/if}
    <input
      name="local-path"
      aria-label="Local path"
      data-local-path
      bind:value={path}
      autocomplete="off"
      spellcheck="false"
    />
    <button
      type="button"
      class="icon"
      data-local-action="refresh"
      title="List this folder again"
      disabled={busy}
      onclick={() => go("")}
      ><RefreshCw size={15} aria-hidden="true" /><span class="visually-hidden"
        >Refresh</span
      ></button
    >
  </form>
  <div class="actions">
    <button
      type="button"
      class="text"
      data-local-action="upload"
      title={selected.length > 0
        ? `Upload the selected files to ${deviceFolder ?? "the device"} on ${deviceName}`
        : "Select files to upload"}
      disabled={!connected || selected.length === 0 || !deviceFolder}
      onclick={() => onupload([...selected])}
      ><Upload size={15} aria-hidden="true" />Upload{selected.length > 1
        ? ` (${selected.length})`
        : ""}</button
    >
    <button
      type="button"
      class="text"
      data-local-action="download"
      title={downloadCount > 0
        ? "Download the files selected on the device into this folder"
        : "Select files on the device to download here"}
      disabled={!connected || downloadCount === 0 || !listing || failed}
      onclick={ondownload}
      ><Download size={15} aria-hidden="true" />Download here{downloadCount > 1
        ? ` (${downloadCount})`
        : ""}</button
    >
  </div>
  {#if error}
    <p class="error" role="alert" data-local-error>{error}</p>
  {/if}
  <div class="table">
    <table>
      <thead>
        <tr>
          <th scope="col" class="select"
            ><span class="visually-hidden">Selected</span></th
          >
          <th scope="col">Name</th>
          <th scope="col" class="number">Size</th>
          <th scope="col">Modified</th>
        </tr>
      </thead>
      <tbody>
        {#each listing?.entries ?? [] as entry (entry.path)}
          <tr
            data-local-entry={entry.name}
            data-kind={entry.kind}
            data-selected={selected.includes(entry.path) || undefined}
          >
            <td class="select">
              {#if entry.kind === "file"}
                <input
                  type="checkbox"
                  data-local-select={entry.name}
                  aria-label="Select {entry.name}"
                  checked={selected.includes(entry.path)}
                  onchange={() => toggle(entry.path)}
                />
              {/if}
            </td>
            <td class="name">
              {#if entry.kind === "folder"}
                <button
                  class="link"
                  data-local-open={entry.name}
                  title="Open this folder"
                  disabled={busy}
                  onclick={() => go(entry.path)}
                  ><Folder size={14} aria-hidden="true" />{entry.name}</button
                >
              {:else}
                <span class="plain"
                  ><FileIcon size={14} aria-hidden="true" />{entry.name}</span
                >
              {/if}
            </td>
            <td class="number"
              >{entry.kind === "file" ? sizeText(entry.size) : ""}</td
            >
            <td>{timeText(entry.modified)}</td>
          </tr>
        {:else}
          <tr
            ><td colspan="4" class="muted" data-local-empty
              >{listing ? "This folder is empty." : ""}</td
            ></tr
          >
        {/each}
      </tbody>
    </table>
  </div>
  {#if listing && listing.unnamed > 0}
    <p class="note" data-local-unnamed>
      {listing.unnamed} with names that are not text are not shown.
    </p>
  {/if}
  {#if listing && (listing.unreadable > 0 || listing.cut > 0)}
    <p class="note" data-local-cut>
      {#if listing.cut > 0}Only the first {listing.entries.length} entries are shown;
        {listing.cut} more are not.{/if}
      {#if listing.unreadable > 0}{listing.unreadable} could not be read.{/if}
    </p>
  {/if}
  {#if connected && files.length > 0 && selected.length === 0}
    <p class="note">Tick files to upload them to the device's folder.</p>
  {/if}
</section>

<style>
  .local {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .bar,
  .actions {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
  }

  .bar input {
    flex: 1;
    min-width: 6rem;
    font-family: var(--font-mono);
  }

  button.icon {
    display: inline-grid;
    place-items: center;
    width: var(--control-height);
    height: var(--control-height);
    padding: 0;
  }

  button.text {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    padding: 0 var(--space-2);
    white-space: nowrap;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .note {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .table {
    flex: 1;
    min-height: 0;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th {
    position: sticky;
    top: 0;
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

  th.select,
  td.select {
    width: 1.5rem;
    padding-right: 0;
  }

  tr[data-selected] td {
    background: var(--surface);
  }

  .number {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }

  .muted {
    color: var(--muted);
  }

  td.name {
    width: 100%;
    max-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .name button.link,
  .name .plain {
    display: inline-flex;
    gap: var(--space-1);
    align-items: center;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  button.link {
    min-height: 0;
    padding: 0;
    color: var(--accent);
    background: none;
    border: none;
    text-align: left;
  }
</style>
