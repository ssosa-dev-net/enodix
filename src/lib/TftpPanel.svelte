<script lang="ts">
  // The TFTP panel (#137): the form that starts the temporary TFTP server
  // (only here: no workspace or job can start it), and while it listens,
  // where it listens, for whom, until when, and the log of every request.
  // The frame, the fields and the log are shared with the SFTP panel.
  import ServeFields from "./ServeFields.svelte";
  import ServerDialog from "./ServerDialog.svelte";
  import ServerLog from "./ServerLog.svelte";
  import { policyRule } from "./policy.svelte";
  import { checkStart } from "./serve";
  import {
    bytesText,
    followTftp,
    listening,
    outcomeText,
    refreshTftp,
    startTftp,
    stopTftp,
    tftp,
    tftpOffer,
    timeLeft,
    typedAddresses,
    type TftpLogEntry,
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

  async function start(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    const checked = checkStart(folder, port, minutes, offer?.maxMinutes ?? 120);
    if ("error" in checked) {
      error = checked.error;
      return;
    }
    busy = true;
    error = null;
    try {
      await startTftp({
        folder: folder.trim(),
        address,
        port: checked.port,
        minutes: checked.minutes,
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

  function operation(entry: TftpLogEntry): string {
    return entry.operation === "read"
      ? "Fetch"
      : entry.operation === "write"
        ? "Upload"
        : "Other";
  }
</script>

<ServerDialog marker="tftp" title="TFTP server" {busy} {onclose}>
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
          Answers the devices of open sessions reached straight: none now, so no
          one.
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
          <span data-tftp-partials-left>{running.partialsLeft.join(", ")}</span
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
        network. The firewall of this computer may ask whether to let the app
        use it, or must be told to.
      </p>
      <ServeFields
        marker="tftp"
        name="TFTP"
        {offer}
        bind:folder
        bind:address
        bind:port
        bind:minutes
        bind:anyAddress
        bind:also
      />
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
        <button
          type="submit"
          data-tftp-start
          disabled={busy ||
            !offer ||
            policyRule("temporary_servers") === "forbidden"}>Start</button
        >
      </div>
    </form>
  {/if}

  {#if error}
    <p class="error" role="alert" data-tftp-error>{error}</p>
  {/if}

  {#if last}
    <ServerLog
      marker="tftp"
      {last}
      {operation}
      outcome={(entry) => outcomeText(entry.outcome)}
      empty="No request yet."
    />
  {/if}
</ServerDialog>

<style>
  p {
    margin: 0;
  }

  .lead {
    color: var(--muted);
  }

  .summary,
  form {
    display: grid;
    gap: var(--space-1-5);
  }

  .path {
    overflow-wrap: anywhere;
  }

  .buttons {
    display: flex;
    gap: var(--space-1-5);
    justify-content: flex-end;
  }

  .tick {
    display: flex;
    gap: var(--space-1-5);
    align-items: center;
  }

  .danger {
    color: var(--danger);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
