<script lang="ts">
  // The Preferences view's list of every approval kept on this computer
  // (#211), whichever file it is in: what each covers and when it was
  // given, taking one back, and taking all back once confirmed. The core
  // writes out the hidden characters of what a workspace wrote.
  import {
    approvalChanges,
    approvalsChanged,
    listApprovals,
    takeAllBack,
    takeBack,
    type ApprovalFileError,
    type ApprovalList,
    type KeptApproval,
    type NotTakenBack,
  } from "./approvals.svelte";
  import { inventory } from "./inventory.svelte";

  /** `shown`: the view is on screen (a hidden tab stays mounted);
   * `active`: its pane is the one in use. */
  let { shown = true, active = shown }: { shown?: boolean; active?: boolean } =
    $props();

  let list = $state<ApprovalList | null>(null);
  /** Why the list could not be read at all. */
  let failed = $state<string | null>(null);
  /** What the last taking back did, or why it did not. */
  let said = $state<{ text: string; problem: boolean } | null>(null);
  /** The files taking all back could not change. */
  let notDone = $state<ApprovalFileError[]>([]);
  let busy = $state(false);

  let latest = 0;
  async function reload() {
    const mine = ++latest;
    try {
      const answer = await listApprovals();
      if (mine !== latest) return;
      list = answer;
      failed = null;
    } catch (error) {
      if (mine === latest) failed = String(error);
    }
  }

  // Again when the open workspace changes (it names them), when an
  // approval is given or taken back in this window, and when the view is
  // shown or its pane is used: a question answered in a terminal keeps one
  // too. Another window's shows when this one gets the focus.
  $effect(() => {
    void inventory.workspace?.root;
    void approvalChanges.count;
    void active;
    if (shown) void reload();
  });

  const count = $derived(list?.approvals.length ?? 0);

  function when(given: string | null): string {
    if (given === null) return "date not recorded";
    const date = new Date(given);
    return Number.isNaN(date.getTime())
      ? "date not recorded"
      : `given ${date.toLocaleString()}`;
  }

  async function take(approval: KeptApproval) {
    busy = true;
    notDone = [];
    const name = `${approval.title} ${approval.covers[0]?.value ?? ""}`;
    try {
      await takeBack(approval);
      said = { text: `Taken back: ${name.trim()}.`, problem: false };
    } catch (error) {
      const why = error as NotTakenBack;
      said = why?.gone
        ? {
            text: "That approval was no longer kept as it was shown. The list below is as it is now.",
            problem: true,
          }
        : { text: why?.message ?? String(error), problem: true };
    }
    busy = false;
    approvalsChanged();
  }

  function askForAll() {
    inventory.dialog = {
      title: "Take back every approval?",
      message:
        `${count === 1 ? "The 1 approval" : `All ${count} approvals`} kept on this computer, for every workspace. ` +
        "Whatever needs one asks again, and is refused where nobody can answer (a scheduled job, a script). " +
        "Sessions already open keep their forwards, the forwarded agent, X11 forwarding, their proxy command, anti-idle text and log folder until they end.",
      fields: [],
      confirm: "Take all back",
      danger: true,
      onconfirm: async () => {
        try {
          const taken = await takeAllBack();
          notDone = taken.failed;
          said = {
            text: `${taken.taken === 1 ? "1 approval" : `${taken.taken} approvals`} taken back.`,
            problem: false,
          };
        } catch (error) {
          return String(error);
        }
        approvalsChanged();
        return null;
      },
    };
  }
</script>

<svelte:window
  onfocus={() => {
    if (shown) void reload();
  }}
/>

<section class="approvals" data-approvals={list ? count : undefined}>
  <h3>Approvals on this computer</h3>
  <p class="hint">
    What you allowed for good when the app asked. Take one back and it asks
    again from the next connection, job or backup on. What is already running
    keeps it until it ends: an open session goes on with its forwards, the
    forwarded agent, X11 forwarding, its proxy command, its anti-idle text and
    the log folder it writes to (Stop in the session's Forwarding list closes a
    forward sooner, Stop beside X11 its windows). Old logs stop being deleted at
    once, and Send break asks again at once.
  </p>
  <p class="hint">
    Not in this list: your own forwards (in the host's settings), trusted host
    keys and certificates, the folders a workspace may use stored logins from,
    and the secrets marked as proxy logins (in Credentials).
  </p>

  {#each list?.unreadable ?? [] as bad (bad.file)}
    <p class="problem" role="alert" data-approvals-unreadable={bad.file}>
      <code>{bad.file}</code> cannot be read, so nothing in it counts as
      approved, and it is left as it is: {bad.reason}.
    </p>
  {/each}
  {#each list?.unknown ?? [] as newer (newer.file)}
    <p class="hint" data-approvals-unknown={newer.file}>
      <code>{newer.file}</code> also holds {newer.names.join(", ")}, which this
      version of the app does not know (a newer one wrote it). It is not shown
      here and stays when you take all back.
    </p>
  {/each}
  {#if failed}
    <p class="problem" role="alert" data-approvals-error>{failed}</p>
  {/if}
  <div role="status">
    {#if said}
      <p class:problem={said.problem} data-approvals-said>{said.text}</p>
    {/if}
  </div>
  {#each notDone as bad (bad.file)}
    <p class="problem" role="alert" data-approvals-failed={bad.file}>
      The approvals in <code>{bad.file}</code> were not taken back:
      {bad.reason}.
    </p>
  {/each}

  {#if list && count === 0}
    <p class="hint" data-approvals-none>
      {list.unreadable.length > 0
        ? "No other approval is kept."
        : "No approval is kept."}
    </p>
  {:else if list}
    <ul>
      {#each list.approvals as approval (approval.id)}
        <li data-approval={approval.kind}>
          <details>
            <summary>
              <strong>{approval.title}</strong>
              <span class="what" data-approval-what
                >{approval.covers[0]?.value ?? ""}</span
              >
              <small data-approval-given>{when(approval.given)}</small>
            </summary>
            <p>{approval.allows}</p>
            <dl>
              {#each approval.covers as covered, index (index)}
                <dt>{covered.label}</dt>
                <dd>{covered.value}</dd>
              {/each}
            </dl>
          </details>
          <button
            type="button"
            class="compact"
            data-approval-take-back
            aria-label="Take back: {approval.title} {approval.covers[0]
              ?.value ?? ''}"
            disabled={busy}
            onclick={() => void take(approval)}>Take back</button
          >
          {#if approval.note}
            <p class="note" data-approval-note>{approval.note}</p>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  <div class="actions">
    <button
      type="button"
      data-approvals-refresh
      onclick={() => {
        said = null;
        notDone = [];
        void reload();
      }}>Refresh</button
    >
    <button
      type="button"
      data-approvals-take-all
      disabled={busy || count === 0}
      onclick={askForAll}>Take all back…</button
    >
  </div>
</section>

<style>
  .approvals {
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

  code,
  dd,
  .what {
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

  .note {
    grid-column: 1 / -1;
    color: var(--warning);
    font-size: var(--text-xs);
  }

  ul {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: start;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  summary {
    cursor: pointer;
    overflow-wrap: anywhere;
  }

  summary small {
    color: var(--muted);
  }

  details[open] > p {
    padding-top: var(--space-2);
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
    padding-top: var(--space-2);
    font-size: var(--text-xs);
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
