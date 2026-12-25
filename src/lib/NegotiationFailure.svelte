<script lang="ts">
  import { onDestroy } from "svelte";
  import type { AlgorithmKind, NegotiationFailure } from "./session";

  interface Props {
    failure: NegotiationFailure;
    ondismiss: () => void;
    /** Opens the host through the system's ssh client; without it, the
     * card does not offer that. */
    onsystemssh?: () => void;
  }

  let { failure, ondismiss, onsystemssh }: Props = $props();

  const kinds: { kind: AlgorithmKind; label: string; name: string }[] = [
    { kind: "keyExchange", label: "Key exchange", name: "key-exchange" },
    { kind: "hostKey", label: "Host key", name: "host-key" },
    { kind: "cipher", label: "Cipher", name: "cipher" },
    { kind: "mac", label: "MAC", name: "MAC" },
  ];
  const nameOf = (kind: AlgorithmKind) =>
    kinds.find((k) => k.kind === kind)?.name ?? kind;

  const who = $derived(
    failure.jumpHost ? `the jump host ${failure.jumpHost}` : "the device",
  );
  const group = $derived(failure.refusedGroupSize ?? null);
  const heading = $derived(
    group === null
      ? `No ${nameOf(failure.kind)} algorithm in common with ${who}`
      : `${who.charAt(0).toUpperCase()}${who.slice(1)} sent a ${group}-bit key-exchange group`,
  );
  const reachAnyway =
    "To reach it anyway, use telnet or serial, or the system's ssh client in a local shell (insecure: the app checks the host key, and logs it as any session).";
  const unsupportedWhy = $derived(
    group === null
      ? `none of the ${nameOf(failure.unsupported ?? failure.kind)} algorithms it offers is supported`
      : group < 2048
        ? "groups smaller than 2048 bits are refused"
        : "groups larger than 8192 bits are refused",
  );
  // What Legacy crypto changes for a refused group: it takes 2048 bits too,
  // or, for a smaller one, a fixed group the device also offers (#130).
  const groupHelp = $derived(
    group === null
      ? ""
      : group < 2048
        ? "The session takes groups of 3072 bits or more; with Legacy crypto on, it connects with a fixed group of 2048 bits that the device offers too. "
        : "The session takes groups of 3072 bits or more; with Legacy crypto on, 2048 too. ",
  );
  // The core says the same in the reason under the terminal (#176).
  const notAllowed = $derived(
    failure.needsOutdated
      ? "It needs outdated algorithms, which your organisation does not allow."
      : failure.unsupported
        ? `${unsupportedWhy.charAt(0).toUpperCase()}${unsupportedWhy.slice(1)}.`
        : "",
  );
  const advice = $derived(
    failure.notAllowed
      ? notAllowed
      : failure.legacyCryptoWouldHelp
        ? `${groupHelp}Turning on Legacy crypto would help: set it in the settings of ${
            failure.jumpHost ? `the jump host ${failure.jumpHost}` : "this host"
          } (or of its folder) and connect again.`
        : failure.unsupported
          ? `${failure.legacyCrypto ? "Even with legacy crypto on, " : "Legacy crypto would not help: "}${unsupportedWhy}. ${reachAnyway}`
          : "",
  );

  /** What the device sent goes on to wherever this is pasted: only what can
   * be printed of it. */
  const plain = (text: string) => text.replace(/[^\x20-\x7e]/g, "");
  // For a report of a device that cannot be reached (#130): no name and no
  // address, so that it can be public as it is.
  const report = $derived(
    [
      `SSH version: ${failure.version === null ? "unknown" : plain(failure.version)}`,
      group === null
        ? `Nothing in common for: ${nameOf(failure.kind)}`
        : `Key-exchange group refused: ${group} bits`,
      `Legacy crypto: ${failure.legacyCrypto ? "on" : "off"}`,
      ...kinds.map(
        ({ kind, label }) =>
          `${label} offered: ${failure.offered[kind].map(plain).join(", ") || "unknown"}`,
      ),
    ].join("\n"),
  );
  let copying = $state<"copied" | "failed" | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  async function copy() {
    clearTimeout(timer);
    try {
      await navigator.clipboard.writeText(report);
      copying = "copied";
    } catch {
      copying = "failed";
    }
    timer = setTimeout(() => (copying = null), 1500);
  }
</script>

<div class="overlay">
  <section
    class="card"
    role="alert"
    data-negotiation-failure={failure.notAllowed && failure.needsOutdated
      ? "not-allowed"
      : failure.legacyCryptoWouldHelp
        ? "legacy-would-help"
        : failure.unsupported
          ? "unsupported"
          : "no-advice"}
  >
    <h2 data-refused-group={group ?? undefined}>{heading}</h2>
    {#if advice}
      <p data-advice>{advice}</p>
    {/if}
    <dl>
      <dt>SSH version</dt>
      <dd data-ssh-version>
        {#if failure.version !== null}
          <code>{failure.version}</code>
        {:else}
          <span class="unknown">unknown</span>
        {/if}
      </dd>
      {#each kinds as { kind, label } (kind)}
        <dt class:failed={kind === failure.kind}>{label} offered</dt>
        <dd data-offered={kind}>
          {#each failure.offered[kind] as name, i (i)}
            <code>{name}</code>
          {:else}
            <span class="unknown">unknown</span>
          {/each}
        </dd>
      {/each}
    </dl>
    <div class="actions">
      <button
        class="copy"
        data-copy-offer
        title="Copies the SSH version and the algorithms offered, for a report: no name and no address"
        onclick={copy}
        >{copying === "copied"
          ? "Copied"
          : copying === "failed"
            ? "Could not copy"
            : "Copy"}</button
      ><span class="visually-hidden" aria-live="polite"
        >{copying === "copied"
          ? "Copied"
          : copying === "failed"
            ? "Could not copy"
            : ""}</span
      >
      <!-- Not for a jump host: the system ssh goes through the app's own
           connections to the jump hosts (#129), which fail the same way.
           Nor where outdated algorithms are not allowed (#176): the core
           refuses that tab too. -->
      {#if onsystemssh && failure.unsupported && !failure.jumpHost && !failure.notAllowed}
        <button
          data-system-ssh
          title="Opens a local shell running the system's ssh with the outdated algorithms allowed. The app checks its host key, and logs it as any session."
          onclick={onsystemssh}>Open with the system ssh (insecure)</button
        >
      {/if}
      <button onclick={ondismiss}>New connection</button>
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
    width: min(34rem, 100%);
    display: grid;
    gap: var(--space-3);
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

  p {
    margin: 0;
    font-size: var(--text-sm);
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

  dt.failed {
    color: var(--warning);
  }

  dd {
    margin: 0 0 var(--space-1);
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1-5) var(--space-2);
  }

  code {
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .unknown {
    color: var(--muted);
    font-style: italic;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .actions .copy {
    margin-right: auto;
  }
</style>
