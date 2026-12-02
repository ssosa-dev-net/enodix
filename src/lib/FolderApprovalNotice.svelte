<script lang="ts">
  // A workspace identifier seen at a new folder (#93): the profiles stored
  // under it were approved at another folder on this computer (a copy, or
  // another workspace declaring the same identifier). Until the user says
  // yes, its hosts ask for the login as if no profile were stored. A card in
  // the corner that never takes focus and never blocks the window.
  import {
    approveFolder,
    folderAccess,
    type FolderAccess,
  } from "./credentials";
  import { visible } from "./visible";

  let {
    root,
    revision,
    onapproved,
  }: {
    /** The open workspace's folder; null: none is open. */
    root: string | null;
    /** Its revision: a reload may have changed its identifier. */
    revision: number | null;
    /** The folder may use the stored profiles now. */
    onapproved: () => void;
  } = $props();

  let access = $state<FolderAccess | null>(null);
  /** The folder and identifier the user said "not now" to. */
  let dismissed = $state<string | null>(null);
  let message = $state("");

  $effect(() => {
    void revision;
    if (root === null) {
      access = null;
      return;
    }
    folderAccess().then(
      (found) => (access = found),
      () => (access = null),
    );
  });

  const asked = $derived(
    access?.kind === "unapproved" && dismissed !== `${root}\n${access.id}`
      ? access
      : null,
  );

  async function approve() {
    try {
      await approveFolder();
      access = { kind: "approved" };
      message = "";
      onapproved();
    } catch (error) {
      message = String(error);
    }
  }
</script>

{#if asked}
  <aside class="notice" aria-live="polite" data-folder-approval>
    <p class="title">Use the stored credential profiles in this folder?</p>
    {#if asked.approved.length === 0}
      <p class="detail" data-folder-approval-unreadable>
        The file that keeps which folders may use the credential profiles of
        <code>{visible(asked.id)}</code> (login-places.json in the app's data folder)
        cannot be read, so no folder is taken as approved. Until it is mended or removed,
        this workspace's hosts ask for the login as if no profile were stored.
      </p>
    {:else}
      <p class="detail">
        This workspace declares the identifier
        <code>{visible(asked.id)}</code>, whose credential profiles on this
        computer were approved for
        <span data-folder-approval-folders
          >{asked.approved.map((folder) => visible(folder)).join(", ")}</span
        >. It may be a copy of that workspace, or another one using its
        identifier to reach its stored passwords. Until you say yes, its hosts
        ask for the login as if no profile were stored.
      </p>
    {/if}
    {#if message}<p class="detail" data-folder-approval-message>
        {message}
      </p>{/if}
    <div class="actions">
      <button
        type="button"
        data-folder-approval-action="dismiss"
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (dismissed = `${root}\n${asked.id}`)}>Not now</button
      >
      <button
        type="button"
        data-folder-approval-action="approve"
        onmousedown={(event) => event.preventDefault()}
        onclick={approve}>Use them here</button
      >
    </div>
  </aside>
{/if}

<style>
  .notice {
    /* In the bottom notices (BottomNotices.svelte), which place it. */
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-3) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font-weight: var(--weight-semibold);
  }

  .detail {
    color: var(--muted);
  }

  code {
    font-family: var(--font-mono);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1-5);
  }
</style>
