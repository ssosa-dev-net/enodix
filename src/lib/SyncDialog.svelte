<script lang="ts">
  // Synchronise… (#165): a local folder against the folder shown on the
  // device. The core compares by size and time and moves nothing; this
  // dialog shows what would be copied each way and what would be deleted,
  // and the copy and the deletion each have a yes of their own: the
  // deletion is off until the box for it is ticked. It only renders; the
  // plan lives in the core and is started by the Files tab.
  import { onDestroy, onMount, tick } from "svelte";
  import {
    discardFolderPlan,
    planSync,
    sizeText,
    type SyncItem,
    type SyncMode,
    type SyncPlan,
  } from "./files";
  import { focusUncovered, overTab } from "./overWindow";

  interface Props {
    id: number;
    /** The folder shown on the device. */
    folder: string;
    /** The host's name. */
    name: string;
    production: boolean;
    /** Asks for the local folder; null when none was chosen. */
    choose: () => Promise<string | null>;
    /** Starts the confirmed plan; `del` is the separate yes to deleting,
     * `clocks` the one to the warning about the clocks (#359). */
    onstart: (
      plan: SyncPlan,
      anyway: boolean,
      del: boolean,
      clocks: boolean,
    ) => void;
    onclose: () => void;
  }

  let { id, folder, name, production, choose, onstart, onclose }: Props =
    $props();

  let local = $state<string | null>(null);
  let mode = $state<SyncMode>("up");
  /** Whether the comparison also looks for what a mirror would delete. */
  let withDeletes = $state(false);
  let plan = $state<SyncPlan | null>(null);
  let busy = $state(true);
  let error = $state<string | null>(null);
  /** The yes to the deletions, apart from the one to the copies. */
  let yesDelete = $state(false);
  /** The yes to a Both ways plan whose clocks look wrong (#359). */
  let yesClocks = $state(false);
  let confirmButton = $state<HTMLButtonElement>();
  let cancelButton = $state<HTMLButtonElement>();
  let latest = 0;
  let consumed = false;

  const plural = (count: number, one: string, many = `${one}s`) =>
    `${count} ${count === 1 ? one : many}`;

  const REASONS: Record<string, string> = {
    new: "new",
    size: "size differs",
    newer: "newer",
    targetNewer: "the other side is newer, replaced",
    failedCheck:
      "its last upload failed its checksum or was cut short, sent again",
  };

  async function compare() {
    if (local === null) return;
    const mine = ++latest;
    busy = true;
    error = null;
    yesDelete = false;
    yesClocks = false;
    const old = plan;
    plan = null;
    if (old) void discardFolderPlan(old.id);
    try {
      const made = await planSync(
        id,
        folder,
        local,
        mode,
        withDeletes && mode !== "both",
      );
      if (mine !== latest) {
        void discardFolderPlan(made.id);
        return;
      }
      plan = made;
    } catch (reason) {
      if (mine === latest) error = String(reason);
    }
    if (mine === latest) busy = false;
    await tick();
    focusUncovered(production ? cancelButton : confirmButton);
  }

  onMount(async () => {
    const picked = await choose();
    if (picked === null) return onclose();
    local = picked;
    await compare();
  });

  onDestroy(() => {
    latest += 1;
    if (plan && !consumed) void discardFolderPlan(plan.id);
  });

  const nothing = $derived(
    plan !== null &&
      plan.upCount === 0 &&
      plan.downCount === 0 &&
      plan.foldersUp === 0 &&
      plan.foldersDown === 0 &&
      plan.deleteCount === 0,
  );
  const short = $derived(plan?.notEnoughSpace ?? null);
  const clocks = $derived(plan?.clockWarning ?? null);
  const deleting = $derived(plan !== null && plan.deleteCount > 0 && yesDelete);
  const writesDevice = $derived(
    plan !== null &&
      (plan.upCount > 0 ||
        plan.foldersUp > 0 ||
        (deleting && plan.deletes.some((each) => each.side === "remote"))),
  );

  function confirm() {
    if (!plan || busy || (clocks !== null && !yesClocks)) return;
    consumed = true;
    onstart(plan, short !== null, deleting, clocks !== null);
  }

  function keydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.stopPropagation();
      onclose();
    }
  }

  /** Files that replace a newer file on the other side (of the lists
   * shown), listed apart so they cannot hide among the others. */
  const replacing = $derived(
    plan === null
      ? []
      : [...plan.up, ...plan.down].filter(
          (each) => each.reason === "targetNewer",
        ),
  );
