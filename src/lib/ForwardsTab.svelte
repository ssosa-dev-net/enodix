<script lang="ts">
  // A host's port forwards without a terminal, in a tab (#126; one tab per
  // host, main window only). It connects when it opens, as the Files tab
  // does: with the host's stored profile or a login typed here, and with a
  // terminal's own questions over the tab (each forward the workspace asks
  // for, the host key, the login). Then it lists each forward, to stop or
  // start. It never connects again by itself: a lost connection says why
  // and offers it. A login typed here is kept by the core for that, and
  // goes to a new address only once the terminal's address card is
  // answered. The connection, and every port, ends with the tab.
  import { onDestroy, onMount } from "svelte";
  import AddressCheck from "./AddressCheck.svelte";
  import Button from "./Button.svelte";
  import HostKeyCheck from "./HostKeyCheck.svelte";
  import LoginQuestions from "./LoginQuestions.svelte";
  import RemoteForwardCheck from "./RemoteForwardCheck.svelte";
  import VaultUnlockCard from "./VaultUnlockCard.svelte";
  import WaitsFor from "./WaitsFor.svelte";
  import type { AddressChange, AddressChanges } from "./credentials";
  import {
    answerHostForwards,
    cancelHostForwards,
    closeHostForwards,
    decideHostForward,
    decideHostForwardsKey,
    openHostForwards,
    plannedForwards,
    startHostForward,
    stopHostForward,
    type ForwardConnectionEvent,
  } from "./forwardConnections";
  import { forwardText, type ForwardStatus } from "./forwards.svelte";
  import { hostSafety, inventory, workspaceHere } from "./inventory.svelte";
  import { saidToo } from "./notices";
  import { profiles } from "./profiles.svelte";
  import {
    reconnectFailure,
    type HostKeyDecision,
    type HostKeyQuestion,
    type LoginPrompt,
    type RemoteForwardDecision,
    type RemoteForwardQuestion,
  } from "./session";
  import {
    acceptForTab,
    loginForm,
    loginToType,
    typedLogin,
    type TypedLogin,
  } from "./tabLogin";
  import { onVaultChanged } from "./vault";
  import { openView } from "./views";
  import { findHost } from "./workspace";

  interface Props {
    /** The host whose forwards are open. */
    host: string;
  }

  let { host }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const name = $derived(
    (inventory.workspace && findHost(inventory.workspace.tree, host)?.name) ??
      host,
  );
  const production = $derived(hostSafety(host)?.environment === "production");

  type Phase =
    | { kind: "starting" }
    /** Neither the workspace nor the user has a forward for the host. */
    | { kind: "none" }
    /** The host has no stored profile: a login is typed here. */
    | { kind: "credentials"; why: string | null }
    | { kind: "connecting" }
    | { kind: "connected" }
    | { kind: "failed"; reason: string }
    | { kind: "lost"; reason: string };

  let phase = $state<Phase>({ kind: "starting" });
  /** The connection's id, once the shell has given it. */
  let connection = $state<number | null>(null);
  /** Counts attempts, so an earlier one's late events are dropped. */
  let generation = 0;
  /** The core keeps the login typed for the last connection, to connect
   * again without asking. */
  let kept = false;
  /** The username typed last, filled in when the login is asked again. */
  let username = $state("");
  /** The vault is locked (#96): a new login waits for the master password. */
  const vaultLocked = $derived(profiles.vault === "locked");
  /** The master password is asked, to connect again. */
  let unlocking = $state(false);

  let forwards = $state<ForwardStatus[]>([]);
  let notice = $state<string | null>(null);
  /** What the login waits for (a touch of the security key, #124). */
  let waitsFor = $state<string | null>(null);
  let error = $state<string | null>(null);

  let forward = $state<{ question: RemoteForwardQuestion; key: number } | null>(
    null,
  );
  let hostKey = $state<{ question: HostKeyQuestion; key: number } | null>(null);
  let prompt = $state<{ prompt: LoginPrompt; key: number } | null>(null);
  /** The kept login would go to a new address: asked first (#93). */
  let moved = $state<AddressChanges | null>(null);
  let questions = 0;

  let unlistenVault: (() => void) | null = null;
  let destroyed = false;

  onMount(() => {
    void start();
    // The core drops the login typed here at a lock.
    void onVaultChanged((status) => {
      if (status !== "locked") return;
      kept = false;
      moved = null;
    }).then((unlisten) => {
      if (destroyed) unlisten();
      else unlistenVault = unlisten;
    });
  });
  onDestroy(() => {
    destroyed = true;
    generation += 1;
    unlistenVault?.();
    if (connection !== null) void closeHostForwards(connection);
  });

  function noQuestions() {
    forward = null;
    hostKey = null;
    prompt = null;
    moved = null;
    waitsFor = null;
  }

  /** Connects as the host logs in, with the forwards it has now; with the
   * login typed before, while the core keeps it. */
  async function start() {
    generation += 1;
    const mine = generation;
    noQuestions();
    error = null;
    notice = null;
    phase = { kind: "starting" };
    try {
      // Refused for a host not reached over SSH, before any login is asked.
      const planned = await plannedForwards(workspace, host);
      if (mine !== generation) return;
      forwards = planned;
      if (planned.length === 0) {
        phase = { kind: "none" };
        return;
      }
      if (kept) return void open(null);
      const asked = await loginToType(workspace, host);
      if (mine !== generation) return;
      if (asked) phase = { kind: "credentials", why: asked.why };
      else void open(null);
    } catch (reason) {
      if (mine === generation)
        phase = { kind: "failed", reason: String(reason) };
    }
  }

  /** Opens a new connection in place of the last one, if there was one. */
  async function open(
    credentials: TypedLogin | null,
    confirmed: AddressChange[] = [],
  ) {
    const before = connection;
    connection = null;
    generation += 1;
    const mine = generation;
    waitsFor = null;
    phase = { kind: "connecting" };
    try {
      const id = await openHostForwards(
        workspace,
        host,
        credentials,
        before,
        confirmed,
        (event) => {
          if (mine === generation) onevent(event);
        },
      );
      if (mine === generation) connection = id;
      else void closeHostForwards(id);
    } catch (error) {
      if (mine !== generation) {
        // The tab closed meanwhile; the last connection was not replaced.
        if (before !== null) void closeHostForwards(before);
        return;
      }
      const { reason, confirm } = reconnectFailure(error);
      connection = before;
      moved = confirm;
      if (!confirm) kept = false;
      phase = { kind: "failed", reason };
    }
  }

  /** The user said yes to the new addresses `asked`: connects there with
   * the login typed before. */
  async function confirmAddress(asked: AddressChanges) {
    const mine = generation;
    moved = null;
    try {
      await acceptForTab(workspace, asked);
      if (mine === generation) void open(null, asked.changes);
    } catch (reason) {
      if (mine === generation)
        phase = {
          kind: "failed",
          reason: `the new address could not be kept: ${reason}`,
        };
    }
  }

  function onevent(event: ForwardConnectionEvent) {
    switch (event.kind) {
      case "forward":
        forward = { question: event.question, key: ++questions };
        break;
      case "hostKey":
        hostKey = { question: event.question, key: ++questions };
        break;
      case "prompt":
        prompt = { prompt: event.prompt, key: ++questions };
        break;
      case "notice":
        notice =
          phase.kind === "connecting"
            ? saidToo(notice, event.text)
            : event.text;
        break;
      case "waiting":
        waitsFor = event.text;
        break;
      case "forwards":
        forwards = event.forwards;
        break;
      case "connected":
        kept = event.kept;
        phase = { kind: "connected" };
        break;
      case "failed":
        kept = event.kept;
        noQuestions();
        phase = { kind: "failed", reason: event.reason };
        break;
      case "lost":
        kept = event.kept;
        noQuestions();
        forwards = event.forwards;
        phase = { kind: "lost", reason: event.reason };
        break;
    }
  }

  /** The vault is unlocked again: connects as before. */
  function unlocked() {
    unlocking = false;
    void start();
  }

  function decideForward(decision: RemoteForwardDecision) {
    if (connection !== null && forward)
      void decideHostForward(connection, forward.question, decision);
    forward = null;
  }

  function decideKey(decision: HostKeyDecision) {
    if (connection !== null && hostKey)
      void decideHostForwardsKey(connection, hostKey.question.id, decision);
    hostKey = null;
  }

  function answer(answers: string[]) {
    if (connection !== null && prompt)
      void answerHostForwards(connection, prompt.prompt.id, answers);
    prompt = null;
  }

  function cancelPrompt() {
    if (connection !== null) void cancelHostForwards(connection);
    prompt = null;
  }

  function logIn(answers: string[]) {
    const login = typedLogin(answers);
    username = login.username;
    void open(login);
  }

  /** Stops or starts one forward; its new state comes as an event. */
  async function change(status: ForwardStatus) {
    if (connection === null) return;
    error = null;
    const stopping = status.state === "listening";
    try {
      if (stopping) await stopHostForward(connection, status.name);
      else await startHostForward(connection, status.name);
    } catch (reason) {
      error = `Cannot ${stopping ? "stop" : "start"} ${status.name}: ${reason}`;
    }
  }

  const listening = $derived(
    forwards.filter((status) => status.state === "listening").length,
  );
