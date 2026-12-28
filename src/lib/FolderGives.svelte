<script lang="ts">
  // What a host put in a folder takes from it: whatever decides where the app
  // connects, through what, and which login it sends. A folder of a workspace
  // that someone else can change says all of that for a host added here.
  import { inventory } from "./inventory.svelte";
  import { visible } from "./visible";
  import {
    resolveSettings,
    type Effective,
    type EffectiveSettings,
    type Origin,
  } from "./workspace";

  interface Props {
    folder: string;
    /** Several hosts at once (an import), which may set their own. */
    several?: boolean;
  }

  let { folder, several = false }: Props = $props();

  /** The settings of `of`, or why they cannot be read. */
  let read = $state.raw<{
    of: string;
    settings?: EffectiveSettings | null;
    error?: string;
  } | null>(null);

  $effect(() => {
    const [of, workspace] = [folder, inventory.workspace];
    if (!workspace) return;
    let gone = false;
    resolveSettings(workspace.root, { kind: "folder", path: of }).then(
      (settings) => {
        if (!gone) read = { of, settings };
      },
      (error) => {
        if (!gone) read = { of, error: String(error) };
      },
    );
    return () => {
      gone = true;
    };
  });

  interface Given {
    label: string;
    value: string;
    from: string;
  }

  const CANNOT_BE_READ = "cannot be read, so nothing connects";

  function given(settings: EffectiveSettings): Given[] {
    const found: Given[] = [];
    const add = (label: string, value: unknown, origin: Origin) => {
      if (origin.kind !== "folder") return;
      const from = origin.path === "" ? "workspace" : origin.path;
      const shown =
        value === true ? "on" : value === false ? "off" : String(value);
      found.push({ label, value: visible(shown), from: visible(from) });
    };
    const setting = (label: string, applied: Effective<unknown> | null) => {
      if (applied) add(label, applied.value, applied.origin);
    };
    const s = settings;
    setting("Protocol", s.protocol);
    setting("Port", s.port);
    setting("Serial port", s.serial.port);
    setting("Credential profile", s.credential_profile);
    setting("Jump host", s.jump_host);
    if (s.unusable_jump_host)
      add("Jump host", CANNOT_BE_READ, s.unusable_jump_host);
    setting("Proxy", s.proxy);
    setting("Proxy login", s.proxy_login);
    setting("Proxy command", s.proxy_command);
    if (s.unusable_proxy) add("Proxy", CANNOT_BE_READ, s.unusable_proxy);
    setting("Legacy crypto", s.legacy_crypto);
    setting("TLS", s.telnet_tls);
    setting("CA file", s.tls_ca_file);
    setting("Agent forwarding", s.agent_forwarding);
    setting("X11 forwarding", s.x11_forwarding);
    setting("Answer login prompts", s.answer_login);
    setting("Enter enable mode", s.enter_enable);
    setting("Back up on login", s.backup_on_login);
    for (const { value, origin } of s.forwards)
      add("Port forward", `${value.name}: ${value.forward}`, origin);
    return found;
  }

  const now = $derived(read?.of === folder ? read : null);
  const list = $derived(now?.settings ? given(now.settings) : []);
</script>

{#if now?.error}
  <p class="note" role="alert" data-folder-gives="error">
    What {several ? "the hosts take" : "the host takes"} from this folder cannot be
    shown: {now.error}
  </p>
{:else if list.length > 0}
  <div class="gives" data-folder-gives={folder}>
    <p class="note">
      {several
        ? "From this folder the hosts take, unless they or a folder below it set their own:"
        : "From this folder the host takes:"}
    </p>
    <ul>
      {#each list as { label, value, from }, index (index)}
        <li data-given={label}>
          {label}: <strong>{value}</strong>
          <span class="from">from {from}</span>
        </li>
      {/each}
    </ul>
  </div>
{/if}

<style>
  .gives {
    display: grid;
    gap: var(--space-1);
  }

  .note {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
    line-height: 1.5;
  }

  ul {
    margin: 0;
    padding-left: var(--space-4);
    max-height: 8rem;
    overflow: auto;
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .from {
    color: var(--muted);
    font-size: var(--text-xs);
  }
</style>
