<script lang="ts">
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { inventory } from "./inventory.svelte";
  import { giveToCard } from "./keys";
  import type { HostKeyDecision, HostKeyQuestion } from "./session";
  import type { WorkspaceRoot } from "./madeFor";
  import { allHosts, resolveSettings } from "./workspace";

  interface Props {
    /** The key to decide on; a new question needs a new component. */
    question: HostKeyQuestion;
    /** False until the decision can be sent. */
    ready: boolean;
    /** The workspace of the host connected to, by its root; null or none: it
     * is no workspace's, and no name is given. */
    workspace?: WorkspaceRoot | null;
    ondecide: (decision: HostKeyDecision) => void;
  }

  let { question, ready, workspace = null, ondecide }: Props = $props();
  // No answer for a moment after the card appears (#350): a double-click
  // on the card before lands nowhere.
  const hold = cardHold();
  const live = $derived(ready && !hold.held);

  const changed = $derived(question.stored.length > 0);
  /** A telnet session's TLS certificate (#133), not an SSH host key. */
  const certificate = $derived(question.tls ?? null);
  /** A workspace's CA file for telnet over TLS, before its first use (#133). */
  const caFile = $derived(question.caFile ?? null);
  /** A host's proxy command, before it first runs (#127). */
  const command = $derived(question.proxyCommand ?? null);
  /** A host's anti-idle text, before a session first types it (#340). */
  const antiIdle = $derived(question.antiIdle ?? null);
  /** The text with each space visible: a text of spaces is not blank. */
  const visibleSpaces = $derived(antiIdle?.shown.replaceAll(" ", "␠") ?? "");
  const rememberable = $derived(!question.cannotRemember);
  const where = $derived(`${question.host}:${question.port}`);
  /** The host of the workspace at that address and port: a jump host on the
   * way, say, whose address the user did not choose. Trust is decided by it,
   * so none is named where it could be another device: several hosts have the
   * address, the session is another workspace's or a quick connection's (the
   * same private address is a different device there), or the port differs. */
  let known = $state<string | null>(null);
  $effect(() => {
    known = null;
    const { host: address, port } = question;
    const shown = inventory.workspace;
    if (!shown || workspace === null || shown.root !== workspace) return;
    const at = allHosts(shown.tree).filter((host) => host.address === address);
    if (at.length !== 1) return;
    let stale = false;
    resolveSettings(workspace, { kind: "host", id: at[0].id }).then(
      (settings) => {
        if (!stale && (settings.port?.value ?? 22) === port) known = at[0].name;
      },
      () => {
        // The address alone, then.
      },
    );
    return () => (stale = true);
  });
  let card: HTMLElement;

  // The terminal has focus; take it once the buttons work. On a changed key,
  // or a plain key where a certificate was expected, the safe choice,
  // Cancel, has it, so Enter never accepts such a key by accident.
  let focused = false;
  $effect(() => {
    if (!live || focused) return;
    focused = true;
    const selector =
      changed || question.unvouched || caFile || command || antiIdle
        ? "[data-decision=cancel]"
        : rememberable
          ? "[data-decision=trustAndRemember]"
          : "[data-decision=trustOnce]";
    // After the buttons are enabled in the DOM.
    tick().then(() =>
      giveToCard(card.querySelector<HTMLButtonElement>(selector)),
    );
  });
</script>

