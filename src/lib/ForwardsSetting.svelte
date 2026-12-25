<script lang="ts">
  // A host's or folder's port forwards in the editor (#126): the
  // workspace's (written in its files like any setting, inherited ones
  // shown as such, `off` turning one off here) and, for a host, the user's
  // own, kept on this computer only, each for how the host is reached
  // when it was added, and changed one at a time at once. Each change
  // names what was shown (the core refuses it if that is no longer so).
  // The core checks every forward and says what is wrong; this shows it.
  import X from "@lucide/svelte/icons/x";
  import Button from "./Button.svelte";
  import IconButton from "./IconButton.svelte";
  import {
    describeOrigin,
    inventory,
    isOwn,
    type Item,
    workspaceHere,
  } from "./inventory.svelte";
  import { heldSetting } from "./policy.svelte";
  import {
    addOwnForward,
    changeOwnForward,
    forwardProblem,
    keepOwnForwardHere,
    ownForwards,
    removeOwnForward,
    type EffectiveSettings,
    type ForwardSetting,
    type HostOwnForwards,
    type OwnForward,
    type OwnTarget,
    type Settings,
  } from "./workspace";

  interface Props {
    item: Item;
    /** What the host or folder sets itself. */
    settings: Settings;
    /** What applies to it (null while loading). */
    effective: EffectiveSettings | null;
    onchange: (change: (current: Settings) => Settings) => Promise<void>;
  }

  let { item, settings, effective, onchange }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const hostId = $derived(item.kind === "host" ? item.id : null);
  const OFF = "off";
  const isOff = (forward: ForwardSetting) =>
    forward.forward.trim().toLowerCase() === OFF;

  /** The policy opens none here (#176). The files are shared with others, so
   * they can be changed all the same. */
  const held = $derived(heldSetting("forwards"));

  /** The forwards turned off here (they drop one set further up). */
  const offHere = $derived(settings.forwards.filter(isOff));
  /** The forwards set here, as edited (the host editor's draft). */
  const ownSet = $derived(settings.forwards.filter((f) => !isOff(f)));
  /** The forwards that come from further up and are not set here. */
  const inherited = $derived(
    (effective?.forwards ?? []).filter(
      (forward) =>
        !isOwn(forward.origin, item) &&
        !settings.forwards.some((f) => f.name === forward.value.name),
    ),
  );

  let newName = $state("");
  let newForward = $state("");
  let error = $state<string | null>(null);

  /** The user's own forwards of the host, as kept, and how the host is
   * reached now (what one added, or kept again, is kept for). */
  let mine = $state<OwnForward[]>([]);
  let now = $state<OwnTarget | null>(null);
  let newMineName = $state("");
  let newMine = $state("");
  let mineError = $state<string | null>(null);

  function show(kept: HostOwnForwards | null | undefined) {
    mine = kept?.forwards ?? [];
    now = kept?.now ?? null;
  }

  /** The host they are shown for (not state: only the effect reads it). */
  let shownFor: string | null = null;

  $effect(() => {
    const id = hostId;
    // The workspace changed (an edit, a reload after a pull): shown again
    // for how the host is reached now.
    void inventory.workspace;
    if (id !== shownFor) {
      show(null);
      mineError = null;
    }
    shownFor = id;
    if (id === null) return;
    let current = true;
    ownForwards(workspace, id)
      .then((kept) => {
        if (current) show(kept);
      })
      .catch((reason) => {
        if (current) mineError = String(reason);
      });
    return () => {
      current = false;
    };
  });

  const at = (target: OwnTarget) => `${target.address}:${target.port}`;

  const mineNames = $derived(new Set(mine.map((forward) => forward.name)));

  /** Writes `forwards` as the item's own (the host editor's draft, or the
   * file at once), once the core says each can be used. */
  async function write(
    checked: ForwardSetting,
    change: (forwards: ForwardSetting[]) => ForwardSetting[],
  ): Promise<boolean> {
    const problem = await forwardProblem(checked.name, checked.forward, false);
    if (problem !== null) {
      error = problem;
      return false;
    }
    error = null;
    await onchange((current) => ({
      ...current,
      forwards: change(current.forwards),
    }));
    return true;
  }

  async function add(event: SubmitEvent) {
    event.preventDefault();
    const forward = { name: newName.trim(), forward: newForward.trim() };
    const added = await write(forward, (forwards) => [
      ...forwards.filter((f) => f.name !== forward.name),
      forward,
    ]);
    if (added) {
      newName = "";
      newForward = "";
    }
  }

  async function change(name: string, input: HTMLInputElement) {
    const forward = { name, forward: input.value.trim() };
    const changed = await write(forward, (forwards) =>
      forwards.map((f) => (f.name === name ? forward : f)),
    );
    if (!changed) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
  }

  function remove(name: string) {
    error = null;
    return onchange((current) => ({
      ...current,
      forwards: current.forwards.filter((f) => f.name !== name),
    }));
  }

  function turnOff(name: string) {
    return write({ name, forward: OFF }, (forwards) => [
      ...forwards.filter((f) => f.name !== name),
      { name, forward: OFF },
    ]);
  }

  /** Makes one change to the user's own forwards of the host, showing
   * them as kept after it. A refused change (the host or the forward is
   * not as shown any more, or the forward cannot be used) changes nothing:
   * the forwards are shown again as kept, with why. */
  async function keepMine(
    change: (id: string) => Promise<HostOwnForwards>,
  ): Promise<boolean> {
    const id = hostId;
    if (id === null) return false;
    try {
      show(await change(id));
      mineError = null;
      return true;
    } catch (reason) {
      mineError = String(reason);
      try {
        if (hostId === id) show(await ownForwards(workspace, id));
      } catch {
        // The refusal says enough.
      }
      return false;
    }
  }

  async function addMine(event: SubmitEvent) {
    event.preventDefault();
    const shown = now;
    if (shown === null) return;
    const forward = { name: newMineName.trim(), forward: newMine.trim() };
    const kept = await keepMine((id) =>
      addOwnForward(workspace, id, forward, shown),
    );
    if (kept) {
      newMineName = "";
      newMine = "";
    }
  }

  async function changeMine(forward: OwnForward, input: HTMLInputElement) {
    const kept = await keepMine((id) =>
      changeOwnForward(
        workspace,
        id,
        forward.name,
        input.value,
        forward.target,
      ),
    );
    if (!kept) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
  }

  function keepHere(name: string) {
    const shown = now;
    if (shown === null) return;
    return keepMine((id) => keepOwnForwardHere(workspace, id, name, shown));
  }
