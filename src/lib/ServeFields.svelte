<script lang="ts">
  // The start form's fields that the TFTP and SFTP panels share (#137): the
  // folder, the address, port and time limit, and whom it answers (the
  // open sessions' devices reached straight, #352, and the addresses
  // typed, or any address). Its markers are named after the server:
  // `name=tftp-folder`, `data-sftp-devices`...
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    notAnsweredText,
    type OfferedAddress,
    type SessionDevice,
  } from "./serve";

  interface Props {
    /** The markers' prefix: `tftp` or `sftp`. */
    marker: "tftp" | "sftp";
    /** The server's name in words, for the folder picker's title. */
    name: string;
    offer: { addresses: OfferedAddress[]; devices: SessionDevice[] } | null;
    folder: string;
    address: string;
    port: string;
    minutes: string;
    anyAddress: boolean;
    also: string;
  }

  let {
    marker,
    name,
    offer,
    folder = $bindable(),
    address = $bindable(),
    port = $bindable(),
    minutes = $bindable(),
    anyAddress = $bindable(),
    also = $bindable(),
  }: Props = $props();

  const loopbackChosen = $derived(address === "127.0.0.1" || address === "::1");
  const answered = $derived(
    (offer?.devices ?? []).filter((device) => device.reach.kind === "direct"),
  );
  const notAnswered = $derived(
    (offer?.devices ?? []).filter((device) => device.reach.kind !== "direct"),
  );

  /** A `data-<marker>-<what>` attribute, to spread. */
  function mark(what: string): Record<string, string> {
    return { [`data-${marker}-${what}`]: "" };
  }

  async function browse() {
    const picked = await open({
      directory: true,
      title: `Folder the ${name} server serves`,
    });
    if (typeof picked === "string") folder = picked;
  }
</script>

<label for={`${marker}-folder`}>Folder</label>
<div class="row">
  <input
    id={`${marker}-folder`}
    name={`${marker}-folder`}
    placeholder="The folder to serve"
    bind:value={folder}
    autocomplete="off"
    spellcheck="false"
  />
  <button type="button" {...mark("browse")} onclick={browse}>Browse…</button>
</div>
<div class="fields">
  <label>
    Address
    <select name={`${marker}-address`} bind:value={address}>
      {#each offer?.addresses ?? [] as entry (entry.address)}
        <option value={entry.address}
          >{entry.address}{entry.interface
            ? ` (${entry.interface})`
            : ""}{entry.facesADevice ? " · faces a device" : ""}</option
        >
      {/each}
    </select>
  </label>
  <label>
    Port
    <input
      name={`${marker}-port`}
      inputmode="numeric"
      bind:value={port}
      autocomplete="off"
    />
  </label>
  <label>
    Minutes
    <input
      name={`${marker}-minutes`}
      inputmode="numeric"
      bind:value={minutes}
      autocomplete="off"
    />
  </label>
</div>
{#if loopbackChosen}
  <p class="note" {...mark("loopback")}>
    Only programs on this computer reach 127.0.0.1 or ::1, never a device.
  </p>
{/if}
<label class="tick">
  <input
    type="checkbox"
    name={`${marker}-any-address`}
    bind:checked={anyAddress}
  />
  Answer any address, not only the devices of open sessions
</label>
{#if !anyAddress}
  <p class="note" {...mark("devices")}>
    {#if answered.length > 0}
      Answers {answered
        .map((device) =>
          device.reach.kind === "direct" && device.reach.address !== device.host
            ? `${device.host} (${device.reach.address})`
            : device.host,
        )
        .join(", ")}, at the address this computer is connected to, and any
      device reached straight whose session opens while it runs.
    {:else}
      No session reaches a device straight: it answers only the addresses typed
      below.
    {/if}
  </p>
  {#if notAnswered.length > 0}
    <p class="note" {...mark("not-answered")}>
      Not answered by themselves, as the address they send from is not known
      here: {notAnswered
        .map((device) => `${device.host} (${notAnsweredText(device.reach)})`)
        .join(", ")}. Type the address the device sends from to answer it.
    </p>
  {/if}
  <label>
    Also answer these addresses
    <input
      name={`${marker}-also`}
      placeholder="192.0.2.1, 2001:db8::1"
      bind:value={also}
      autocomplete="off"
      spellcheck="false"
    />
  </label>
{/if}

<style>
  p {
    margin: 0;
  }

  .note {
    color: var(--muted);
  }

  .row,
  .fields {
    display: flex;
    gap: var(--space-1-5);
    align-items: end;
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .fields label {
    display: grid;
    gap: var(--space-1);
  }

  .fields label:first-child {
    flex: 1;
  }

  .fields input {
    width: 6rem;
  }

  .tick {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
  }
</style>