</script>

{#snippet items(kind: string, list: SyncItem[], count: number)}
  <ul class="list" data-files-sync-list={kind}>
    {#each list as each (each.path)}
      <li data-files-sync-item={each.path}>
        {each.path}
        <span class="muted"
          >({sizeText(each.size)}, {REASONS[each.reason]})</span
        >
      </li>
    {/each}
    {#if count > list.length}
      <li class="muted">and {count - list.length} more</li>
    {/if}
  </ul>
{/snippet}

<div
  class="backdrop"
  use:overTab
  role="dialog"
  tabindex="-1"
  aria-labelledby="files-sync-title"
  data-files-sync
  data-environment={production ? "production" : undefined}
  onkeydown={keydown}
>
  <div class="card">
    <h3 id="files-sync-title">
      Synchronise {local ?? "a folder"} with {folder}
    </h3>
    <p class="muted">
      Compared by size and time. Nothing moves until you say yes below.
    </p>
    <fieldset class="modes" data-files-sync-modes>
      <legend>Direction</legend>
      {#each [["up", "Mirror up: make the device match this folder"], ["down", "Mirror down: make this folder match the device"], ["both", "Both ways: copy what is missing, the newer file wins"]] as [value, label] (value)}
        <label>
          <input
            type="radio"
            name="sync-mode"
            {value}
            checked={mode === value}
            disabled={busy}
            data-files-sync-mode={value}
            onchange={() => {
              mode = value as SyncMode;
              void compare();
            }}
          />
          {label}
        </label>
      {/each}
    </fieldset>
    <label class="check">
      <input
        type="checkbox"
        name="sync-with-deletes"
        checked={withDeletes && mode !== "both"}
        disabled={busy || mode === "both"}
        data-files-sync-with-deletes
        onchange={(event) => {
          withDeletes = event.currentTarget.checked;
          void compare();
        }}
      />
      Also list what a mirror would delete (off: nothing is ever deleted)
    </label>

    {#if mode === "both"}
      <p class="muted" data-files-sync-clocks>
        Both ways trusts the clocks on both sides: a device whose clock is wrong
        makes the wrong file look newer. Check the device's date first.
      </p>
    {/if}
    {#if busy}
      <p data-files-sync-busy>Comparing…</p>
    {/if}
    {#if error}
      <p class="error" role="alert" data-files-sync-error>{error}</p>
    {/if}

    {#if plan}
      <section data-files-sync-plan>
        {#if clocks}
          <div class="delete" data-files-sync-clock-warning>
            <p><strong>{clocks}</strong></p>
            <label class="check">
              <input
                type="checkbox"
                name="sync-yes-clocks"
                bind:checked={yesClocks}
                data-files-sync-yes-clocks
              />
              Yes, the clocks are right: copy the newer file each way.
            </label>
          </div>
        {/if}
        <p data-files-sync-summary>
          {#if nothing}
            The two folders are the same: {plural(plan.same, "file")}.
          {:else}
            To the device: {plural(plan.upCount, "file")} ({sizeText(
              plan.upBytes,
            )}){plan.foldersUp > 0
              ? `, ${plural(plan.foldersUp, "folder")} made`
              : ""}. From the device: {plural(plan.downCount, "file")} ({sizeText(
              plan.downBytes,
            )}){plan.foldersDown > 0
              ? `, ${plural(plan.foldersDown, "folder")} made`
              : ""}. The same: {plan.same}.
          {/if}
        </p>
        {#if plan.targetNewer > 0}
          <p class="warn" data-files-sync-target-newer>
            {plural(plan.targetNewer, "file")} will replace a newer file on the other
            side:
          </p>
          <ul class="list" data-files-sync-list="target-newer">
            {#each replacing as each (each.path)}
              <li data-files-sync-item={each.path}>
                {each.path}
                <span class="muted">({sizeText(each.size)})</span>
              </li>
            {/each}
            {#if plan.targetNewer > replacing.length}
              <li class="muted">
                and {plan.targetNewer - replacing.length} more
              </li>
            {/if}
          </ul>
        {/if}
        {#if plan.upCount > 0}
          <p>Copied to the device ({plan.upCount}):</p>
          {@render items("up", plan.up, plan.upCount)}
        {/if}
        {#if plan.downCount > 0}
          <p>Copied from the device ({plan.downCount}):</p>
          {@render items("down", plan.down, plan.downCount)}
        {/if}
        {#if plan.extra > 0}
          <p class="muted" data-files-sync-extra>
            {plural(plan.extra, "item")} only on the other side stay where they are
            (deleting is off).
          </p>
        {/if}
        {#if plan.skippedCount > 0}
          <p>{plural(plan.skippedCount, "item")} left alone:</p>
          <ul class="list" data-files-folder-skipped>
            {#each plan.skipped as each, at (at)}
              <li data-files-folder-skip={each.path}>
                {each.path}: {each.reason}
              </li>
            {/each}
            {#if plan.skippedCount > plan.skipped.length}
              <li class="muted">
                and {plan.skippedCount - plan.skipped.length} more
              </li>
            {/if}
          </ul>
        {/if}
        {#if short}
          <p data-files-sync-space>
            The device says it has {sizeText(short.free)} free and the copies are
            {sizeText(short.needed)}: they may not fit.
          </p>
        {/if}

        {#if plan.deleteCount > 0}
          <div class="delete" data-files-sync-deletes>
            <p>
              <strong
                >{plural(plan.deleteCount, "item")} ({sizeText(
                  plan.deleteBytes,
                )}) would be deleted</strong
              >
              {plan.deletes[0]?.side === "remote" ? "on the device" : "here"}:
            </p>
            <ul class="list" data-files-sync-list="delete">
              {#each plan.deletes as each (each.path)}
                <li data-files-sync-delete={each.path}>
                  {each.path}{each.folder ? "/" : ""}
                </li>
              {/each}
              {#if plan.deleteCount > plan.deletes.length}
                <li class="muted">
                  and {plan.deleteCount - plan.deletes.length} more
                </li>
              {/if}
            </ul>
            <label class="check">
              <input
                type="checkbox"
                name="sync-yes-delete"
                bind:checked={yesDelete}
                data-files-sync-yes-delete
              />
              Yes, delete these as well. This cannot be undone, and it happens only
              once every copy has gone through.
            </label>
          </div>
        {/if}
        {#if production && writesDevice}
          <p data-files-transfer-production>{name} is a production host.</p>
        {/if}
      </section>
    {/if}

    <div class="actions">
      <button
        type="button"
        data-files-sync-action="cancel"
        bind:this={cancelButton}
        onclick={onclose}>Cancel</button
      >
      <button
        type="button"
        class={production && writesDevice ? "danger" : ""}
        data-files-sync-action="confirm"
        bind:this={confirmButton}
        disabled={busy || !plan || nothing || (clocks !== null && !yesClocks)}
        onclick={confirm}
        >{deleting ? "Copy and delete" : short ? "Copy anyway" : "Copy"}</button
      >
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(32rem, 100%);
    max-height: 100%;
    overflow: auto;
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  .card p,
  h3 {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .muted {
    color: var(--muted);
  }

  .warn {
    color: var(--danger);
    font-weight: 600;
  }

  .error {
    color: var(--danger);
  }

  .modes {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    font-size: var(--text-xs);
  }

  .modes label,
  .check {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    font-size: var(--text-xs);
  }

  .list {
    margin: 0;
    padding-left: var(--space-4);
    max-height: 12rem;
    overflow: auto;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .delete {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2);
    border: 1px solid var(--danger);
    border-radius: var(--radius-md);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  button.danger {
    color: var(--danger);
    border-color: var(--danger);
  }
</style>
