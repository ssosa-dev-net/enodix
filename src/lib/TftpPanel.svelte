<script lang="ts">
  // The TFTP panel (#137): the form that starts the temporary TFTP server
  // (only here: no workspace or job can start it), and while it listens,
  // where it listens, for whom, until when, and the log of every request.
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    bytesText,
    ENDED_TEXT,
    followTftp,
    listening,
    notAnsweredText,
    outcomeText,
    refreshTftp,
    startTftp,
    stopTftp,
    tftp,
    tftpOffer,
    timeLeft,
    typedAddresses,
    type TftpOffer,
  } from "./tftp.svelte";

  interface Props {
    onclose: () => void;
  }

  let { onclose }: Props = $props();

  let offer = $state<TftpOffer | null>(null);
  let folder = $state("");
  let address = $state("");
  let port = $state("69");
  let minutes = $state("30");
  let allowWrite = $state(false);
  let anyAddress = $state(false);
  let also = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let now = $state(Date.now());

  void followTftp();
  void refreshTftp();
  tftpOffer().then(
    (offered) => {
      offer = offered;
      address = offered.suggested ?? offered.addresses[0]?.address ?? "";
      port = String(offered.port);
      minutes = String(offered.minutes);
    },
    (reason) => (error = String(reason)),
  );

  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(timer);
  });

  const running = $derived(listening(tftp.status) ? tftp.status : null);
  const last = $derived(tftp.status);
  const loopbackChosen = $derived(address === "127.0.0.1" || address === "::1");
  const answered = $derived(
    (offer?.devices ?? []).filter((device) => device.reach.kind === "direct"),
  );
  const notAnswered = $derived(
    (offer?.devices ?? []).filter((device) => device.reach.kind !== "direct"),
  );

  async function browse() {
    const picked = await open({
      directory: true,
      title: "Folder the TFTP server serves",
    });
    if (typeof picked === "string") folder = picked;
  }

  async function start(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    const chosenPort = Number(port);
    const chosenMinutes = Number(minutes);
    const max = offer?.maxMinutes ?? 120;
    if (!folder.trim()) {
      error = "Choose the folder to serve.";
      return;
    }
    if (!Number.isInteger(chosenPort) || chosenPort < 1 || chosenPort > 65535) {
      error = "The port is a number from 1 to 65535.";
      return;
    }
    if (
      !Number.isInteger(chosenMinutes) ||
      chosenMinutes < 1 ||
      chosenMinutes > max
    ) {
      error = `The time limit is from 1 to ${max} minutes.`;
      return;
    }
    busy = true;
    error = null;
    try {
      await startTftp({
        folder: folder.trim(),
        address,
        port: chosenPort,
        minutes: chosenMinutes,
        allowWrite,
        anyAddress,
        also: anyAddress ? [] : typedAddresses(also),
      });
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  async function stop() {
    busy = true;
    try {
      await stopTftp();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }

  function time(at: number): string {
    return new Date(at).toLocaleTimeString();
  }

  function onwindowkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && !busy) {
      event.preventDefault();
      onclose();
    }
  }
</script>

<svelte:window onkeydown={onwindowkeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="backdrop"
  onclick={(event) => {
    if (event.target === event.currentTarget && !busy) onclose();
  }}
>
  <div
    class="panel"
    role="dialog"
    aria-modal="true"
    aria-labelledby="tftp-title"
    data-dialog="tftp"
  >
    <header>
      <h2 id="tftp-title">TFTP server</h2>
      <button type="button" data-tftp-close onclick={onclose}>Close</button>
    </header>

    {#if running}
      <section class="summary" data-tftp-running={running.address}>
        <p>
          Listening on <strong data-tftp-address>{running.address}</strong>,
          serving <span class="path">{running.folder}</span>,
          {running.allowWrite
            ? `uploads allowed (up to ${bytesText(running.maxUpload)} each, ${bytesText(running.maxTotalUpload)} and ${running.maxUploadFiles} files in all, never replacing a file; ${running.uploadedFiles} taken, ${bytesText(running.uploadedBytes)})`
            : "read only"}.
        </p>
        <p data-tftp-peers>
          {#if running.peers === null}
            Answers any address that reaches it.
          {:else if running.peers.length === 0}
            Answers the devices of open sessions reached straight: none now, so
            no one.
          {:else}
            Answers only {running.peers.join(", ")}{running.peersFollowSessions
              ? " (the devices of open sessions reached straight, and the addresses typed)"
              : ""}.
          {/if}
        </p>
        <p>
          Stops by itself in <span data-tftp-left>{timeLeft(running, now)}</span
          >{#if running.transfers > 0}; {running.transfers} transfer{running.transfers ===
            1
              ? ""
              : "s"} going on{/if}{#if running.dropped > 0}; {running.dropped}
            requests ignored for coming too fast{/if}{#if running.notAllowed > 0};
            {running.notAllowed}
            from addresses not allowed, unanswered{/if}{#if running.partialsLeft.length > 0};
            left from an earlier run, not deleted:
            <span data-tftp-partials-left
              >{running.partialsLeft.join(", ")}</span
            >{/if}.
        </p>
        <div class="buttons">
          <button
            type="button"
            class="danger"
            data-tftp-panel-stop
            disabled={busy}
            onclick={stop}>Stop the server</button
          >
        </div>
      </section>
    {:else}
      <form data-tftp-form onsubmit={start}>
        <p class="lead">
          Serves one folder to devices that fetch files over TFTP (an image, a
          config), until you stop it or its time is up. It opens a port on the
          network: Windows may ask whether to let enodix use it.
        </p>
        <label for="tftp-folder">Folder</label>
        <div class="row">
          <input
            id="tftp-folder"
            name="tftp-folder"
            placeholder="The folder to serve"
            bind:value={folder}
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" data-tftp-browse onclick={browse}
            >Browse…</button
          >
        </div>
        <div class="fields">
          <label>
            Address
            <select name="tftp-address" bind:value={address}>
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
              name="tftp-port"
              inputmode="numeric"
              bind:value={port}
              autocomplete="off"
            />
          </label>
          <label>
            Minutes
            <input
              name="tftp-minutes"
              inputmode="numeric"
              bind:value={minutes}
              autocomplete="off"
            />
          </label>
        </div>
        {#if loopbackChosen}
          <p class="note" data-tftp-loopback>
            Only programs on this computer reach 127.0.0.1 or ::1, never a
            device.
          </p>
        {/if}
        <label class="tick">
          <input
            type="checkbox"
            name="tftp-any-address"
            bind:checked={anyAddress}
          />
          Answer any address, not only the devices of open sessions
        </label>
        {#if !anyAddress}
          <p class="note" data-tftp-devices>
            {#if answered.length > 0}
              Answers {answered
                .map((device) =>
                  device.reach.kind === "direct" &&
                  device.reach.address !== device.host
                    ? `${device.host} (${device.reach.address})`
                    : device.host,
                )
                .join(", ")}, at the address this computer is connected to, and
              any device reached straight whose session opens while it runs.
            {:else}
              No session reaches a device straight: it answers only the
              addresses typed below.
            {/if}
          </p>
          {#if notAnswered.length > 0}
            <p class="note" data-tftp-not-answered>
              Not answered by themselves, as the address they send from is not
              known here: {notAnswered
                .map(
                  (device) =>
                    `${device.host} (${notAnsweredText(device.reach)})`,
                )
                .join(", ")}. Type the address the device sends from to answer
              it.
            </p>
          {/if}
          <label>
            Also answer these addresses
            <input
              name="tftp-also"
              placeholder="192.0.2.1, 2001:db8::1"
              bind:value={also}
              autocomplete="off"
              spellcheck="false"
            />
          </label>
        {/if}
        <label class="tick">
          <input
            type="checkbox"
            name="tftp-allow-write"
            bind:checked={allowWrite}
          />
          <span data-tftp-upload-limits
            >Let devices send files into the folder (never replacing one, up to {bytesText(
              offer?.maxUpload ?? 64 * 1024 * 1024,
            )} each, {bytesText(offer?.maxTotalUpload ?? 1024 * 1024 * 1024)} and
            {offer?.maxUploadFiles ?? 200} files in all)</span
          >
        </label>
        <div class="buttons">
          <button type="submit" data-tftp-start disabled={busy || !offer}
            >Start</button
          >
        </div>
      </form>
    {/if}

    {#if error}
      <p class="error" role="alert" data-tftp-error>{error}</p>
    {/if}

    {#if last}
      {#if last.ended}
        <p class="ended" data-tftp-ended={last.ended}>
          {ENDED_TEXT[last.ended]} (it listened on {last.address}).
        </p>
      {/if}
      <div class="log" data-tftp-log>
        {#if last.log.length === 0}
          <p class="empty">No request yet.</p>
        {:else}
          <table>
            <thead>
              <tr>
                <th>Time</th>
                <th>From</th>
                <th>Request</th>
                <th>File</th>
                <th>Result</th>
              </tr>
            </thead>
            <tbody>
              {#each [...last.log].reverse() as entry (entry.id)}
                <tr
                  data-tftp-log-row={entry.file}
                  data-tftp-outcome={entry.outcome.state}
                >
                  <td>{time(entry.at)}</td>
                  <td>{entry.peer}</td>
                  <td
                    >{entry.operation === "read"
                      ? "Fetch"
                      : entry.operation === "write"
                        ? "Upload"
                        : "Other"}</td
                  >
                  <td class="file">{entry.file}</td>
                  <td
                    class:bad={entry.outcome.state === "refused" ||
                      entry.outcome.state === "failed"}
                    >{outcomeText(entry.outcome)}</td
                  >
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 22;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding: 8vh var(--space-4) var(--space-4);
    background: var(--backdrop);
  }

  .panel {
    width: min(48rem, 100%);
    max-height: 84vh;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--dialog);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    overflow: hidden;
    font-size: var(--text-sm);
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
  }

  .lead,
  .note,
  .empty {
    color: var(--muted);
  }

  .summary,
  form {
    display: grid;
    gap: var(--space-1-5);
  }

  .path,
  .file {
    overflow-wrap: anywhere;
  }

  .row,
  .fields,
  .buttons {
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

  .buttons {
    justify-content: flex-end;
  }

  .danger {
    color: var(--danger);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .ended {
    color: var(--muted);
  }

  .log {
    min-height: 0;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .log .empty {
    padding: var(--space-2);
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-xs);
  }

  th,
  td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }

  th {
    position: sticky;
    top: 0;
    background: var(--dialog);
    color: var(--muted);
    font-weight: var(--weight-semibold);
  }

  td.bad {
    color: var(--danger);
  }
</style>