</script>

<section aria-label="Port forwards" data-forwards-setting>
  <h4>Port forwards</h4>
  {#if held}
    <p class="note" data-held={held.setting}>{held.note}.</p>
  {/if}
  {#each ownSet as forward (forward.name)}
    <div class="link" data-forward={forward.name} data-forward-origin="own">
      <span class="name">{forward.name}</span>
      <span class="row">
        <input
          aria-label="{forward.name} forward"
          data-forward-input={forward.name}
          value={forward.forward}
          spellcheck="false"
          onchange={(event) => change(forward.name, event.currentTarget)}
        />
        <IconButton
          icon={X}
          size="compact"
          label="Remove forward {forward.name}"
          data-forward-remove={forward.name}
          onclick={() => remove(forward.name)}
        />
      </span>
      <span class="origin">
        {item.kind === "host" ? "set on this host" : "set on this folder"}
        {#if mineNames.has(forward.name)}
          <span data-forward-replaced>· replaced by yours on this computer</span
          >
        {/if}
      </span>
    </div>
  {/each}
  {#each inherited as forward (forward.value.name)}
    <div
      class="link"
      data-forward={forward.value.name}
      data-forward-origin="inherited"
    >
      <span class="name">{forward.value.name}</span>
      <span class="row">
        <span class="url">{forward.value.forward}</span>
        <Button
          variant="ghost"
          size="compact"
          data-forward-turn-off={forward.value.name}
          title="Do not open this forward here, nor below"
          onclick={() => turnOff(forward.value.name)}>Turn off here</Button
        >
      </span>
      <span class="origin">
        {describeOrigin(forward.origin, item)}
        {#if mineNames.has(forward.value.name)}
          <span data-forward-replaced>· replaced by yours on this computer</span
          >
        {/if}
      </span>
    </div>
  {/each}
  {#each offHere as forward (forward.name)}
    <div class="link" data-forward-off-here={forward.name}>
      <span class="name">{forward.name}</span>
      <span class="row">
        <span class="url">Off here</span>
        <IconButton
          icon={X}
          size="compact"
          label="Turn {forward.name} back on"
          onclick={() => remove(forward.name)}
        />
      </span>
    </div>
  {/each}
  <form class="row" data-forward-form onsubmit={add}>
    <input
      class="forward-name"
      name="new-forward-name"
      aria-label="New forward name"
      placeholder="Name"
      spellcheck="false"
      bind:value={newName}
    />
    <input
      name="new-forward"
      aria-label="New forward"
      placeholder="L 8443:10.0.0.1:443"
      title="L [address:]port:host:port, D [address:]port or R [address:]port:[host:]port"
      spellcheck="false"
      aria-invalid={error !== null || undefined}
      bind:value={newForward}
    />
    <button
      type="submit"
      disabled={newName.trim() === "" || newForward.trim() === ""}>Add</button
    >
  </form>
  {#if error}
    <p class="error" role="alert" data-forward-error>{error}</p>
  {/if}
  <p class="note">
    Written in the workspace and shared with it: each SSH session asks on this
    computer before opening one. <code>L</code> listens here and reaches a host
    the device reaches, <code>D</code> is a SOCKS proxy here,
    <code>R</code> lets the device reach a service through this computer.
  </p>
</section>

{#if hostId !== null}
  <section aria-label="Your port forwards" data-own-forwards>
    <h4>Your forwards, on this computer</h4>
    {#each mine as forward (forward.name)}
      <div class="link" data-own-forward={forward.name}>
        <span class="name">{forward.name}</span>
        <span class="row">
          <input
            aria-label="Your forward {forward.name}"
            data-own-forward-input={forward.name}
            value={forward.forward}
            spellcheck="false"
            onchange={(event) => changeMine(forward, event.currentTarget)}
          />
          <IconButton
            icon={X}
            size="compact"
            label="Remove your forward {forward.name}"
            data-own-forward-remove={forward.name}
            onclick={() =>
              keepMine((id) => removeOwnForward(workspace, id, forward.name))}
          />
        </span>
        {#if forward.here}
          <span class="origin">yours, opened without asking</span>
        {:else if now !== null}
          <span class="origin elsewhere" data-own-forward-elsewhere>
            {#if at(forward.target) === at(now)}
              Kept for {at(forward.target)} reached another way; the host's jump hosts,
              proxy, credential profile or legacy crypto changed since, so it asks
              first.
            {:else}
              Kept for {at(forward.target)}; the host is at {at(now)} now, so it asks
              first.
            {/if}
            <Button
              variant="ghost"
              size="compact"
              data-own-forward-keep={forward.name}
              title="Open it without asking with the host as it is reached now"
              onclick={() => keepHere(forward.name)}>Keep for {at(now)}</Button
            >
          </span>
        {/if}
      </div>
    {/each}
    <form class="row" data-own-forward-form onsubmit={addMine}>
      <input
        class="forward-name"
        name="new-own-forward-name"
        aria-label="Your new forward name"
        placeholder="Name"
        spellcheck="false"
        bind:value={newMineName}
      />
      <input
        name="new-own-forward"
        aria-label="Your new forward"
        placeholder="L 8443:10.0.0.1:443"
        title="L [address:]port:host:port, D [address:]port or R [address:]port:[host:]port"
        spellcheck="false"
        aria-invalid={mineError !== null || undefined}
        bind:value={newMine}
      />
      <button
        type="submit"
        disabled={newMineName.trim() === "" || newMine.trim() === ""}
        >Add</button
      >
    </form>
    {#if mineError}
      <p class="error" role="alert" data-own-forward-error>{mineError}</p>
    {/if}
    <p class="note">
      Kept on this computer only, never in the workspace: colleagues do not see
      them. Each opens with SSH sessions to this host without asking while the
      host is reached as when it was added{#if now !== null}{" "}<span
          data-own-forwards-now>(now {at(now)})</span
        >{/if}; otherwise it asks first. They replace a workspace forward of the
      same name.
    </p>
  </section>
{/if}

<style>
  section {
    display: grid;
    gap: var(--space-1-5);
  }

  h4 {
    margin: 0 0 var(--space-1-5);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  .link {
    display: grid;
    row-gap: var(--space-0-5);
  }

  @container host-details (min-width: 560px) {
    .link {
      grid-template-columns: var(--label-col, 180px) minmax(0, 1fr);
      column-gap: var(--space-3);
      align-items: center;
    }

    .link .origin {
      grid-column: 2;
    }
  }

  .link .name {
    font-size: var(--text-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  .row input {
    flex: 1;
    width: 100%;
  }

  .row .forward-name {
    flex: 0 1 35%;
  }

  .url {
    flex: 1;
    overflow-wrap: anywhere;
  }

  .origin {
    font-size: var(--text-2xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .origin.elsewhere {
    color: var(--warning);
  }

  input[aria-invalid="true"] {
    border-color: var(--danger);
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .note {
    margin: var(--space-0-5) 0 0;
    padding: var(--space-1) var(--space-1-5);
    border-left: 2px solid var(--border-strong);
    font-size: var(--text-2xs);
    line-height: 1.5;
    color: var(--muted);
  }
</style>
