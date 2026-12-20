<script lang="ts">
  // The SFTP panel (#137): the form that starts the temporary SFTP server
  // (only here: no workspace or job can start it), and while it listens,
  // where it listens, the login and host keys made for this start, for
  // whom, until when, and the log of every connection, login and file.
  // The frame, the fields and the log are shared with the TFTP panel.
  import ServeFields from "./ServeFields.svelte";
  import ServerDialog from "./ServerDialog.svelte";
  import ServerLog from "./ServerLog.svelte";
  import { bytesText, checkStart, timeLeft, typedAddresses } from "./serve";
  import {
    followSftp,
    OPERATION_TEXT,
    refreshSftp,
    sftp,
    sftpExample,
    sftpListening,
    sftpOffer,
    sftpOutcomeText,
    startSftp,
    stopSftp,
    type SftpOffer,
  } from "./sftp.svelte";

  interface Props {
    onclose: () => void;
  }

  let { onclose }: Props = $props();

  let offer = $state<SftpOffer | null>(null);
  let folder = $state("");
  let address = $state("");
  let port = $state("22");
  let minutes = $state("30");
  let allowWrite = $state(false);
  let anyAddress = $state(false);
  let also = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let now = $state(Date.now());

  void followSftp();
  void refreshSftp();
  sftpOffer().then(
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

  const running = $derived(sftpListening(sftp.status) ? sftp.status : null);
  const last = $derived(sftp.status);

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
      await startSftp({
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
      await stopSftp();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }
</script>

<ServerDialog marker="sftp" title="SFTP server" {busy} {onclose}>
  {#if running}
    <section class="summary" data-sftp-running={running.address}>
      <p>
        Listening on <strong data-sftp-address>{running.address}</strong>,
        serving <span class="path">{running.folder}</span>,
        {running.allowWrite
          ? `new files allowed (up to ${bytesText(running.maxUpload)} each, ${bytesText(running.maxTotalUpload)} and ${running.maxUploadFiles} files in all, never replacing a file; ${running.uploadedFiles} taken, ${bytesText(running.uploadedBytes)})`
          : "read only"}.
      </p>
      <dl class="login">
        <dt>User name</dt>
        <dd><code data-sftp-username>{running.username}</code></dd>
        <dt>Password</dt>
        <dd><code data-sftp-password>{running.password}</code></dd>
        {#each running.hostKeys as key (key.algorithm)}
          <dt>{key.algorithm}</dt>
          <dd>
            <code data-sftp-host-key={key.algorithm}>{key.fingerprint}</code>
          </dd>
        {/each}
      </dl>
      <p class="note">
        Made for this start, never stored: the device logs in with this user
        name and password, and should show one of these host keys. For example <code
          data-sftp-example>{sftpExample(running)}</code
        >.
      </p>
      <p data-sftp-peers>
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
        Stops by itself in <span data-sftp-left>{timeLeft(running, now)}</span
        >{#if running.connections > 0}; {running.connections} connection{running.connections ===
          1
            ? ""
            : "s"} open{/if}{#if running.failedLogins > 0}; {running.failedLogins}
          logins refused{/if}{#if running.barred.length > 0}; refusing
          <span data-sftp-barred>{running.barred.join(", ")}</span> for failing to
          log in too often{/if}{#if running.dropped > 0}; {running.dropped}
          connections closed for coming too fast or too many{/if}{#if running.notAllowed > 0};
          {running.notAllowed}
          from addresses not allowed, closed unanswered{/if}{#if running.partialsLeft.length > 0};
          left from an earlier run, not deleted:
          <span data-sftp-partials-left>{running.partialsLeft.join(", ")}</span
          >{/if}.
      </p>
      <div class="buttons">
        <button
          type="button"
          class="danger"
          data-sftp-panel-stop
          disabled={busy}
          onclick={stop}>Stop the server</button
        >
      </div>
    </section>
  {:else}
    <form data-sftp-form onsubmit={start}>
      <p class="lead">
        Serves one folder to devices that copy files over SFTP (an image, a
        config), until you stop it or its time is up. Each start makes a new
        user name, password and host keys, shown here once it listens. Only file
        transfer is served: no shell, no command, no forwarding. It opens a port
        on the network: Windows may ask whether to let this app use it.
      </p>
      <ServeFields
        marker="sftp"
        name="SFTP"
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
          name="sftp-allow-write"
          bind:checked={allowWrite}
        />
        <span data-sftp-upload-limits
          >Let devices send new files into the folder (never replacing, renaming
          or removing one, up to {bytesText(
            offer?.maxUpload ?? 64 * 1024 * 1024,
          )} each, {bytesText(offer?.maxTotalUpload ?? 1024 * 1024 * 1024)} and
          {offer?.maxUploadFiles ?? 200} files in all)</span
        >
      </label>
      <div class="buttons">
        <button type="submit" data-sftp-start disabled={busy || !offer}
          >Start</button
        >
      </div>
    </form>
  {/if}

  {#if error}
    <p class="error" role="alert" data-sftp-error>{error}</p>
  {/if}

  {#if last}
    <ServerLog
      marker="sftp"
      {last}
      operation={(entry) => OPERATION_TEXT[entry.operation]}
      outcome={(entry) => sftpOutcomeText(entry.outcome)}
      empty="No connection yet."
    />
  {/if}
</ServerDialog>

<style>
  p {
    margin: 0;
  }

  .lead,
  .note {
    color: var(--muted);
  }

  .summary,
  form {
    display: grid;
    gap: var(--space-1-5);
  }

  .path,
  code {
    overflow-wrap: anywhere;
  }

  code {
    font-family: var(--font-mono);
    user-select: all;
  }

  .login {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-1) var(--space-2);
    margin: 0;
  }

  .login dt {
    color: var(--muted);
  }

  .login dd {
    margin: 0;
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
