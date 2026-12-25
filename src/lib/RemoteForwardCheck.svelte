<script lang="ts">
  // Whether to open a port forward a workspace host's settings ask for,
  // asked before connecting, once per forward, unless approved. A remote one
  // (#126): the device would listen and reach a service on this computer's
  // side. A local or dynamic one (#98): this computer would listen, and any
  // program on it could reach through the device what the device reaches
  // (a dynamic one is a SOCKS5 proxy with no login).
  import { tick } from "svelte";
  import { cardHold } from "./cardHold.svelte";
  import { focusUncovered } from "./overWindow";
  import type { RemoteForwardDecision, RemoteForwardQuestion } from "./session";

  interface Props {
    /** The question; a new question needs a new component. */
    question: RemoteForwardQuestion;
    /** False until the answer can be sent. */
    ready: boolean;
    /** Asked in the Port forwards tab, not a terminal: the forwards are all
     * it connects for, and it asks again when one is started there. */
    tab?: boolean;
    ondecide: (decision: RemoteForwardDecision) => void;
  }

  let { question, ready, tab = false, ondecide }: Props = $props();
  // No answer for a moment after the card appears (#350): a double-click
  // on the card before lands nowhere.
  const hold = cardHold();
  const live = $derived(ready && !hold.held);

  const bracketed = (host: string) => (host.includes(":") ? `[${host}]` : host);
  const listenPort = $derived(
    question.listenPort === 0
      ? "a port the device picks"
      : `port ${question.listenPort}`,
  );
  // Where this computer listens, for a local or dynamic forward.
  const here = $derived(
    question.listenPort === 0
      ? `${bracketed(question.listenAddress)}, a free port`
      : `${bracketed(question.listenAddress)}:${question.listenPort}`,
  );
  const reaches = $derived(`${bracketed(question.toHost)}:${question.toPort}`);
  const title = $derived(
    question.kind === "remote"
      ? `Let ${question.name} reach this computer?`
      : question.kind === "dynamic"
        ? `Open a SOCKS proxy through ${question.name}?`
        : `Open a port to ${reaches} through ${question.name}?`,
  );
  const listen = $derived(
    question.listenAddress === "*"
      ? `every address of the device, ${listenPort}`
      : question.listenPort === 0
        ? `${bracketed(question.listenAddress)}, ${listenPort}`
        : `${bracketed(question.listenAddress)}:${question.listenPort}`,
  );
  const device = $derived(`${bracketed(question.host)}:${question.port}`);
  // The addresses the host resolved to: the only ones connected to.
  const target = $derived(
    question.toAddresses
      .map((address) => `${bracketed(address)}:${question.toPort}`)
      .join(", "),
  );
  const named = $derived(
    question.toAddresses.length === 1 &&
      question.toAddresses[0] === question.toHost
      ? null
      : question.toHost,
  );
  let card: HTMLElement;

  // The terminal has focus; take it once the buttons work. The safe answer,
  // connecting without the forward, has it, so Enter never opens one by
  // accident.
  let focused = false;
  $effect(() => {
    if (!live || focused) return;
    focused = true;
    tick().then(() =>
      focusUncovered(
        card.querySelector<HTMLButtonElement>("[data-decision=doNotOpen]"),
      ),
    );
  });

  // Escape is the default answer.
  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || !live) return;
    event.preventDefault();
    event.stopPropagation();
    ondecide("doNotOpen");
  }
</script>

<div class="overlay">
  <div
    class="card"
    bind:this={card}
    data-card-held={hold.held || undefined}
    {@attach hold.guard}
    role="dialog"
    aria-label={question.kind === "remote"
      ? "Open a remote forward?"
      : "Open a port forward?"}
    data-remote-question={question.forward}
    data-forward-question-kind={question.kind}
    tabindex="-1"
    onkeydown={keydown}
  >
    <h2>{title}</h2>
    {#if question.kind === "remote"}
      <p>
        The workspace's forward <code>{question.forward}</code> (<code
          data-remote-question-spec>{question.spec}</code
        >) asks the device at <code data-remote-question-device>{device}</code>
        to listen on <code data-remote-question-listen>{listen}</code> and send
        every connection made there to
        <code data-remote-question-target>{target}</code>{#if named}
          (<code data-remote-question-name>{named}</code>){/if}
        {question.toLoopback ? "on this computer." : "through this computer."}
      </p>
      {#if !question.toLoopback}
        <p class="warning" data-remote-question-elsewhere>
          {question.toHost} is not this computer: the device would reach another machine
          on this computer's network, as this computer reaches it.
        </p>
      {/if}
      {#if !question.listenLoopback}
        <p class="warning" data-remote-question-open>
          The device would listen on {question.listenAddress === "*"
            ? "every address"
            : question.listenAddress}, not only its own loopback: anyone who
          reaches the device there would reach {target} too, if the device allows
          it.
        </p>
      {/if}
    {:else}
      <p>
        The workspace's forward <code>{question.forward}</code> (<code
          data-remote-question-spec>{question.spec}</code
        >) would listen on this computer at
        <code data-remote-question-listen>{here}</code>
        {#if question.kind === "dynamic"}
          as a SOCKS5 proxy, and carry every connection made there through the
          device at <code data-remote-question-device>{device}</code> to wherever
          the program connecting asks.
        {:else}
          and carry every connection made there through the device at
          <code data-remote-question-device>{device}</code> to
          <code data-remote-question-target>{reaches}</code>, as the device
          reaches it.
        {/if}
      </p>
      <p class="warning" data-forward-question-anyone>
        {question.kind === "dynamic"
          ? "The proxy asks for no login: any program on this computer, and on a shared computer any user logged in to it, could use it to reach whatever the device reaches."
          : `Any program on this computer, and on a shared computer any user logged in to it, could connect to that port and reach ${reaches} through the device.`}
      </p>
      {#if !question.listenLoopback}
        <p class="warning" data-remote-question-open>
          It would listen on {question.listenAddress}, not only a loopback
          address: anyone who reaches this computer there could use it too.
        </p>
      {/if}
    {/if}
    <p class="hint">
      Open it only for a device you trust. Your answer stays on this computer;
      the workspace cannot give it.
    </p>
    <div class="actions">
      <button
        data-decision="doNotOpen"
        disabled={!live}
        onclick={() => ondecide("doNotOpen")}
      >
        {tab ? "Leave it closed" : "Connect without it"}
      </button>
      <button
        data-decision="openThisSession"
        disabled={!live}
        onclick={() => ondecide("openThisSession")}
      >
        {tab ? "Open for this tab" : "Open for this session"}
      </button>
      <button
        data-decision="alwaysOpen"
        class="warning"
        disabled={!live}
        onclick={() => ondecide("alwaysOpen")}
      >
        Always open this forward on {question.name}
      </button>
    </div>
  </div>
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

  .card:focus {
    outline: none;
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

  p.warning {
    color: var(--warning);
  }

  .hint {
    color: var(--muted);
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

  button.warning {
    color: var(--warning);
    border-color: var(--warning);
  }
</style>
