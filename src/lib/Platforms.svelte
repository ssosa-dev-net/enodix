<script lang="ts">
  // The open workspace's platform definitions, in their tab (#72; one at a
  // time), so a prompt pattern can be edited next to a live terminal.
  import { tick } from "svelte";
  import { approvalsChanged } from "./approvals.svelte";
  import {
    deletePlatform,
    inventory,
    savePlatform,
    workspaceHere,
  } from "./inventory.svelte";
  import ChangedOnDisk from "./ChangedOnDisk.svelte";
  import { giveToView } from "./keys";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { followOnDisk } from "./onDisk.svelte";
  import { visible } from "./visible";
  import {
    sameName,
    UNVERIFIED,
    type ListedPlatform,
    type PlatformDefinition,
    type SavedPlatform,
  } from "./workspace";

  interface Props {
    /** Closes the tab. */
    onclose: () => void;
  }

  let { onclose }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const platforms = $derived(inventory.workspace?.platforms ?? []);

  /** The text fields of a definition, in form order. */
  type Field =
    | "disablePaging"
    | "privilegeCommand"
    | "privilegePrompt"
    | "showConfig"
    | "ignoredLines"
    | "errorPatterns"
    | "pagerPattern"
    | "quietTimeout"
    | "commandTimeout"
    | "checksumCommand"
    | "checksumAlgorithm"
    | "fileFolder"
    | "guardedCommands"
    | "usernamePrompt"
    | "passwordPrompt"
    | "logoutCommand"
    | "freeSpaceCommand"
    | "secretPatterns"
    | "configEnd"
    | "configMinLines";
  const FIELDS: readonly {
    key: Field;
    id: string;
    label: string;
    /** Shown in the code font (a pattern or a path). */
    mono: boolean;
    placeholder?: string;
    /** A line under the field saying what it is for. */
    note?: string;
  }[] = [
    {
      key: "disablePaging",
      id: "disable-paging",
      label: "Disable paging",
      mono: false,
    },
    {
      key: "privilegeCommand",
      id: "privilege-command",
      label: "Privilege command",
      mono: false,
    },
    {
      key: "privilegePrompt",
      id: "privilege-prompt",
      label: "Privilege password prompt",
      mono: true,
    },
    {
      key: "showConfig",
      id: "show-config",
      label: "Show config",
      mono: false,
    },
    {
      key: "ignoredLines",
      id: "ignored-lines",
      label: "Ignored lines",
      mono: true,
    },
    {
      key: "errorPatterns",
      id: "error-patterns",
      label: "Error patterns",
      mono: true,
      placeholder: "optional, e.g. ^% ",
      note: "Output lines in which the device reports a refused command. A snippet job stops a host at the first such line, unless the job carries on after errors. A config backup whose answer begins or ends with one keeps nothing.",
    },
    {
      key: "pagerPattern",
      id: "pager-pattern",
      label: "Pager",
      mono: true,
      placeholder: "optional, e.g. --More--",
      note: "The whole last line of a pager waiting for a key. A job, and a snippet with steps, answers it with a space and keeps nothing of it; blank: pagers are not answered.",
    },
    {
      key: "quietTimeout",
      id: "quiet-timeout",
      label: "Quiet time (seconds)",
      mono: false,
      placeholder: "optional, default 60",
      note: "How long a host may stay quiet without its prompt before a job fails it, unless the job sets its own.",
    },
    {
      key: "commandTimeout",
      id: "command-timeout",
      label: "Longest command (seconds)",
      mono: false,
      placeholder: "optional, default 1800",
      note: "How long one command may go on showing output without getting back to the prompt, unless the job sets its own.",
    },
    {
      key: "checksumCommand",
      id: "checksum-command",
      label: "Checksum command",
      mono: false,
      placeholder: "optional, e.g. verify /md5 {path}",
      note: "Run on the device after an upload, with {path} where the file goes (put in quoted as SCP quotes a path), to compare its checksum with the file's. Blank: uploads are not checked on this platform.",
    },
    {
      key: "checksumAlgorithm",
      id: "checksum-algorithm",
      label: "Checksum it prints",
      mono: false,
      placeholder: "md5 or sha256, default md5",
      note: "Which checksum that command prints: the answer is read for the one run of hexadecimal digits of that length.",
    },
    {
      key: "fileFolder",
      id: "file-folder",
      label: "File folder",
      mono: true,
      placeholder: "optional, e.g. flash: or /mnt/flash",
      note: "Where files belong on the device, with the path written as the device writes it (flash:, /mnt/flash).",
    },
    {
      key: "guardedCommands",
      id: "guarded-commands",
      label: "Guarded commands",
      mono: true,
      placeholder: "optional, e.g. sys[tem] res[et], clear all",
      note: "Commands that ask before a paste, a snippet or the command window sends them, on top of those the app always guards (reload, write erase and the like), which cannot be removed. Separate them with commas; the part in brackets may be left out, and <number> stands for a number.",
    },
    {
      key: "usernamePrompt",
      id: "username-prompt",
      label: "Username question",
      mono: true,
      placeholder: "optional, default (user ?name|login|user)\\s*:",
      note: "The whole last line of a telnet or serial login asking for the username, answered from the credential profile when the host's settings say so.",
    },
    {
      key: "passwordPrompt",
      id: "password-prompt",
      label: "Password question",
      mono: true,
      placeholder: "optional, default password\\s*:",
      note: "The same for the password question. A line with more after it is never taken for it.",
    },
    {
      key: "logoutCommand",
      id: "logout-command",
      label: "Logout command",
      mono: true,
      placeholder: "optional, built in: exit on ios, eos and nxos",
      note: "Sent at the end of a job on a host reached on a serial console: closing the port does not log out of the console. Left blank, the built-in platforms ios, eos and nxos use exit (to clear it, write logout_command: '' in the platforms file); with none, the job says it left the console logged in.",
    },
    {
      key: "freeSpaceCommand",
      id: "free-space-command",
      label: "Free space command",
      mono: true,
      placeholder: "optional, built in: dir {folder} on ios and nxos",
      note: "Lists a folder with the bytes free there, with {folder} where the folder goes: run before a job sends a file to a device whose SFTP does not say it. The answer must hold a line like 1234 bytes free. Left blank, the built-in platforms ios and nxos use dir {folder} (to clear it, write free_space_command: '' in the platforms file); with none, the job says that it does not know.",
    },
    {
      key: "secretPatterns",
      id: "secret-patterns",
      label: "Secret patterns",
      mono: true,
      placeholder: "optional, e.g. auth-token (\\S+)",
      note: "More secrets to mask when a configuration leaves the app masked (the git store, a masked copy): on every line, the text of the first group in brackets, or the whole match, becomes <masked>. Only adds to the built-in rules.",
    },
    {
      key: "configEnd",
      id: "config-end",
      label: "End of a configuration",
      mono: true,
      placeholder: "optional, e.g. ^end$",
      note: "A pattern for the last line of a whole configuration. A config backup that ends with another line was cut short, or is no configuration: it fails and keeps nothing. Blank: not checked.",
    },
    {
      key: "configMinLines",
      id: "config-min-lines",
      label: "Least configuration lines",
      mono: false,
      placeholder: "optional, e.g. 6",
      note: "For a platform whose configurations end with no line of their own: a config backup with fewer lines fails and keeps nothing.",
    },
  ];

  /** A new definition's form as it opens. */
  const NEW: PlatformDefinition = {
    name: "",
    otherNames: [],
    prompt: "",
    disablePaging: null,
    privilegeCommand: null,
    privilegePrompt: null,
    showConfig: null,
    ignoredLines: null,
    errorPatterns: null,
    pagerPattern: null,
    quietTimeout: null,
    commandTimeout: null,
    checksumCommand: null,
    checksumAlgorithm: null,
    fileFolder: null,
    guardedCommands: null,
  };

  /** A definition as the form edits it: every value as text. */
  interface Form {
    name: string;
    otherNames: string;
    prompt: string;
    values: Record<Field, string>;
  }

  /** The definition being edited (`opened`: the one the form was filled from,
   * whatever a live reload lists since; null for a new one). `shown` is the
   * one it is saved over: another one than `opened` once the user kept their
   * own over a changed file (#521), null for a new one. */
  let editing = $state<{
    opened: PlatformDefinition | null;
    shown: PlatformDefinition | null;
    builtIn: boolean;
    form: Form;
  } | null>(null);
  const edited = () =>
    editing !== null &&
    JSON.stringify(fromForm(editing.form)) !==
      JSON.stringify(fromForm(toForm(editing.shown ?? NEW)));
  closesWithWorkspace(
    () =>
      editing === null
        ? null
        : `the form for ${
            editing.opened === null
              ? "a new platform"
              : `the platform ${editing.opened.name}`
          }`,
    edited,
    "platforms",
  );
  let error = $state<string | null>(null);
  let saving = $state(false);
  let view: HTMLElement | undefined;
  /** The last save, and whether it approved the definition (#212). */
  let saved = $state<{ name: string; result: SavedPlatform } | null>(null);

  const SOURCES: Record<ListedPlatform["source"], string> = {
    builtIn: "built in",
    changed: "built in, changed",
    workspace: "workspace",
  };

  function toForm(definition: PlatformDefinition): Form {
    return {
      name: definition.name,
      otherNames: definition.otherNames.join(", "),
      prompt: definition.prompt,
      values: {
        disablePaging: definition.disablePaging ?? "",
        privilegeCommand: definition.privilegeCommand ?? "",
        privilegePrompt: definition.privilegePrompt ?? "",
        showConfig: definition.showConfig ?? "",
        ignoredLines: definition.ignoredLines ?? "",
        errorPatterns: definition.errorPatterns ?? "",
        pagerPattern: definition.pagerPattern ?? "",
        quietTimeout: definition.quietTimeout ?? "",
        commandTimeout: definition.commandTimeout ?? "",
        checksumCommand: definition.checksumCommand ?? "",
        checksumAlgorithm: definition.checksumAlgorithm ?? "",
        fileFolder: definition.fileFolder ?? "",
        guardedCommands: (definition.guardedCommands ?? "")
          .split(/\r?\n/)
          .filter((line) => line.trim() !== "")
          .join(", "),
        usernamePrompt: definition.usernamePrompt ?? "",
        passwordPrompt: definition.passwordPrompt ?? "",
        logoutCommand: definition.logoutCommand ?? "",
        freeSpaceCommand: definition.freeSpaceCommand ?? "",
        secretPatterns: definition.secretPatterns ?? "",
        configEnd: definition.configEnd ?? "",
        configMinLines: definition.configMinLines ?? "",
      },
    };
  }

  function fromForm(form: Form): PlatformDefinition {
    const value = (text: string) => (text.trim() === "" ? null : text);
    return {
      name: form.name,
      otherNames: form.otherNames
        .split(",")
        .map((name) => name.trim())
        .filter((name) => name !== ""),
      prompt: form.prompt,
      disablePaging: value(form.values.disablePaging),
      privilegeCommand: value(form.values.privilegeCommand),
      privilegePrompt: value(form.values.privilegePrompt),
      showConfig: value(form.values.showConfig),
      ignoredLines: value(form.values.ignoredLines),
      errorPatterns: value(form.values.errorPatterns),
      pagerPattern: value(form.values.pagerPattern),
      quietTimeout: value(form.values.quietTimeout),
      commandTimeout: value(form.values.commandTimeout),
      checksumCommand: value(form.values.checksumCommand),
      checksumAlgorithm: value(form.values.checksumAlgorithm),
      fileFolder: value(form.values.fileFolder),
      guardedCommands: value(form.values.guardedCommands),
      usernamePrompt: value(form.values.usernamePrompt),
      passwordPrompt: value(form.values.passwordPrompt),
      logoutCommand: value(form.values.logoutCommand),
      freeSpaceCommand: value(form.values.freeSpaceCommand),
      secretPatterns: value(form.values.secretPatterns),
      configEnd: value(form.values.configEnd),
      configMinLines: value(form.values.configMinLines),
    };
  }

  const listedAs = (name: string) =>
    platforms.find((listed) => sameName(listed.definition.name, name)) ?? null;

  const disk = followOnDisk<PlatformDefinition>({
    shown: () => editing?.shown ?? null,
    listed: (name) => listedAs(name)?.definition ?? null,
    mine: () => editing && fromForm(editing.form),
    edited: () => !!editing?.shown && edited(),
    saving: () => saving,
    keep(now) {
      if (editing) editing.shown = now;
      error = null;
    },
    take(now) {
      if (!editing) return;
      if (now === null) return cancel();
      editing.opened = editing.shown = now;
      editing.form = toForm(now);
      error = null;
    },
  });
  /** The definition on disk while the user is to choose (#521). */
  const other = $derived(editing ? disk.other : null);
  /** What differs between the two, by the form's names. */
  const otherValues = $derived.by(() => {
    if (!editing || !other?.now) return [];
    const [mine, theirs] = [toForm(fromForm(editing.form)), toForm(other.now)];
    return [
      { label: "Name", mine: mine.name, theirs: theirs.name },
      {
        label: "Other names",
        mine: mine.otherNames,
        theirs: theirs.otherNames,
      },
      { label: "Prompt", mine: mine.prompt, theirs: theirs.prompt },
      ...FIELDS.map(({ key, label }) => ({
        label,
        mine: mine.values[key],
        theirs: theirs.values[key],
      })),
    ]
      .filter((value) => value.mine !== value.theirs)
      .map(({ label, mine, theirs }) => ({
        label,
        mine: mine || "not set",
        theirs: theirs || "not set",
      }));
  });

  /** `form`: the form that `change` saves, if it saves one. */
  async function run(
    change: () => Promise<void>,
    form: typeof editing = null,
  ): Promise<boolean> {
    saved = null;
    try {
      await change();
      error = null;
      return true;
    } catch (failure) {
      // Without its form (left meanwhile) there is nothing to choose
      // between: said in words.
      error =
        form !== null && form === editing
          ? disk.refused(failure)
          : String(failure);
      return false;
    }
  }

  async function save() {
    if (!editing || saving) return;
    const open = editing;
    const { opened, shown, form } = open;
    let result: SavedPlatform | null = null;
    saving = true;
    const done = await run(async () => {
      result = await savePlatform(workspace, opened, shown, fromForm(form));
    }, open);
    saving = false;
    if (!done) {
      // Why, or what to choose first, stands above the form, and Save below
      // it: they do not fit in the window together.
      await tick();
      view?.querySelector("[role=alert]")?.scrollIntoView({ block: "nearest" });
    }
    if (!done || !result) return;
    if (editing === open) editing = null;
    saved = { name: form.name.trim(), result };
    approvalsChanged();
  }

  function edit(listed: ListedPlatform) {
    error = null;
    saved = null;
    disk.forget();
    const definition = $state.snapshot(listed.definition);
    editing = {
      opened: definition,
      shown: definition,
      builtIn: listed.source !== "workspace",
      form: toForm(listed.definition),
    };
  }

  function add() {
    error = null;
    saved = null;
    disk.forget();
    editing = {
      opened: null,
      shown: null,
      builtIn: false,
      form: toForm(NEW),
    };
  }

  function cancel() {
    editing = null;
    error = null;
  }

  // Escape leaves the form; the tab closes as any tab does.
  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && editing) cancel();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="view" data-view="platforms" bind:this={view} {onkeydown}>
  <section class="inner" aria-labelledby="platforms-title">
    <h2 id="platforms-title">Platform definitions</h2>
    <p>
      How jobs drive each kind of device. A host's platform finds a definition
      by its name or one of its other names, ignoring case. Definitions are kept
      in the workspace (<code>_platforms.yaml</code>); a changed built-in keeps
      only what differs.
    </p>
    {#if error}
      <p class="error" role="alert" data-platform-error-message>{error}</p>
    {/if}
    {#if editing && other}
      <ChangedOnDisk
        title={other.now === null
          ? `The platform ${editing.shown?.name} is no longer on disk, or cannot be read there. Keep yours to save it as a new one, or take theirs to drop it.`
          : `The platform ${editing.shown?.name ?? other.now.name} changed on disk since the form was opened. Nothing is saved until you choose.`}
        changes={[{ id: "platform", label: null, values: otherValues }]}
        onchoose={(_, keep) => disk.choose(keep)}
      />
    {/if}
    <div role="status">
      {#if saved}
        <p
          class:warning={saved.result.approval === "notApproved"}
          data-platform-saved={saved.result.approval}
        >
          {#if saved.result.approval === "approved"}
            {visible(saved.name)} is saved, and approved on this computer as you saved
            it: jobs use it without asking.
          {:else if saved.result.approval === "builtIn"}
            {visible(saved.name)} is saved as built in, which needs no approval.
          {:else}
            {visible(saved.name)} is saved, but not approved on this computer: {saved
              .result.reason}. The next job that uses it shows all of it at
            pre-flight and asks.
          {/if}
        </p>
      {/if}
    </div>

    {#if editing}
      {@const form = editing.form}
      <form
        class="fields"
        data-platform-form
        onsubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <label for="platform-name">Name</label>
        <input
          id="platform-name"
          name="platform-name"
          spellcheck="false"
          bind:value={form.name}
          disabled={editing.builtIn}
          {@attach (element) => {
            if (!element.disabled) giveToView(element);
          }}
        />
        <label for="platform-other-names">Other names</label>
        <input
          id="platform-other-names"
          name="platform-other-names"
          spellcheck="false"
          placeholder="arista_eos, ceos"
          bind:value={form.otherNames}
          {@attach giveToView}
        />
        <label for="platform-prompt">Prompt</label>
        <input
          id="platform-prompt"
          name="platform-prompt"
          class="mono"
          spellcheck="false"
          placeholder={"[\\w.-]+[>#]"}
          bind:value={form.prompt}
        />
        {#each FIELDS as field (field.key)}
          <label for="platform-{field.id}">{field.label}</label>
          <input
            id="platform-{field.id}"
            name="platform-{field.id}"
            class:mono={field.mono}
            spellcheck="false"
            placeholder={field.placeholder ?? "optional"}
            bind:value={form.values[field.key]}
          />
          {#if field.note}
            <small class="hint" data-platform-note={field.id}
              >{field.note}</small
            >
          {/if}
        {/each}
        <small class="hint">
          Only the prompt is required. Prompt, privilege password prompt and
          ignored lines are regular expressions; the file folder is a path on
          the device; the others are commands sent to the device. Separate other
          names with commas.
        </small>
        <div class="actions">
          <button type="button" data-platform-action="cancel" onclick={cancel}
            >Cancel</button
          >
          <button type="submit" data-platform-action="save">Save</button>
        </div>
      </form>
    {:else}
      <ul>
        {#each platforms as listed (listed.definition.name)}
          {@const definition = listed.definition}
          <li
            data-platform={definition.name}
            data-platform-source={listed.source}
            class:unusable={listed.error}
          >
            <span class="text">
              <strong>{visible(definition.name)}</strong>
              {#if definition.otherNames.length > 0}
                <small data-platform-other-names
                  >also {definition.otherNames.join(", ")}</small
                >
              {/if}
              <small class="mono" title={definition.prompt}
                >prompt {definition.prompt}</small
              >
              {#if definition.fileFolder}
                <small class="mono" data-platform-file-folder
                  >files in {definition.fileFolder}</small
                >
              {/if}
              {#if listed.unverified}
                <small data-platform-unverified>{UNVERIFIED}</small>
              {/if}
              {#if listed.error}
                <small class="error" data-platform-error
                  >{visible(listed.error)}</small
                >
              {/if}
            </span>
            <small class="source">{SOURCES[listed.source]}</small>
            <button data-platform-action="edit" onclick={() => edit(listed)}
              >Edit</button
            >
            {#if listed.source === "workspace"}
              <button
                data-platform-action="delete"
                onclick={() =>
                  void run(() => deletePlatform(workspace, definition))}
                >Delete</button
              >
            {:else if listed.source === "changed"}
              <button
                data-platform-action="reset"
                title="Back to the built-in definition"
                onclick={() =>
                  void run(() => deletePlatform(workspace, definition))}
                >Reset</button
              >
            {/if}
          </li>
        {/each}
      </ul>
      <div class="actions">
        <button data-platform-action="new" onclick={add}>New platform…</button>
        <button data-platform-action="close" onclick={onclose}>Close</button>
      </div>
    {/if}
  </section>
</div>

<style>
  .view {
    height: 100%;
    min-height: 0;
    overflow: auto;
    background: var(--bg);
  }

  .inner {
    max-width: 48rem;
    display: grid;
    align-content: start;
    gap: var(--space-3);
    padding: var(--space-3);
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-sm);
    line-height: 1.5;
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .warning {
    color: var(--warning);
    overflow-wrap: anywhere;
  }

  .mono {
    font-family: var(--font-mono);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
  }

  li.unusable .text strong {
    color: var(--muted);
  }

  .text {
    flex: 1;
    min-width: 0;
    display: grid;
  }

  .text small {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .text small.error {
    color: var(--danger);
    white-space: pre-wrap;
  }

  .source {
    color: var(--muted);
    white-space: nowrap;
  }

  li button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
  }

  .fields {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2) var(--space-3);
    font-size: var(--text-sm);
  }

  .hint {
    grid-column: 1 / -1;
    color: var(--muted);
    line-height: 1.5;
  }

  .fields .actions {
    grid-column: 1 / -1;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
