<script lang="ts">
  // The Logins side view: the open workspace's credential profiles
  // (no secrets shown), the names of its secrets and where both are kept
  // (the keychain, or the vault and its state). Profiles the workspace
  // names that are not stored here stand out and are set up in place.
  // Every form opens in the view itself, in place of the lists; Escape or
  // Cancel goes back to them.
  import { timeOfDay } from "./when";
  import KeyRound from "@lucide/svelte/icons/key-round";
  import Lock from "@lucide/svelte/icons/lock";
  import LockOpen from "@lucide/svelte/icons/lock-open";
  import Pencil from "@lucide/svelte/icons/pencil";
  import Plus from "@lucide/svelte/icons/plus";
  import Settings from "@lucide/svelte/icons/settings";
  import Trash from "@lucide/svelte/icons/trash";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
  import IconButton from "./IconButton.svelte";
  import { onMount } from "svelte";
  import AgentDecisions from "./AgentDecisions.svelte";
  import {
    agentRequests,
    askedFor,
    onAgentRequest,
    outcome,
    programName,
    type AgentRequest,
    type ProfileSummary,
  } from "./credentials";
  import { inventory, workspaceHere } from "./inventory.svelte";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { openSettings } from "./views";
  import { onlyTheVault } from "./policy.svelte";
  import ProfileForm from "./ProfileForm.svelte";
  import {
    deleteProfile,
    deleteSecret,
    followProfiles,
    markProxyLogin,
    profiles,
    refreshProfiles,
  } from "./profiles.svelte";
  import SecretForm from "./SecretForm.svelte";
  import { managerTitle, type SecretReference } from "./secretManagers";

  /** What the view shows: the lists, or a form for one profile or secret. */
  type Mode =
    | { kind: "list" }
    /** `profile` null creates one; `name` sets up a missing one. */
    | { kind: "edit"; profile: ProfileSummary | null; name?: string }
    | { kind: "delete"; name: string }
    /** `name` null adds a secret; else its value is replaced. */
    | { kind: "secret"; name: string | null }
    | { kind: "deleteSecret"; name: string };

  /** The workspace whose profiles and secrets these are (#518): the view
   * is shown afresh for another one, its open form with it. */
  const here = workspaceHere();

  let mode = $state<Mode>({ kind: "list" });
  /** What the form open is headed; null for the lists. */
  const heading = $derived.by(() => {
    switch (mode.kind) {
      case "list":
        return null;
      case "edit":
        return mode.profile
          ? `Edit ${mode.profile.name}`
          : mode.name
            ? `Set up ${mode.name}`
            : "New credential profile";
      case "secret":
        return mode.name ? `Replace the value of ${mode.name}` : "New secret";
      default:
        return `Delete ${mode.name}`;
    }
  });
  /** Whether something was typed or chosen in the form open. */
  let typed = $state(false);
  $effect.pre(() => {
    void mode;
    typed = false;
  });
  closesWithWorkspace(
    () => heading && `“${heading}” in Logins`,
    () => typed,
  );
  /** What the credential agent was asked lately (#95), newest first. */
  let asked = $state<AgentRequest[]>([]);
  /** How many of them the list shows. */
  const ASKED_SHOWN = 20;

  /** What handed something out, and what did not, newest first: kept
   * apart by the core so that the second never pushes out the first. What
   * jobs' scripts asked of open sessions (#484) is apart from both for the
   * same reason: a script may use many. */
  const ofSessions = (request: AgentRequest) =>
    request.kind === "session" && !request.outside;
  const others = $derived(asked.filter((request) => !ofSessions(request)));
  const handedOut = $derived(others.filter((request) => request.found));
  const gotNothing = $derived(others.filter((request) => !request.found));
  const sessions = $derived(asked.filter(ofSessions));
  const letIn = $derived(sessions.filter((request) => request.found));
  const notLetIn = $derived(sessions.filter((request) => !request.found));

  function reloadAsked() {
    agentRequests().then(
      (requests) => (asked = requests),
      () => {},
    );
  }

  onMount(() => {
    // Opened, the view shows the profiles as they are now, and keeps up
    // with changes the core makes on its own (#121: a session saving a
    // key's passphrase in its profile).
    if (inventory.workspace) void refreshProfiles();
    void followProfiles();
    reloadAsked();
    const stop = onAgentRequest(reloadAsked);
    return () => void stop.then((unlisten) => unlisten());
  });

  function when(request: AgentRequest): string {
    return timeOfDay(new Date(request.atMs));
  }
  let error = $state<string | null>(null);

  const workspace = $derived(inventory.workspace);
  const view = $derived(profiles.view);
  const vault = $derived(profiles.vault);

  function describe(profile: ProfileSummary): string {
    const from = (reference: SecretReference | null | undefined) =>
      reference ? ` in ${managerTitle(reference.manager)}` : "";
    const secret = from(profile.managed?.secret);
    const login =
      profile.auth.kind === "password"
        ? `password${secret}`
        : profile.auth.kind === "agent"
          ? profile.auth.key
            ? `SSH agent, ${profile.auth.only_this_key ? "only " : ""}key ${profile.auth.key}`
            : "SSH agent"
          : `key ${profile.auth.key_file}${secret ? `, passphrase${secret}` : ""}`;
    const enable = profile.has_enable_secret
      ? `, enable secret${from(profile.managed?.enable_secret)}`
      : "";
    return `${profile.username}, ${login}${enable}`;
  }

  function show(next: Mode) {
    error = null;
    mode = next;
  }

  const list = () => (mode = { kind: "list" });

  /** Waits for `deleting`, asked for in the question shown now; a form
   * opened meanwhile stays. */
  async function deleted(deleting: Promise<string | null>) {
    const question = mode;
    const failed = await deleting;
    if (mode === question) list();
    if (failed !== null || mode.kind === "list") error = failed;
  }
  const remove = (name: string) => deleted(deleteProfile(here, name));
  const removeSecret = (name: string) => deleted(deleteSecret(here, name));

  /** Whether the secret `name` is marked as a proxy login (#344). */
  const proxyLogin = (name: string) =>
    view.proxy_logins.some(
      (marked) => marked.toLowerCase() === name.toLowerCase(),
    );

  async function markProxy(name: string, box: HTMLInputElement) {
    error = await markProxyLogin(here, name, box.checked);
    // Not saved: it is as it was.
    if (error !== null) box.checked = proxyLogin(name);
  }

  // Escape inside a form goes back to the lists (a form's own Escape, such
  // as the vault's inside the profile form, stops it first).
  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && mode.kind !== "list") {
      event.stopPropagation();
      list();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="credentials" data-credentials data-mode={mode.kind} {onkeydown}>
  <header data-window-bar data-tauri-drag-region="deep">
    <h2>Logins</h2>
    <IconButton
      icon={Plus}
      data-profile-new
      label="New credential profile"
      title="New credential profile, kept on this computer"
      disabled={!workspace}
      onclick={() => show({ kind: "edit", profile: null })}
    />
  </header>

  {#if !workspace}
    <p class="hint" data-needs-workspace>
      Credential profiles belong to a workspace: open or create one to see them
      here.
    </p>
  {:else if mode.kind === "edit"}
    <div class="form" oninput={() => (typed = true)}>
      <h3 class="title" data-credentials-form="profile">{heading}</h3>
      {#key mode}
        <ProfileForm
          workspace={here}
          profile={mode.profile}
          fixedName={mode.name}
          confirm="Save"
          onsaved={list}
          onpicked={() => (typed = true)}
          oncancel={list}
        />
      {/key}
    </div>
  {:else if mode.kind === "secret"}
    <div class="form" oninput={() => (typed = true)}>
      <h3 class="title" data-credentials-form="secret">{heading}</h3>
      {#key mode}
        <SecretForm
          workspace={here}
          replacing={mode.name}
          onsaved={list}
          oncancel={list}
        />
      {/key}
    </div>
  {:else if mode.kind === "delete" || mode.kind === "deleteSecret"}
    {@const name = mode.name}
    {@const secret = mode.kind === "deleteSecret"}
    <div class="form" data-credentials-confirm={secret ? "secret" : "profile"}>
      <h3 class="title">{heading}</h3>
      <p class="hint">
        {secret
          ? `Delete the secret ${name} and its value from this computer?`
          : `Delete the profile ${name} and its secrets from this computer? Hosts that use it will ask for it again.`}
      </p>
      <div class="actions">
        <button onclick={list}>Cancel</button>
        <!-- svelte-ignore a11y_autofocus -->
        <button
          class="danger"
          autofocus
          data-profile-action={secret ? undefined : "delete"}
          data-secret-action={secret ? "delete" : undefined}
          onclick={() => (secret ? removeSecret(name) : remove(name))}
          >Delete</button
        >
      </div>
    </div>
  {:else}
    <div class="body">
      <div class="vault" data-credentials-vault={vault ?? ""}>
        <span class="vault-icon" aria-hidden="true">
          {#if vault === "unlocked"}
            <LockOpen size={14} />
          {:else if vault === "locked"}
            <Lock size={14} />
          {:else}
            <KeyRound size={14} />
          {/if}
        </span>
        <span class="vault-text">
          {#if vault === "unlocked"}
            Kept in the vault, unlocked.
          {:else if vault === "locked"}
            Kept in the vault, which is locked.
          {:else if view.needs_vault && view.no_keychain}
            No keychain here and the vault is off.
          {:else if view.needs_vault}
            In this computer's keychain and not used. {onlyTheVault() ??
              "The vault is needed"}, and it is off.
          {:else}
            Kept in this computer's keychain; the vault is off.
          {/if}
        </span>
        <IconButton
          icon={Settings}
          size="compact"
          data-open-vault
          label="The vault, in Settings"
          title="The vault, in Settings"
          onclick={() => openSettings("vault")}
        />
      </div>
      {#if view.no_keychain}
        <p class="note" data-profiles-no-keychain>
          No keychain is available here ({view.no_keychain}), so profiles and
          secrets are kept only in the vault.
        </p>
      {/if}
      {#if view.needs_vault}
        <p class="note" data-profiles-needs-vault>
          The vault is off, so nothing can be saved yet. Turn it on in Settings,
          Vault; saving a profile offers it too.
        </p>
      {/if}
      {#if profiles.error}
        <p class="error" role="alert">{profiles.error}</p>
      {/if}
      {#if error}
        <p class="error" role="alert">{error}</p>
      {/if}

      <h3>
        Profiles
        {#if view.profiles.length > 0}<span class="count"
            >{view.profiles.length}</span
          >{/if}
      </h3>
      {#if view.profiles.length === 0 && view.missing.length === 0}
        <div class="empty" data-profiles-empty>
          <p>
            A credential profile is a login (a username with a password, a key
            or the SSH agent), kept on this computer, never in the workspace's
            files. A host uses the one named in the Credential profile setting
            of its details, or of its folder's for every host in it.
          </p>
          <button
            data-profile-first
            onclick={() => show({ kind: "edit", profile: null })}
            ><Plus size={14} aria-hidden="true" /> New profile</button
          >
        </div>
      {:else}
        <ul data-profiles>
          {#each view.missing as name (name)}
            <li class="missing" data-profile={name} data-profile-missing>
              <TriangleAlert
                class="mark"
                size={14}
                aria-label="Not set up here"
              />
              <span class="text">
                <strong>{name}</strong>
                <small
                  >used in this workspace, not set up on this computer</small
                >
              </span>
              <button
                class="setup"
                data-profile-setup
                title={`Store the login of ${name} on this computer`}
                onclick={() => show({ kind: "edit", profile: null, name })}
                >Set up…</button
              >
            </li>
          {/each}
          {#each view.profiles as profile (profile.name)}
            <li data-profile={profile.name}>
              <span class="text">
                <strong>{profile.name}</strong>
                <small>{describe(profile)}</small>
              </span>
              <IconButton
                icon={Pencil}
                size="compact"
                data-profile-edit
                title="Edit or rename"
                label={`Edit ${profile.name}`}
                onclick={() => show({ kind: "edit", profile })}
              />
              <IconButton
                icon={Trash}
                size="compact"
                data-profile-delete
                title="Delete"
                label={`Delete ${profile.name}`}
                onclick={() => show({ kind: "delete", name: profile.name })}
              />
            </li>
          {/each}
        </ul>
        <p class="use" data-profiles-use>
          A host uses the profile named in the Credential profile setting of its
          details, or of its folder's.
        </p>
      {/if}

      <h3>
        Secrets
        {#if view.secrets.length > 0}<span class="count"
            >{view.secrets.length}</span
          >{/if}
        <IconButton
          icon={Plus}
          size="compact"
          class="add"
          data-secret-new
          label="New secret"
          title="New named secret"
          onclick={() => show({ kind: "secret", name: null })}
        />
      </h3>
      <ul data-secrets>
        {#each view.secrets as name (name)}
          {@const proxy = proxyLogin(name)}
          <li data-secret={name} data-secret-proxy-login={proxy}>
            <span class="text"
              ><strong>{name}</strong>{#if proxy}<small
                  >Proxy login: sent to the proxy a host names</small
                >{/if}</span
            >
            <label
              class="proxy"
              title="Only a secret marked as a proxy login is sent to the proxy a host's settings name. Leave tokens and keys kept for scripts unmarked."
            >
              <input
                type="checkbox"
                data-secret-proxy-toggle
                checked={proxy}
                aria-label={`${name} is a proxy login`}
                onchange={(event) => markProxy(name, event.currentTarget)}
              />
              Proxy
            </label>
            <IconButton
              icon={Pencil}
              size="compact"
              data-secret-replace
              title="Replace the value"
              label={`Replace the value of ${name}`}
              onclick={() => show({ kind: "secret", name })}
            />
            <IconButton
              icon={Trash}
              size="compact"
              data-secret-delete
              title="Delete"
              label={`Delete ${name}`}
              onclick={() => show({ kind: "deleteSecret", name })}
            />
          </li>
        {:else}
          <li class="empty-line">
            Named values (tokens, keys) for scripts and integrations. Only their
            names are shown.
          </li>
        {/each}
      </ul>

      <h3>Asked by programs</h3>
      <AgentDecisions />
      {#snippet asking(request: AgentRequest)}
        <li
          data-agent-request={request.name}
          data-agent-request-found={request.found}
          data-agent-request-refused={request.refused !== null}
          title={request.program ?? undefined}
        >
          <span class="text">
            <strong>{programName(request)}: {askedFor(request)}</strong>
            <small
              >{when(request)}, {request.job === null
                ? "outside a job"
                : request.outside
                  ? `showed the token of job ${request.job} from outside it`
                  : `job ${request.job}`}, {outcome(request)}{request.count > 1
                ? ` (${request.count} times)`
                : ""}</small
            >
          </span>
        </li>
      {/snippet}
      <ul data-agent-requests="given">
        {#each handedOut.slice(0, ASKED_SHOWN) as request, index (index)}
          {@render asking(request)}
        {:else}
          <li class="empty-line">
            What scripts and other programs were given lately: a job's script
            gets only its hosts' logins, any other program only this
            workspace's.
          </li>
        {/each}
      </ul>
      {#if gotNothing.length > 0}
        <p class="note">Got nothing (refused, or not there):</p>
        <ul data-agent-requests="nothing">
          {#each gotNothing.slice(0, ASKED_SHOWN) as request, index (index)}
            {@render asking(request)}
          {/each}
        </ul>
      {/if}
      {#if letIn.length > 0}
        <p class="note">Open sessions you let a job's script into:</p>
        <ul data-agent-requests="sessions">
          {#each letIn.slice(0, ASKED_SHOWN) as request, index (index)}
            {@render asking(request)}
          {/each}
        </ul>
      {/if}
      {#if notLetIn.length > 0}
        <p class="note">What a job's script was refused on open sessions:</p>
        <ul data-agent-requests="sessions-refused">
          {#each notLetIn.slice(0, ASKED_SHOWN) as request, index (index)}
            {@render asking(request)}
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</div>

<style>
  .credentials {
    height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    font-size: var(--text-sm);
  }

  header {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
    padding: var(--space-1-5) var(--space-1-5) var(--space-1-5) var(--space-3);
    border-bottom: 1px solid var(--border);
  }

  h2 {
    flex: 1;
    margin: 0;
    padding: var(--space-1) 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
  }

  .body,
  .form {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--space-2) 0 var(--space-3);
  }

  .form {
    display: grid;
    align-content: start;
    gap: var(--space-2);
    padding: var(--space-3);
  }

  .hint {
    margin: var(--space-2) var(--space-3);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .form .hint {
    margin: 0;
  }

  .vault {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0 var(--space-2) var(--space-1);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .vault[data-credentials-vault="unlocked"] .vault-icon {
    color: var(--accent);
  }

  .vault-icon {
    display: inline-grid;
  }

  .vault-text {
    flex: 1;
    min-width: 0;
  }

  .use {
    margin: var(--space-1) var(--space-3);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .note {
    margin: var(--space-1) var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--warning);
    border-radius: var(--radius-sm);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .error {
    margin: var(--space-1) var(--space-3);
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  h3 {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    margin: var(--space-2) var(--space-3) var(--space-0-5);
    color: var(--text);
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  h3.title {
    margin: 0;
    color: var(--text);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  h3 :global(.add) {
    margin-left: auto;
  }

  .count {
    color: var(--muted);
    font-weight: normal;
    font-variant-numeric: tabular-nums;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-2) var(--space-1) var(--space-3);
  }

  li:hover {
    background: var(--surface-raised);
  }

  li.missing {
    color: var(--warning);
  }

  li.missing strong {
    color: var(--text);
  }

  .text {
    flex: 1;
    min-width: 0;
    display: grid;
  }

  .text strong {
    font-weight: var(--weight-medium);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  small {
    color: var(--muted);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .proxy {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .setup {
    flex: none;
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .empty-line {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .empty-line:hover {
    background: none;
  }

  .empty {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-3) var(--space-2);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .empty p {
    margin: 0;
  }

  .empty button {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  .danger,
  .danger:hover:not(:disabled) {
    color: var(--on-danger);
    background: var(--danger-fill);
    border-color: var(--danger-fill);
  }
</style>
