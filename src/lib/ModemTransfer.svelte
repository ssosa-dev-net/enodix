<script lang="ts">
  import { onMount, untrack } from "svelte";
  import {
    baseName,
    MODEM_PROTOCOLS,
    pickFilesToSend,
    pickReceiveTarget,
    RECEIVE_LIMITS,
    sendsNames,
    type ModemProtocol,
    type TransferAction,
  } from "./modem";
  import { sizeText } from "./files";
  import { focusUncovered } from "./overWindow";

  interface Props {
    direction: "send" | "receive";
    /** The session's name, such as its host's. */
    target: string;
    /** The protocols the session speaks. */
    protocols: ModemProtocol[];
    /** The one chosen first (ZMODEM when the device offered it). */
    initial: ModemProtocol;
    /** Starts the transfer; resolves to why it could not, or null. */
    onstart: (
      protocol: ModemProtocol,
      action: TransferAction,
      resume: boolean,
    ) => Promise<string | null>;
    oncancel: () => void;
  }

  let { direction, target, protocols, initial, onstart, oncancel }: Props =
    $props();

  let protocol = $state<ModemProtocol>(untrack(() => initial));
  let resume = $state(false);
  let files = $state<string[]>([]);
  let receiveTo = $state<string | null>(null);
  let problem = $state<string | null>(null);
  let starting = $state(false);
  let first: HTMLSelectElement;

  const sending = $derived(direction === "send");
  const ready = $derived(
    sending
      ? files.length === 1 || (files.length > 1 && sendsNames(protocol))
      : receiveTo !== null,
  );

  onMount(() => focusUncovered(first));

  function changeProtocol() {
    // A file name chosen for XMODEM is no folder for YMODEM, and back.
    receiveTo = null;
    if (!sendsNames(protocol) && files.length > 1) files = files.slice(0, 1);
  }

  async function choose() {
    problem = null;
    if (sending) {
      const picked = await pickFilesToSend(sendsNames(protocol));
      if (picked.length > 0) files = picked;
    } else {
      receiveTo = (await pickReceiveTarget(protocol)) ?? receiveTo;
    }
  }

  async function start() {
    if (!ready || starting) return;
    starting = true;
    const action: TransferAction = sending
      ? { kind: "send", path: files }
      : { kind: "receive", path: receiveTo ?? "" };
    problem = await onstart(
      protocol,
      action,
      protocol === "zmodem" && !sending && resume,
    );
    starting = false;
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      oncancel();
    }
  }
</script>

<div
  class="overlay"
  role="dialog"
  aria-labelledby="modem-transfer-title"
  tabindex="-1"
  {onkeydown}
>
  <form
    class="card"
    data-modem-form={direction}
    onsubmit={(event) => {
      event.preventDefault();
      void start();
    }}
  >
    <h2 id="modem-transfer-title">
      {sending ? "Send a file to" : "Receive a file from"}
      {target}
    </h2>
    <label class="field">
      <span>Protocol</span>
      <select
        bind:this={first}
        bind:value={protocol}
        onchange={changeProtocol}
        data-modem-protocol
      >
        {#each MODEM_PROTOCOLS.filter( (choice) => protocols.includes(choice.id) ) as choice (choice.id)}
          <option value={choice.id}>{choice.name}</option>
        {/each}
      </select>
      <span class="muted"
        >{MODEM_PROTOCOLS.find((choice) => choice.id === protocol)?.hint}</span
      >
    </label>
    <div class="field">
      <span
        >{sending
          ? sendsNames(protocol)
            ? "Files"
            : "File"
          : sendsNames(protocol)
            ? "Into the folder"
            : "Save as"}</span
      >
      <div class="pick">
        <span class="picked" data-modem-picked>
          {#if sending}
            {files.length === 0
              ? "None chosen"
              : files.map(baseName).join(", ")}
          {:else}
            {receiveTo ?? "None chosen"}
          {/if}
        </span>
        <button type="button" data-modem-choose onclick={choose}>Choose…</button
        >
      </div>
    </div>
    {#if protocol === "zmodem" && !sending}
      <label class="check">
        <input type="checkbox" bind:checked={resume} data-modem-resume />
        <span
          >Keep a file cut short, and go on with it the next time it is sent</span
        >
      </label>
    {/if}
    <p class="muted">
      {#if protocol === "zmodem"}
        Run <code>{sending ? "rz" : "sz"}</code> on the device first, then Start
        here. Its file names never leave the folder nor replace a file in it.
        {#if !sending}
          <span data-modem-limits
            >It takes up to {RECEIVE_LIMITS.files} files and {sizeText(
              RECEIVE_LIMITS.bytes,
            )}, then asks before more; a file the disk has no room for is
            skipped.</span
          >
        {/if}
      {:else if sending}
        Start the device's receive first (for example <code>xmodem</code> or
        <code>copy xmodem: flash:</code> in ROMMON), then Start here.
      {:else}
        Start here, then the device's send. The file names a YMODEM device gives
        never leave the folder nor replace a file in it; a name that is not a
        plain file name is skipped.
        <span data-modem-limits>
          {#if sendsNames(protocol)}
            It takes up to {RECEIVE_LIMITS.files} files and {sizeText(
              RECEIVE_LIMITS.bytes,
            )}, then asks before more.
          {:else}
            It takes up to {sizeText(RECEIVE_LIMITS.bytes)}, then stops.
          {/if}
        </span>
      {/if}
      Until it ends, the terminal shows nothing and holds what you type.
    </p>
    {#if problem}
      <p class="problem" role="alert" data-modem-problem>{problem}</p>
    {/if}
    <div class="actions">
      <button type="button" data-modem="cancel" onclick={oncancel}
        >Cancel</button
      >
      <button type="submit" data-modem="start" disabled={!ready || starting}
        >Start</button
      >
    </div>
  </form>
</div>

<style>
  .overlay {
    position: absolute;
    inset: 0;
    z-index: 3;
    display: grid;
    place-items: center;
    padding: var(--space-4);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(32rem, 100%);
    display: grid;
    gap: var(--space-2-5);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .field {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
  }

  .pick {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .picked {
    flex: 1 1 auto;
    min-width: 0;
    overflow-wrap: anywhere;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }

  .muted {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
