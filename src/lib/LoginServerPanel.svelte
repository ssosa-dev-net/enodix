<script
  lang="ts"
  generics="Status extends LoginServerStatus, Offer extends LoginServerOffer"
>
  // The panel of a temporary server that devices log in to (#137), SFTP or
  // FTP: the form that starts it (only here: no workspace or job can), and
  // while it listens, where it listens, the login made for this start, for
  // whom, until when, and the log of every connection, login and file.
  // What is only one server's comes as text from `SftpPanel` and
  // `FtpPanel`. The frame, the fields and the log are the TFTP panel's too.
  import ServeFields from "./ServeFields.svelte";
  import ServerDialog from "./ServerDialog.svelte";
  import ServerLog from "./ServerLog.svelte";
  import { policyRule } from "./policy.svelte";
  import {
    bytesText,
    checkStart,
    OPERATION_TEXT,
    timeLeft,
    typedAddresses,
    type LoginServerLogEntry,
    type LoginServerOffer,
    type LoginServerStart,
    type LoginServerStatus,
  } from "./serve";

  interface Props {
    /** The markers' prefix. */
    marker: "sftp" | "ftp";
    /** The server's name in words. */
    name: string;
    /** What the form says of the server. */
    lead: string;
    /** What the user must know before and while it runs. */
    warning?: string;
    /** The server, running or the last one stopped; null: none yet. */
    last: Status | null;
    /** Follows the server (once per window). */
    follow: () => unknown;
    /** Asks for its state again. */
    refresh: () => unknown;
    askOffer: () => Promise<Offer>;
    onstart: (start: LoginServerStart) => Promise<unknown>;
    onstop: () => Promise<void>;
    /** What is shown below the user name and password: a label, a value
     * and its markers. */
    rows: (
      running: Status,
    ) => { label: string; value: string; mark: Record<string, string> }[];
    /** What to do with the login. */
    note: string;
    /** The address to give the device. */
    example: (running: Status) => string;
    /** What else its counts say (`; 2 ...`). */
    counts?: (running: Status) => string;
    /** The "Result" column's text of a line of the log. */
    outcome: (entry: LoginServerLogEntry) => string;
    onclose: () => void;
  }

  let {
    marker,
    name,
    lead,
    warning,
    last,
    follow,
    refresh,
    askOffer,
    onstart,
    onstop,
    rows,
    note,
    example,
    counts,
    outcome,
    onclose,
  }: Props = $props();

  let offer = $state<Offer | null>(null);
  let folder = $state("");
  let address = $state("");
  let port = $state("");
  let minutes = $state("30");
  let allowWrite = $state(false);
  let anyAddress = $state(false);
  let also = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let now = $state(Date.now());

  $effect(() => {
    void follow();
    void refresh();
    askOffer().then(
      (offered) => {
        offer = offered;
        address = offered.suggested ?? offered.addresses[0]?.address ?? "";
        port = String(offered.port);
        minutes = String(offered.minutes);
      },
      (reason) => (error = String(reason)),
    );
    const timer = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(timer);
  });

  const running = $derived(last !== null && last.ended === null ? last : null);

  /** A `data-<marker>-<what>` attribute, to spread. */
  function mark(what: string, value = ""): Record<string, string> {
    return { [`data-${marker}-${what}`]: value };
  }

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
      await onstart({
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
      await onstop();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
  }
</script>

<ServerDialog {marker} title={`${name} server`} {busy} {onclose}>
  {#if warning}
    <p class="warning" {...mark("warning")}>{warning}</p>
  {/if}
  {#if running}
    <section class="summary" {...mark("running", running.address)}>
      <p>
        Listening on <strong {...mark("address")}>{running.address}</strong>,
        serving <span class="path">{running.folder}</span>,
        {running.allowWrite
          ? `new files allowed (up to ${bytesText(running.maxUpload)} each, ${bytesText(running.maxTotalUpload)} and ${running.maxUploadFiles} files in all, never replacing a file; ${running.uploadedFiles} taken, ${bytesText(running.uploadedBytes)})`
          : "read only"}.
      </p>
      <dl class="login">
        <dt>User name</dt>
        <dd><code {...mark("username")}>{running.username}</code></dd>
        <dt>Password</dt>
        <dd><code {...mark("password")}>{running.password}</code></dd>
        {#each rows(running) as row (row.label)}
          <dt>{row.label}</dt>
          <dd><code {...row.mark}>{row.value}</code></dd>
        {/each}
      </dl>
      <p class="note">
        {note} For example <code {...mark("example")}>{example(running)}</code>.
      </p>
      <p {...mark("peers")}>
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
        Stops by itself in <span {...mark("left")}
          >{timeLeft(running, now)}</span
        >{#if running.connections > 0}; {running.connections} connection{running.connections ===
          1
            ? ""
            : "s"} open{/if}{#if running.failedLogins > 0}; {running.failedLogins}
          logins refused{/if}{#if running.barred.length > 0}; refusing
          <span {...mark("barred")}>{running.barred.join(", ")}</span> for failing
          to log in too often{/if}{#if running.dropped > 0}; {running.dropped}
          connections closed for coming too fast or too many{/if}{#if running.notAllowed > 0};
          {running.notAllowed}
          from addresses not allowed, closed unanswered{/if}{counts?.(
          running,
        ) ?? ""}{#if running.partialsLeft.length > 0}; left from an earlier run,
          not deleted:
          <span {...mark("partials-left")}
            >{running.partialsLeft.join(", ")}</span
          >{/if}.
      </p>
      <div class="buttons">
        <button
          type="button"
          class="danger"
          {...mark("panel-stop")}
          disabled={busy}
          onclick={stop}>Stop the server</button
        >
      </div>
    </section>
  {:else}
    <form {...mark("form")} onsubmit={start}>
      <p class="lead">{lead}</p>
      <ServeFields
        {marker}
        {name}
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
          name={`${marker}-allow-write`}
          bind:checked={allowWrite}
        />
        <span {...mark("upload-limits")}
          >Let devices send new files into the folder (never replacing, renaming
          or removing one, up to {bytesText(
            offer?.maxUpload ?? 64 * 1024 * 1024,
          )} each, {bytesText(offer?.maxTotalUpload ?? 1024 * 1024 * 1024)} and
          {offer?.maxUploadFiles ?? 200} files in all)</span
        >
      </label>
      <div class="buttons">
        <button
          type="submit"
          {...mark("start")}
          disabled={busy ||
            !offer ||
            policyRule("temporary_servers") === "forbidden"}>Start</button
        >
      </div>
    </form>
  {/if}

  {#if error}
    <p class="error" role="alert" {...mark("error")}>{error}</p>
  {/if}

  {#if last}
    <ServerLog
      {marker}
      {last}
      operation={(entry) => OPERATION_TEXT[entry.operation]}
      {outcome}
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

  .warning {
    color: var(--warning);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
