<script lang="ts">
  import { untrack } from "svelte";
  import { quickAddress } from "./address.svelte";
  import type { WorkspaceRoot } from "./madeFor";
  import Search from "@lucide/svelte/icons/search";
  import SerialPortList from "./SerialPortList.svelte";
  import { pickKeyFile } from "./credentials";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { heldOr, heldSetting } from "./policy.svelte";
  import {
    DEFAULT_SERIAL_PARAMETERS,
    type QuickConnectTarget,
    type SerialParameters,
  } from "./session";
  import { refreshShells, shellList } from "./localShells.svelte";
  import type { FlowControl, Parity, TerminalType } from "./workspace";

  interface Props {
    name: string;
    /** Drawn inside another view (the welcome view), under its own title. */
    embedded?: boolean;
    /** Opens the palette (hosts, snippets, commands); offered when given. */
    onpalette?: () => void;
    /** The hosts of the open workspace a connection can go through: none
     * without a workspace, which hides the choice (#132). */
    jumpHosts?: { id: string; name: string }[];
    /** The open workspace, which has them, by its root; null: none. */
    workspace?: WorkspaceRoot | null;
    onconnect: (target: QuickConnectTarget) => void;
    /** Opens a serial session on `port`, without an inventory host. */
    onserial: (port: string, parameters: SerialParameters) => void;
    /** Opens a shell on this computer: `shell` is the id of one the
     * computer lists, null the one the preference names (#22). */
    onlocal: (shell: string | null) => void;
  }

  let {
    name,
    embedded = false,
    onconnect,
    onserial,
    onlocal,
    onpalette,
    jumpHosts = [],
    workspace = null,
  }: Props = $props();
  const uid = $props.id();

  let mode = $state<"ssh" | "telnet" | "serial" | "local">("ssh");

  /** The shells this computer has; null until it answers. */
  const shells = $derived(shellList.shells);
  /** The shell picked here; empty: the preference's. */
  let shell = $state("");
  void refreshShells();
  // One of the user's own may be renamed or removed meanwhile.
  $effect(() => {
    if (shell !== "" && shells && !shells.some((each) => each.id === shell))
      shell = "";
  });

  function submitLocal(event: SubmitEvent) {
    event.preventDefault();
    onlocal(shell || null);
  }

  let host = $state("");
  // One typed in the palette comes with the form, or while it is open.
  $effect.pre(() => {
    const typed = quickAddress.value;
    if (typed === null) return;
    quickAddress.value = null;
    host = typed;
    // What was filled in for another device is not for this one.
    port = 22;
    telnetPort = 23;
    password = "";
    picked = null;
    legacyCrypto = false;
    if (untrack(() => mode) !== "telnet") mode = "ssh";
  });
  let port = $state(22);
  let telnetPort = $state(23);
  let username = $state("");
  let password = $state("");
  /** How SSH logs in (#132). */
  let login = $state<"password" | "key" | "agent">("password");
  let keyFile = $state("");
  /** The jump host picked, with the workspace it is a host of: not picked
   * any more once another is open, whose host of that id is another device
   * (#518). */
  let picked = $state<{ workspace: WorkspaceRoot; id: string } | null>(null);
  const jumpHost = $derived(
    picked !== null && picked.workspace === workspace ? picked.id : "",
  );
  closesWithWorkspace(() => {
    const through = jumpHosts.find((each) => each.id === jumpHost);
    return through ? `the jump host ${through.name} in Quick connect` : null;
  });
  /** What a target says of the jump host picked. */
  const through = () =>
    jumpHost === ""
      ? { jumpHost: null, workspace: null }
      : { jumpHost, workspace };
  let legacyCrypto = $state(false);
  /** Decided by the organisation's policy (#176): shown locked. */
  const heldLegacy = $derived(heldSetting("legacy_crypto"));
  let terminalType = $state<TerminalType>("xterm-256color");

  const TERMINAL_TYPES: TerminalType[] = [
    "xterm-256color",
    "xterm",
    "vt100",
    "ansi",
    "linux",
  ];

  async function browse() {
    const file = await pickKeyFile();
    if (file !== null) keyFile = file;
  }

  let serialPort = $state("");
  let baudRate = $state(DEFAULT_SERIAL_PARAMETERS.baudRate);
  let dataBits = $state(DEFAULT_SERIAL_PARAMETERS.dataBits);
  let parity = $state<Parity>(DEFAULT_SERIAL_PARAMETERS.parity);
  let stopBits = $state(DEFAULT_SERIAL_PARAMETERS.stopBits);
  let flowControl = $state<FlowControl>(DEFAULT_SERIAL_PARAMETERS.flowControl);

  const BAUD_RATES = [
    1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400,
  ];

  function submit(event: SubmitEvent) {
    event.preventDefault();
    onconnect({
      protocol: "ssh",
      host: host.trim(),
      port,
      username,
      login:
        login === "password"
          ? { kind: "password", password }
          : login === "key"
            ? { kind: "key", keyFile: keyFile.trim() }
            : { kind: "agent" },
      ...through(),
      legacyCrypto: heldOr(heldLegacy, legacyCrypto),
      terminalType,
    });
  }

  function submitTelnet(event: SubmitEvent) {
    event.preventDefault();
    onconnect({
      protocol: "telnet",
      host: host.trim(),
      port: telnetPort,
      ...through(),
      terminalType,
    });
  }

  function submitSerial(event: SubmitEvent) {
    event.preventDefault();
    onserial(serialPort, {
      baudRate: Number(baudRate),
      dataBits: Number(dataBits),
      parity,
      stopBits: Number(stopBits),
      flowControl,
    });
  }
