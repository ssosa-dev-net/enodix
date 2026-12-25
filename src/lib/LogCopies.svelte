<script lang="ts">
  // Where else session logs go (#154), in the Preferences view's session
  // log section: a folder and a syslog server, both of this computer; the
  // organisation's policy may name the server (#176), which is then locked.
  // The core copies; this shows how that goes.
  import { logCopyStatus, type LogSettings } from "./logs";
  import { heldPreference, heldText } from "./policy.svelte";
  import {
    changePreferences,
    preferences,
    type Preferences,
  } from "./preferences.svelte";
  import { visible } from "./visible";
  import { pickWorkspaceFolder } from "./workspace";

  let {
    settings,
    reload,
  }: { settings: LogSettings | null; reload: () => Promise<void> } = $props();

  const current = $derived(preferences.current);
  const heldServer = $derived(heldPreference("logSyslog"));
  const server = $derived(heldText("logSyslog") ?? current.logSyslog);
  let refused = $state<string | null>(null);

  async function save(changes: Partial<Preferences>) {
    await changePreferences(changes);
    refused = preferences.error;
    await reload();
  }

  async function browse() {
    const folder = await pickWorkspaceFolder(
      "Choose the folder for copies of the session logs",
    );
    if (folder) await save({ logCopyFolder: folder });
  }

  // How the copying goes changes while this is open. Only that is asked for
  // again: the settings are read from the workspace, which can be on a share
  // that does not answer.
  const REFRESH = 3000;
  const copying = $derived(!!current.logCopyFolder || !!server);
  let copies = $derived(settings?.copies ?? null);
  $effect(() => {
    if (!copying) return;
    const timer = setInterval(async () => {
      const asked = settings;
      const now = await logCopyStatus().catch(() => null);
      // Unless they were changed meanwhile.
      if (now && asked === settings) copies = now;
    }, REFRESH);
    return () => clearInterval(timer);
  });

  const targets = $derived(
    [
      { kind: "folder", of: copies?.folder ?? null },
      { kind: "syslog", of: copies?.syslog ?? null },
    ].filter((target) => target.of !== null),
  );
</script>

<div class="copies" data-log-copies>
  <div class="fields">
    <label for="preference-log-copy-folder">Copy logs to</label>
    <span class="row">
      <input
        id="preference-log-copy-folder"
        type="text"
        name="preference-log-copy-folder"
        placeholder="No copies"
        value={current.logCopyFolder}
        title="A full path to a folder that exists, for example on a file server. Each log is copied there when its session ends."
        onchange={(event) =>
          void save({ logCopyFolder: event.currentTarget.value.trim() })}
      />
      <button type="button" data-log-copy-browse onclick={browse}
        >Browse…</button
      >
    </span>

    <label for="preference-log-syslog">Syslog server</label>
    <input
      id="preference-log-syslog"
      type="text"
      name="preference-log-syslog"
      placeholder="tls://logs.example.com:6514"
      value={server}
      disabled={heldServer !== null}
      aria-describedby={heldServer ? "held-log-syslog" : undefined}
      title="Each line of a log is sent there as it is written. tls://, tcp:// or udp://, a host, and a port if it is not the usual one."
      onchange={(event) =>
        void save({ logSyslog: event.currentTarget.value.trim() })}
    />
    {#if heldServer}
      <span></span>
      <p class="hint" id="held-log-syslog" data-held={heldServer.setting}>
        {heldServer.note}
      </p>
    {/if}
  </div>
  <p class="hint">
    Copies hold what the logs hold, secrets a device shows included. {heldServer
      ? "Your organisation chooses the server and you the folder"
      : "Only you choose where they go"}: a workspace cannot.
  </p>
  {#if refused}
    <p class="problem" role="alert" data-log-copy-refused>{refused}.</p>
  {:else if settings?.copiesProblem}
    <p class="problem" role="alert" data-log-copy-refused>
      Nothing is copied: {settings.copiesProblem}.
    </p>
  {/if}
  {#each targets as { kind, of } (kind)}
    {#if of?.warning}
      <p class="warning" data-log-copy-warning={kind}>{of.warning}.</p>
    {/if}
    {#if of?.problem}
      <p class="problem" role="alert" data-log-copy-problem={kind}>
        Copying to {of.target} does not work now: {of.problem}. It is tried
        again until it does; sessions and their logs go on.
      </p>
    {/if}
    {#if of?.leftOut}
      <p class="problem" data-log-copy-left-out={kind}>
        Not copied to {of.target}: {visible(of.leftOut)}. The other logs are;
        these are looked for again now and then.
      </p>
    {/if}
    {#if of && of.lost > 0}
      <p class="problem" data-log-copy-lost={kind}>
        {of.lost === 1 ? "1 line was" : `${of.lost} lines were`} not sent to {of.target},
        as it did not answer for too long. The log files have them.
      </p>
    {/if}
  {/each}
</div>

<style>
  .copies {
    display: grid;
    gap: var(--space-2);
  }

  p {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .fields {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }

  .fields > label {
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .row {
    display: flex;
    gap: var(--space-2);
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--danger);
  }

  .warning {
    color: var(--warning);
  }
</style>
