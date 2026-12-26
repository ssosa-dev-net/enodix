<script lang="ts">
  // Below the config git store's folder in Preferences: when it lies inside
  // another git repository, what follows from that, and the question whether
  // it is meant. Nothing is committed there until the user says so.
  import { approvalChanges, approvalsChanged } from "./approvals.svelte";
  import {
    approveOuterRepository,
    outerRepository,
    type OuterRepository,
  } from "./gitStore";

  let {
    folder,
    masked,
    shown = true,
  }: {
    folder: string;
    /** Secrets are masked in what is committed. */
    masked: boolean;
    /** The view is on screen (a hidden tab stays mounted). */
    shown?: boolean;
  } = $props();

  let outer = $state<OuterRepository | null>(null);
  let failed = $state<string | null>(null);
  let busy = $state(false);

  let latest = 0;
  async function look(folder: string) {
    const mine = ++latest;
    let found: OuterRepository | null = null;
    try {
      if (folder !== "") found = await outerRepository(folder);
    } catch {
      // No repository at all: the backup's result says why.
    }
    if (mine === latest) outer = found;
  }

  // Of another folder, neither the note nor its error is left standing.
  $effect(() => {
    void folder;
    outer = null;
    failed = null;
  });
  // Again when an approval is given or taken back.
  $effect(() => {
    void approvalChanges.count;
    if (shown) void look(folder);
  });

  async function allow(asked: OuterRepository) {
    busy = true;
    failed = null;
    try {
      await approveOuterRepository(asked);
    } catch (error) {
      // Not under another folder, chosen meanwhile.
      if (outer?.folder === asked.folder) failed = String(error);
    }
    busy = false;
    approvalsChanged();
  }
</script>

{#if outer?.approved}
  <p class="hint" data-outer-repository="approved">
    Backups are committed into the git repository
    <code>{outer.repository}</code>, as you allowed. Take that back under
    Approvals on this computer.
  </p>
{:else if outer}
  {@const asked = outer}
  <div class="question" role="alert" data-outer-repository="asking">
    <p>
      {#if asked.repository === asked.folder}
        This folder is now a submodule: a git repository of its own, not the one
        you allowed. Whoever changed the repository around it chose where it is
        pushed.
      {:else}
        This folder is inside another git repository,
        <code>{asked.repository}</code>.
      {/if}
      Nothing is committed there until you allow it. If you do:
    </p>
    <ul>
      <li>
        Every backup adds a commit to that repository, on the branch you are
        working on, and runs its hooks.
      </li>
      <li>
        The device configurations go wherever that repository is pushed, and
        stay in its history. {masked
          ? "Known secrets are masked, but one can be missed."
          : "Their secrets are readable, because masking is off."}
      </li>
    </ul>
    <p>
      A file that already has a host's name in this folder, such as
      <code>Site/r1.cfg</code>, is replaced. Your other files are left alone. To
      keep the backups apart, choose another folder.
    </p>
    <button
      type="button"
      data-outer-repository-allow
      disabled={busy}
      onclick={() => void allow(asked)}>Allow commits there</button
    >
  </div>
{/if}
{#if failed}
  <p class="problem" role="alert" data-outer-repository-error>{failed}</p>
{/if}

<style>
  .question {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding: var(--space-2);
    border: 1px solid var(--warning);
    border-radius: var(--radius-sm);
  }

  p,
  ul {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  ul {
    padding-left: var(--space-4);
  }

  code {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--danger);
  }
</style>