</script>

<div
  class="forwards"
  data-view="forwards"
  data-host={host}
  data-forwards-state={phase.kind}
  data-environment={production ? "production" : undefined}
>
  <header>
    <h2>Port forwards of {name}</h2>
    {#if production}
      <span class="production" data-forwards-production>Production</span>
    {/if}
    <span class="status" role="status" data-forwards-status>
      {#if phase.kind === "connecting" && listening > 0}
        Opening the forwards, {listening} of {forwards.length} open
      {:else if phase.kind === "connecting" || phase.kind === "starting"}
        Connecting…
      {:else if phase.kind === "connected"}
        Connected, {listening} of {forwards.length} open
      {:else if phase.kind === "lost"}
        Connection lost
      {:else}
        Not connected
      {/if}
    </span>
  </header>

  {#if vaultLocked && (phase.kind === "lost" || phase.kind === "failed")}
    <div class="banner" role="alert" data-forwards-vault-locked>
      <span
        >The vault is locked: this tab logs in again once it is unlocked.</span
      >
      <Button
        variant="primary"
        data-forwards-action="unlock"
        onclick={() => (unlocking = true)}>Unlock</Button
      >
    </div>
  {/if}
  {#if unlocking}
    <VaultUnlockCard
      window
      reason={`The vault is locked. Type the master password to connect to ${name} again.`}
      onunlocked={unlocked}
      oncancel={() => (unlocking = false)}
    />
  {/if}

  {#if phase.kind === "none"}
    <div class="banner" data-forwards-none>
      <span
        >{name} has no port forwards. Add them in the host editor, under Port forwards:
        the workspace's, or your own on this computer.</span
      >
      <Button
        variant="primary"
        data-forwards-action="edit-host"
        onclick={() => openView("host", host)}>Edit host</Button
      >
      <Button data-forwards-action="look-again" onclick={() => void start()}
        >Refresh</Button
      >
    </div>
  {:else if phase.kind === "lost"}
    <div class="banner" role="alert" data-forwards-lost>
      <span data-forwards-reason
        >The connection was lost, and every forward with it: {phase.reason}.</span
      >
      <Button
        variant="primary"
        data-forwards-action="reconnect"
        onclick={() => void start()}>Connect again</Button
      >
    </div>
  {:else if phase.kind === "failed"}
    <div class="banner" role="alert" data-forwards-failed>
      <span data-forwards-reason>Not connected: {phase.reason}.</span>
      <Button
        variant="primary"
        data-forwards-action="reconnect"
        onclick={() => void start()}>Connect again</Button
      >
    </div>
  {/if}

  {#if waitsFor}
    <WaitsFor
      text={waitsFor}
      oncancel={() => {
        if (connection !== null) void cancelHostForwards(connection);
      }}
    />
  {/if}
  {#if notice}
    <p class="note" data-forwards-notice>{notice}</p>
  {/if}
  {#if error}
    <p class="error" role="alert" data-forwards-error>{error}</p>
  {/if}

  {#if forwards.length > 0}
    <ul>
      {#each forwards as status (status.name)}
        <li
          data-forward-row={status.name}
          data-forward-state={status.state}
          data-forward-connections={status.connections}
          data-forward-own={status.own || undefined}
        >
          <span class="name"
            >{status.name}{#if status.own}<span class="yours">
                (yours)</span
              >{/if}</span
          >
          <code>{status.spec}</code>
          <span class="state" class:bad={status.state === "failed"}
            >{forwardText(
              status,
              phase.kind === "connected" ? "Stopped" : "Not open",
            )}</span
          >
          {#if status.state === "listening" || (phase.kind === "connected" && status.state !== "waiting")}
            <Button
              size="compact"
              data-forward-stop={status.state === "listening"
                ? status.name
                : undefined}
              data-forward-start={status.state === "listening"
                ? undefined
                : status.name}
              aria-label={`${status.state === "listening" ? "Stop" : "Start"} ${status.name}`}
              onclick={() => void change(status)}
              >{status.state === "listening" ? "Stop" : "Start"}</Button
            >
          {/if}
        </li>
      {/each}
    </ul>
    <p class="note">
      Any program on this computer can use a forwarded port while it is open; a
      remote forward (<code>R</code>) lets the device reach a service through
      this computer. Closing this tab closes the connection and every port.
    </p>
  {/if}

  {#if phase.kind === "credentials"}
    <div data-forwards-login>
      <LoginQuestions
        prompt={loginForm(name, phase.why)}
        filled={[username]}
        ready={true}
        onanswer={logIn}
        oncancel={() =>
          (phase = { kind: "failed", reason: "no login was given" })}
      />
    </div>
  {/if}
  {#if moved}
    {@const asked = moved}
    <AddressCheck
      changes={asked.changes}
      ongo={() => void confirmAddress(asked)}
      onstop={() => (moved = null)}
    />
  {/if}
  {#if forward}
    {#key forward.key}
      <RemoteForwardCheck
        tab
        question={forward.question}
        ready={connection !== null}
        ondecide={decideForward}
      />
    {/key}
  {/if}
  {#if hostKey}
    {#key hostKey.key}
      <HostKeyCheck
        question={hostKey.question}
        {workspace}
        ready={connection !== null}
        ondecide={decideKey}
      />
    {/key}
  {/if}
  {#if prompt}
    {#key prompt.key}
      <LoginQuestions
        prompt={prompt.prompt}
        ready={connection !== null}
        onanswer={answer}
        oncancel={cancelPrompt}
      />
    {/key}
  {/if}
</div>

<style>
  .forwards {
    position: relative;
    height: 100%;
    min-height: 0;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    /* Clear of the side view's fold handle, as the Files tab is. */
    padding: var(--space-3) var(--space-3) var(--space-3)
      calc(var(--space-3) + 10px);
    overflow: auto;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .forwards[data-environment="production"] {
    border-left: 3px solid var(--env-production);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-2);
    align-items: baseline;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .production {
    padding: 0 var(--space-1);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: var(--weight-bold);
    color: var(--on-env-production);
    background: var(--env-production);
  }

  .status {
    margin-left: auto;
    color: var(--muted);
    text-align: right;
  }

  .banner {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
    padding: var(--space-2);
    background: var(--surface);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }

  .note {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    border-bottom: 1px solid var(--border);
  }

  li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    align-items: center;
    min-height: var(--control-height);
    padding: var(--space-1) 0;
    border-top: 1px solid var(--border);
  }

  .name {
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
  }

  .yours {
    color: var(--muted);
  }

  code {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .state {
    flex: 1;
    min-width: 12rem;
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .state.bad {
    color: var(--danger);
  }
</style>