<div class="overlay">
  <section
    class="card"
    class:changed
    bind:this={card}
    data-card-held={hold.held || undefined}
    {@attach hold.guard}
    role={changed ? "alert" : "dialog"}
    aria-label={changed
      ? "Host key changed"
      : antiIdle
        ? "Anti-idle text"
        : command
          ? "Proxy command"
          : caFile
            ? "Workspace CA file"
            : certificate
              ? "Untrusted TLS certificate"
              : "Unknown host key"}
    data-host-key={changed ? "changed" : "first-use"}
    data-tls-certificate={certificate ? "" : undefined}
    data-ca-file={caFile ? "" : undefined}
    data-proxy-command={command ? "" : undefined}
    data-anti-idle={antiIdle
      ? antiIdle.production
        ? "production"
        : ""
      : undefined}
  >
    {#if antiIdle}
      <h2>Type this text into {where} while you are idle?</h2>
      <p>
        The host's settings say to type this text into the device after every
        {antiIdle.everySecs === 1 ? "second" : `${antiIdle.everySecs} seconds`} without
        your typing, exactly as if you typed it, so that the device does not log you
        out. Whoever wrote the workspace chose it. Send it only if you know what the
        device does with it. A changed text asks again; without it the session sends
        only a keepalive the device does not show.
      </p>
      {#if antiIdle.production}
        <p class="production" data-anti-idle-production>
          This host is marked production.
        </p>
      {/if}
      <p data-anti-idle-scope>
        Always send approves this text on this computer, for every host whose
        settings name it.
      </p>
      <dl>
        <dt>
          Text ({antiIdle.bytes === 1 ? "1 byte" : `${antiIdle.bytes} bytes`},
          each space shown as ␠)
        </dt>
        <dd>
          <code class="text" data-anti-idle-text>{visibleSpaces}</code>
        </dd>
      </dl>
    {:else if command}
      <h2>Run a program to reach {where}?</h2>
      <p>
        The workspace says to reach this host through a proxy command: a program
        on this computer that carries the connection. It runs as you, with your
        files and your network, so whoever wrote the workspace chooses what it
        does. Run it only if you know this program and these arguments. A change
        to either, or to the program file, asks again.
      </p>
      <p data-proxy-command-scope>
        Always run approves this command as written, for every host it is used
        on, also where nobody is asked (jobs, script tunnels, enodix-cli).
      </p>
      <dl>
        <dt>Program</dt>
        <dd><code data-proxy-command-program>{command.program}</code></dd>
        <dt>Program SHA-256</dt>
        <dd><code data-proxy-command-sha256>{command.sha256}</code></dd>
        <dt>Arguments</dt>
        <dd>
          {#if command.argv.length === 0}
            <span data-proxy-command-args>none</span>
          {:else}
            <ol class="args" data-proxy-command-args>
              {#each command.argv as arg, index (index)}
                <li><code data-proxy-command-arg>{arg}</code></li>
              {/each}
            </ol>
          {/if}
        </dd>
        <dt>As written</dt>
        <dd><code data-proxy-command-setting>{command.command}</code></dd>
      </dl>
    {:else if caFile}
      <h2>Use the workspace's CA file for {where}?</h2>
      <p>
        The workspace names a CA file for this host's telnet over TLS. The
        certificate authorities in it would vouch for the device's certificate
        in place of this computer's, so whoever wrote the file could read the
        session, the password sent included. Use it only if you know where it
        comes from. A certificate you trusted for this host before still wins.
      </p>
      <dl>
        <dt>File</dt>
        <dd><code data-ca-file-path>{caFile.path}</code></dd>
        <dt>Contents SHA-256</dt>
        <dd>
          <code data-fingerprint="presented">{question.key.fingerprint}</code>
        </dd>
        {#each caFile.authorities as authority, index (index)}
          <dt>Certificate authority</dt>
          <dd data-ca-file-authority>
            <span>{authority.subject}</span>
            <code>{authority.fingerprint}</code>
          </dd>
        {/each}
      </dl>
    {:else if certificate}
      <h2>Untrusted certificate for {where}</h2>
      <p data-tls-reason>
        The device's TLS certificate is not vouched for by any certificate
        authority this computer trusts: {certificate}. Check its fingerprint
        with the device before trusting it. A certificate trusted here is
        accepted for this host and port only, and a different one later is
        refused.
      </p>
      <dl>
        <dt>Certificate SHA-256 fingerprint</dt>
        <dd>
          <code data-fingerprint="presented">{question.key.fingerprint}</code>
        </dd>
      </dl>
    {:else if changed}
      <h2>
        Warning: the host key of {known ? `${known} (${where})` : where} has changed
      </h2>
      <p>
        The device presents a different key from the one trusted before. Someone
        may be intercepting the connection, or the device was replaced or given
        a new key. Connect only if you know why it changed.
      </p>
      <dl>
        <dt>Trusted until now</dt>
        {#each question.stored as stored (stored.fingerprint)}
          <dd>
            <span class="algorithm">{stored.algorithm}</span>
            <code data-fingerprint="stored">{stored.fingerprint}</code>
          </dd>
        {/each}
        <dt>Presented now</dt>
        <dd>
          <span class="algorithm">{question.key.algorithm}</span>
          <code data-fingerprint="presented">{question.key.fingerprint}</code>
        </dd>
      </dl>
    {:else}
      <h2>
        First connection to {known ? `${known} (${where})` : where}
      </h2>
      <p>
        This device's host key is not known yet. Check its fingerprint with the
        device before trusting it.
      </p>
      <dl>
        <dt>Key type</dt>
        <dd><span class="algorithm">{question.key.algorithm}</span></dd>
        <dt>Fingerprint</dt>
        <dd>
          <code data-fingerprint="presented">{question.key.fingerprint}</code>
        </dd>
      </dl>
    {/if}
    {#if question.moved && !antiIdle}
      <p class="moved" data-host-key-moved>
        {question.moved}: its stored login last went to the address before.
        Connect only if you know why the address changed.
      </p>
    {/if}
    {#if question.unvouched}
      <p class="certificate" data-host-key-unvouched>
        This host is trusted through a certificate authority, but the device did
        not present a host certificate that authority signed: it presented a
        plain key, or a certificate signed by another authority. Connect only if
        you know why it does not use its certificate.
      </p>
    {/if}
    {#if question.cannotRemember}
      <p data-host-key-not-rememberable>
        {antiIdle
          ? "This text is asked about in each tab"
          : "This key can be trusted for this connection only"}: {question.cannotRemember}.
      </p>
    {/if}
    {#if question.certificate}
      <p class="certificate" data-host-certificate>
        The device also presented a host certificate, which was not accepted:
        {question.certificate}.
      </p>
    {/if}
    <div class="actions">
      <button
        data-decision="cancel"
        disabled={!live}
        onclick={() => ondecide("cancel")}
      >
        {antiIdle ? "Do not send" : "Cancel"}
      </button>
      <button
        data-decision="trustOnce"
        disabled={!live}
        onclick={() => ondecide("trustOnce")}
      >
        {antiIdle
          ? "Send in this tab"
          : command
            ? "Run once"
            : caFile
              ? "Use once"
              : changed
                ? "Connect once"
                : "Trust once"}
      </button>
      {#if rememberable}
        <button
          data-decision="trustAndRemember"
          class:danger={changed}
          disabled={!live}
          onclick={() => ondecide("trustAndRemember")}
        >
          {antiIdle
            ? "Always send"
            : command
              ? "Always run"
              : caFile
                ? "Approve and remember"
                : changed
                  ? "Replace the stored key"
                  : "Trust and remember"}
        </button>
      {/if}
    </div>
  </section>
</div>

<style>
  .overlay {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-6);
    background: var(--backdrop);
    overflow: auto;
  }

  .card {
    width: min(30rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }

  .card.changed {
    border: 2px solid var(--danger);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .changed h2 {
    color: var(--danger);
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .certificate {
    color: var(--muted);
  }

  .production {
    padding: var(--space-2);
    border-left: 3px solid var(--env-production);
    font-weight: var(--weight-semibold);
  }

  .moved {
    padding: var(--space-2);
    border-left: 3px solid var(--warning);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  dl {
    margin: 0;
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-xs);
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0 0 var(--space-1);
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: baseline;
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .text {
    white-space: pre-wrap;
  }

  .args {
    margin: 0;
    padding-left: var(--space-4);
    display: grid;
    gap: var(--space-1);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  button.danger {
    color: var(--danger);
    border-color: var(--danger);
  }
</style>
