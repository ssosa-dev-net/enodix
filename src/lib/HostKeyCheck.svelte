<script lang="ts">
  import { tick } from "svelte";
  import type { HostKeyDecision, HostKeyQuestion } from "./session";

  interface Props {
    /** The key to decide on; a new question needs a new component. */
    question: HostKeyQuestion;
    /** False until the decision can be sent. */
    ready: boolean;
    ondecide: (decision: HostKeyDecision) => void;
  }

  let { question, ready, ondecide }: Props = $props();

  const changed = $derived(question.stored.length > 0);
  /** A telnet session's TLS certificate (#133), not an SSH host key. */
  const certificate = $derived(question.tls ?? null);
  const rememberable = $derived(!question.cannotRemember);
  const where = $derived(`${question.host}:${question.port}`);
  let card: HTMLElement;

  // The terminal has focus; take it once the buttons work. On a changed key,
  // or a plain key where a certificate was expected, the safe choice,
  // Cancel, has it, so Enter never accepts such a key by accident.
  let focused = false;
  $effect(() => {
    if (!ready || focused) return;
    focused = true;
    const selector =
      changed || question.unvouched
        ? "[data-decision=cancel]"
        : rememberable
          ? "[data-decision=trustAndRemember]"
          : "[data-decision=trustOnce]";
    // After the buttons are enabled in the DOM.
    tick().then(() => card.querySelector<HTMLButtonElement>(selector)?.focus());
  });
</script>

<div class="overlay">
  <section
    class="card"
    class:changed
    bind:this={card}
    role={changed ? "alert" : "dialog"}
    aria-label={changed
      ? "Host key changed"
      : certificate
        ? "Untrusted TLS certificate"
        : "Unknown host key"}
    data-host-key={changed ? "changed" : "first-use"}
    data-tls-certificate={certificate ? "" : undefined}
  >
    {#if certificate}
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
      <h2>Warning: the host key of {where} has changed</h2>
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
      <h2>First connection to {where}</h2>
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
    {#if question.moved}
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
        This key can be trusted for this connection only: {question.cannotRemember}.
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
        disabled={!ready}
        onclick={() => ondecide("cancel")}
      >
        Cancel
      </button>
      <button
        data-decision="trustOnce"
        disabled={!ready}
        onclick={() => ondecide("trustOnce")}
      >
        {changed ? "Connect once" : "Trust once"}
      </button>
      {#if rememberable}
        <button
          data-decision="trustAndRemember"
          class:danger={changed}
          disabled={!ready}
          onclick={() => ondecide("trustAndRemember")}
        >
          {changed ? "Replace the stored key" : "Trust and remember"}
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