</script>

{#if embedded}
  <div class="panel embedded" data-quick-connect>
    <h2>Quick connect</h2>
    {@render body()}
  </div>
{:else}
  <main data-connect-view>
    <div class="panel" data-quick-connect>
      <h1>{name}</h1>
      {#if onpalette}
        <div class="palette">
          <p data-connect-hint>
            Double-click a host in the Hosts view to connect, or find it by name
            or address:
          </p>
          <button
            type="button"
            data-empty-pane="palette"
            aria-label="Search hosts and commands"
            title="Search hosts, snippets and commands (Ctrl+K)"
            onclick={onpalette}
          >
            <Search size={14} aria-hidden="true" />
            <span>Search hosts…</span>
            <kbd>Ctrl+K</kbd>
          </button>
          <p>Or quick connect to any device:</p>
        </div>
      {/if}
      {@render body()}
    </div>
  </main>
{/if}

{#snippet shared()}
  {#if jumpHosts.length > 0}
    <label>
      Jump host
      <select
        name="jump-host"
        bind:value={
          () => jumpHost,
          (id) => (picked = id && workspace ? { workspace, id } : null)
        }
      >
        <option value="">None</option>
        {#each jumpHosts as each (each.id)}
          <option value={each.id}>{each.name}</option>
        {/each}
      </select>
    </label>
  {/if}
  <label>
    Terminal type
    <select name="terminal-type" bind:value={terminalType}>
      {#each TERMINAL_TYPES as each (each)}
        <option value={each}>{each}</option>
      {/each}
    </select>
  </label>
{/snippet}

{#snippet body()}
  <div class="modes" role="group" aria-label="Quick connect by">
    <button
      type="button"
      data-quick-mode="ssh"
      aria-pressed={mode === "ssh"}
      onclick={() => (mode = "ssh")}>SSH</button
    >
    <button
      type="button"
      data-quick-mode="telnet"
      aria-pressed={mode === "telnet"}
      onclick={() => (mode = "telnet")}>Telnet</button
    >
    <button
      type="button"
      data-quick-mode="serial"
      aria-pressed={mode === "serial"}
      onclick={() => (mode = "serial")}>Serial</button
    >
    <button
      type="button"
      data-quick-mode="local"
      aria-pressed={mode === "local"}
      onclick={() => (mode = "local")}>Local shell</button
    >
  </div>

  {#if mode === "ssh"}
    <form onsubmit={submit}>
      <p>Quick connect over SSH</p>
      <div class="row">
        <label class="host">
          Host
          <!-- svelte-ignore a11y_autofocus -->
          <input
            name="host"
            bind:value={host}
            required
            autofocus
            autocomplete="off"
            spellcheck="false"
            placeholder="192.0.2.10 or router1.example.net"
          />
        </label>
        <label class="port">
          Port
          <input
            name="port"
            type="number"
            bind:value={port}
            required
            min="1"
            max="65535"
          />
        </label>
      </div>
      <label>
        Username
        <input
          name="username"
          bind:value={username}
          required
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      <label>
        Log in with
        <select name="login" bind:value={login}>
          <option value="password">Password</option>
          <option value="key">Key file</option>
          <option value="agent">SSH agent</option>
        </select>
      </label>
      {#if login === "password"}
        <label>
          Password
          <input
            name="password"
            type="password"
            bind:value={password}
            autocomplete="off"
          />
        </label>
      {:else if login === "key"}
        <label>
          Key file
          <span class="pick">
            <input
              name="key-file"
              bind:value={keyFile}
              required
              autocomplete="off"
              spellcheck="false"
              placeholder="Path to a private key"
            />
            <button type="button" data-quick-browse onclick={browse}
              >Browse…</button
            >
          </span>
          <small
            >An encrypted key asks for its passphrase while connecting.</small
          >
        </label>
      {:else}
        <small>Logs in with the keys your SSH agent holds.</small>
      {/if}
      {@render shared()}
      <label class="check">
        <input
          name="legacy-crypto"
          type="checkbox"
          bind:checked={
            () => heldOr(heldLegacy, legacyCrypto),
            (value) => (legacyCrypto = value)
          }
          disabled={heldLegacy !== null}
          aria-describedby={heldLegacy ? `${uid}-held-legacy` : undefined}
        />
        Legacy crypto (for old equipment)
      </label>
      {#if heldLegacy}
        <small id="{uid}-held-legacy" data-held={heldLegacy.setting}
          >{heldLegacy.note}</small
        >
      {/if}

      <button type="submit">Connect</button>
    </form>
  {:else if mode === "telnet"}
    <form onsubmit={submitTelnet} data-quick-telnet>
      <p>Quick connect over Telnet (not encrypted)</p>
      <div class="row">
        <label class="host">
          Host
          <input
            name="telnet-host"
            bind:value={host}
            required
            autocomplete="off"
            spellcheck="false"
            placeholder="192.0.2.10 or console1.example.net"
          />
        </label>
        <label class="port">
          Port
          <input
            name="telnet-port"
            type="number"
            bind:value={telnetPort}
            required
            min="1"
            max="65535"
          />
        </label>
      </div>
      {@render shared()}
      <button type="submit">Connect</button>
    </form>
  {:else if mode === "local"}
    <form onsubmit={submitLocal} data-quick-local>
      <p>Open a shell on this computer</p>
      <label>
        Shell
        <select name="local-shell" bind:value={shell}>
          <option value="">Default</option>
          {#each shells ?? [] as each (each.id)}
            <option value={each.id}>{each.name}</option>
          {/each}
        </select>
      </label>
      <button type="submit" data-open-local-shell>Open</button>
    </form>
  {:else}
    <form onsubmit={submitSerial} data-quick-serial>
      <p>Open a serial console</p>
      <SerialPortList
        selected={serialPort}
        onpick={(picked) => (serialPort = picked)}
      />
      <label>
        Port
        <input
          name="serial-port"
          bind:value={serialPort}
          required
          autocomplete="off"
          spellcheck="false"
          placeholder="COM3"
        />
      </label>
      <div class="line">
        <label>
          Baud rate
          <input
            name="baud-rate"
            type="number"
            min="1"
            list="quick-baud-rates"
            bind:value={baudRate}
            required
          />
          <datalist id="quick-baud-rates">
            {#each BAUD_RATES as rate (rate)}
              <option value={rate}></option>
            {/each}
          </datalist>
        </label>
        <label>
          Data bits
          <select name="data-bits" bind:value={dataBits}>
            {#each [5, 6, 7, 8] as bits (bits)}
              <option value={bits}>{bits}</option>
            {/each}
          </select>
        </label>
        <label>
          Parity
          <select name="parity" bind:value={parity}>
            <option value="none">None</option>
            <option value="odd">Odd</option>
            <option value="even">Even</option>
          </select>
        </label>
        <label>
          Stop bits
          <select name="stop-bits" bind:value={stopBits}>
            <option value={1}>1</option>
            <option value={2}>2</option>
          </select>
        </label>
        <label>
          Flow control
          <select name="flow-control" bind:value={flowControl}>
            <option value="none">None</option>
            <option value="hardware">Hardware (RTS/CTS)</option>
            <option value="software">Software (XON/XOFF)</option>
          </select>
        </label>
      </div>

      <button type="submit">Open</button>
    </form>
  {/if}
{/snippet}

<style>
  main {
    height: 100%;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    overflow: auto;
  }

  .panel,
  form {
    width: min(26rem, 100%);
    display: grid;
    gap: var(--space-3);
  }

  h1 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  h2 {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }

  .panel.embedded {
    width: 100%;
  }

  .palette {
    display: grid;
    gap: var(--space-2);
  }

  .palette button {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    color: var(--muted);
    text-align: start;
  }

  .palette button span {
    flex: 1;
  }

  .modes {
    display: flex;
    gap: var(--space-1);
  }

  .modes button[aria-pressed="true"] {
    border-color: var(--accent, var(--border));
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0 0 var(--space-0-5);
    color: var(--muted);
    line-height: 1.5;
  }

  .row {
    display: grid;
    grid-template-columns: 1fr 6rem;
    gap: var(--space-3);
  }

  .line {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(7.5rem, 1fr));
    gap: var(--space-3);
  }

  label {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  input,
  select {
    font: inherit;
    font-size: var(--text-md);
    color: var(--text);
    background-color: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding-left: var(--space-2);
    min-width: 0;
  }

  input:focus-visible,
  select:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }

  .pick {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-2);
  }

  small {
    color: var(--muted);
    font-weight: normal;
  }

  label.check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  input[type="checkbox"] {
    padding: 0;
  }

  button[type="submit"] {
    margin-top: var(--space-1-5);
    justify-self: start;
  }
</style>
