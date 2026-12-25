<script lang="ts">
  // A stored password that would go to another address than it last went
  // to on this computer (#93), or to a host new here, with another profile,
  // another way or in clear (#343), or a password typed for the host at
  // another address (a change with no profile): asked in the pane, before
  // anything is sent.
  // Stop is the safe answer and has the focus; nothing goes until "Send it
  // there", which keeps the new address for the next logins.
  import { onMount } from "svelte";
  import { giveToCard } from "./keys";
  import { addressChangeText, type AddressChange } from "./credentials";

  interface Props {
    changes: AddressChange[];
    /** Confirmed: keep the new addresses and log in there. */
    ongo: () => void;
    /** Not now: nothing is sent. */
    onstop: () => void;
  }

  let { changes, ongo, onstop }: Props = $props();

  let card: HTMLElement;
  let busy = $state(false);

  onMount(() => {
    // An automatic reconnect brings it too, while the user types elsewhere.
    giveToCard(
      card.querySelector<HTMLButtonElement>("[data-address-check=stop]"),
    );
  });

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onstop();
    }
  }

  const names = (proxy: boolean) => [
    ...new Set(
      changes
        .filter((each) => each.profile && (each.way === "proxy") === proxy)
        .map((each) => each.profile),
    ),
  ];
  // What would be sent: a typed password, profiles' passwords, and proxy
  // logins (#344).
  const sent = $derived(
    [
      ...(changes.some((each) => !each.profile)
        ? ["the password you typed"]
        : []),
      ...(names(false).length > 0
        ? [
            `the stored password of the credential profile ${names(false).join(", ")}`,
          ]
        : []),
      ...(names(true).length > 0
        ? [`the proxy login ${names(true).join(", ")}`]
        : []),
    ]
      .join(" and ")
      .replace(/^t/, "T"),
  );
  const heading = $derived(
    changes.every((each) => each.was && !each.profileChanged && !each.wasWay)
      ? "The address changed since the last login"
      : changes.every((each) => each.way === "proxy" && !each.was)
        ? "A proxy login would go to a proxy for the first time"
        : "Where the stored login goes changed since the last login",
  );
</script>

<div class="overlay">
  <div
    class="card"
    bind:this={card}
    role="alertdialog"
    tabindex="-1"
    aria-label="Where the stored login goes changed"
    data-address-check
    {onkeydown}
  >
    <h2>{heading}</h2>
    <ul>
      {#each changes as change (`${change.host}\n${change.way ?? "ssh"}`)}
        <li data-address-change={change.host}>{addressChangeText(change)}</li>
      {/each}
    </ul>
    <p>
      {sent} would go where it has not gone from this computer before. The workspace's
      files say where a host is, which profile it logs in with and how, so a changed
      file (a pull, another workspace) can send a password to another machine, or
      in clear. Send it there only if you know why this changed.
    </p>
    <div class="actions">
      <button data-address-check="stop" onclick={onstop}>Stop</button>
      <button
        data-address-check="go"
        class="danger"
        disabled={busy}
        onclick={() => {
          busy = true;
          ongo();
        }}>Send it there</button
      >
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
    border: 2px solid var(--warning);
    border-radius: var(--radius-lg);
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  ul {
    margin: 0;
    padding-left: var(--space-4);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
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
