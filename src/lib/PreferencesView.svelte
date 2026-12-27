<script lang="ts">
  import { GRACE_MINUTES } from "./jumps.svelte";
  import {
    changePreferences,
    configGitRepositoryOf,
    FONT_SIZES,
    LINE_HEIGHTS,
    MAX_SCROLLBACK,
    preferences,
    isDark,
    setConfigGitRepository,
    settingsAt,
    SETTINGS_SECTIONS as SECTIONS,
    SUGGESTED_FONTS,
    terminalTheme,
    type ColorScheme,
    type SettingsSection,
    type Theme,
  } from "./preferences.svelte";
  import {
    COLOR_NAMES,
    COLOR_SCHEMES,
    themeKey,
    type ColorName,
  } from "./colorSchemes";
  import { DARK_THEMES, LIGHT_THEMES } from "./palettes";
  import { inventory } from "./inventory.svelte";
  import { refreshShells, shellList } from "./localShells.svelte";
  import OuterRepositoryNote from "./OuterRepositoryNote.svelte";
  import OwnShells from "./OwnShells.svelte";
  import { openView } from "./views";
  import KeySettings from "./KeySettings.svelte";
  import SettingCheck from "./SettingCheck.svelte";
  import SettingRow from "./SettingRow.svelte";
  import ThemeCards from "./ThemeCards.svelte";
  import Lock from "@lucide/svelte/icons/lock";
  import { tick, untrack, type Snippet } from "svelte";
  import { pickWorkspaceFolder } from "./workspace";
  import { checkNow, describeStatus, updates } from "./updates.svelte";
  import { heldOr, heldPreference, policy, policyRule } from "./policy.svelte";
  import ApprovalsSection from "./ApprovalsSection.svelte";
  import LogSettings from "./LogSettings.svelte";
  import NeighbourRefresh from "./NeighbourRefresh.svelte";
  import RunRetention from "./RunRetention.svelte";
  import PolicySection from "./PolicySection.svelte";
  import VaultSection from "./VaultSection.svelte";
  import PythonSection from "./PythonSection.svelte";
  import SecretManagersSection from "./SecretManagersSection.svelte";

  /** Whether the view is on screen, and its pane the one in use. */
  let { shown = true, active = shown }: { shown?: boolean; active?: boolean } =
    $props();

  const current = $derived(preferences.current);
  /** The update check as the organisation's policy decides it (#176):
   * shown locked, and never saved as the user's own choice. */
  const heldCheck = $derived(heldPreference("checkForUpdates"));
  /** Whether logins to jump hosts are shared at all, and for how long at
   * most, where the policy decides it. */
  const heldSharing = $derived(heldPreference("shareJumpHosts"));
  const heldGrace = $derived(heldPreference("jumpHostGraceMinutes"));
  const heldJumps = $derived(heldSharing ?? heldGrace);
  const mostGrace = $derived(heldGrace?.atMost ?? Infinity);
  const grace = $derived(Math.min(current.jumpHostGraceMinutes, mostGrace));
  /** The times offered, and one set by hand in the file. */
  const graceOffered = $derived(
    [...new Set([...GRACE_MINUTES, grace])]
      .filter((minutes) => minutes <= mostGrace)
      .sort((one, other) => one - other),
  );

  /** The open workspace, which the git store's row is about (#531). */
  const workspaceId = $derived(inventory.workspace?.id ?? null);

  async function browseGitStore() {
    // The one the user is choosing for, whatever is open when they have.
    const workspace = workspaceId;
    if (workspace === null) return;
    const folder = await pickWorkspaceFolder(
      "Choose the git repository for this workspace's config backups",
    );
    if (folder) await setConfigGitRepository(workspace, folder);
  }

  /** The shells this computer has, for the local shell choice (#22). */
  const shells = $derived(shellList.shells ?? []);
  void refreshShells();

  /** A whole number from a number field, or null when it holds none. */
  function wholeNumber(input: HTMLInputElement): number | null {
    const value = Math.round(input.valueAsNumber);
    return Number.isFinite(value) ? value : null;
  }

  /** The colour a name has now: the user's own, else the scheme's. */
  function colorNow(name: ColorName): string {
    const value = terminalTheme(isDark())[themeKey(name)];
    return typeof value === "string" ? value : "#000000";
  }

  function setColor(name: ColorName, color: string) {
    void changePreferences({
      customColors: { ...current.customColors, [name]: color },
    });
  }

  function resetColor(name: ColorName) {
    const { [name]: _gone, ...rest } = current.customColors;
    void changePreferences({ customColors: rest });
  }

  const sections = $derived(
    SECTIONS.filter(([id]) => id !== "organisation" || policy.view?.report.set),
  );

  let view = $state<HTMLElement>();
  let form = $state<HTMLElement>();
  /** The section at the top of the view. */
  let here = $state<SettingsSection>("appearance");

  /** Whether the policy decides something in a section. */
  const lockedIn = (id: SettingsSection) =>
    (id === "updates" && heldCheck !== null) ||
    (id === "connections" && heldJumps !== null) ||
    (id === "logs" &&
      (heldPreference("logFolder") ?? heldPreference("logSyslog")) !== null) ||
    (id === "vault" &&
      (policyRule("vault") !== null ||
        (heldPreference("vaultLockMinutes") ??
          heldPreference("vaultLockWithComputer")) !== null));

  /** The section gone to, marked until the user scrolls: a short one near
   * the end of the page never reaches the top. */
  let jumped: SettingsSection | null = null;

  function jumpTo(id: SettingsSection) {
    const part = form?.querySelector(`[data-settings-section="${id}"]`);
    if (!part) return;
    jumped = here = id;
    part.scrollIntoView({ block: "start" });
    // The keyboard goes on from there, and a screen reader says where it is.
    part.querySelector<HTMLElement>("h3")?.focus({ preventScroll: true });
  }

  const scrolls = () => (jumped = null);

  // The section named by whatever opened the settings (`openSettings`).
  $effect(() => {
    if (!shown || !form || settingsAt.section === null) return;
    query = "";
    const id = settingsAt.section;
    settingsAt.section = null;
    void tick().then(() => jumpTo(id));
  });

  function onscroll() {
    if (!view || !form || jumped) return;
    const top = view.getBoundingClientRect().top + 48;
    const parts = [
      ...form.querySelectorAll<HTMLElement>(
        "[data-settings-section]:not([hidden])",
      ),
    ];
    // The end of the page: its last section may never reach the top.
    const atEnd =
      view.scrollTop > 0 &&
      view.scrollTop + view.clientHeight >= view.scrollHeight - 2;
    const at = atEnd
      ? parts.at(-1)
      : parts.reverse().find((part) => part.getBoundingClientRect().top <= top);
    here = (at?.dataset.settingsSection as SettingsSection | undefined) ?? here;
  }

  /** Other words for what a section is about. */
  const WORDS: Partial<Record<SettingsSection, string>> = {
    keys: "keyboard hotkeys shortcuts key bindings",
    safety: "security",
    python: "scripts",
    updates: "upgrade new version",
  };

  let query = $state("");
  /** The sections with a setting that has every word of the search; null
   * while nothing is searched. */
  let found = $state<SettingsSection[] | null>(null);

  /** Shows only what has every word typed. A section whose name, or
   * a text outside its rows, has them shows whole. */
  function search(words: string[], root: HTMLElement) {
    const has = (text: string) => {
      const low = text.toLowerCase().replaceAll("color", "colour");
      return words.every((word) => low.includes(word));
    };
    const said = (element: Element) =>
      [
        element.textContent ?? "",
        element.getAttribute("data-words") ?? "",
        ...[...element.querySelectorAll("[title]")].map(
          (each) => (each as HTMLElement).title,
        ),
      ].join(" ");
    const shows: SettingsSection[] = [];
    for (const part of root.querySelectorAll<HTMLElement>(
      "[data-settings-section]",
    )) {
      const rest = part.cloneNode(true) as HTMLElement;
      for (const row of rest.querySelectorAll("[data-setting]")) row.remove();
      // Its name, or what stands in it outside its rows.
      const whole = has(said(rest));
      const name = part.querySelector("h3")?.textContent ?? "";
      let any = whole;
      for (const row of part.querySelectorAll<HTMLElement>("[data-setting]")) {
        row.hidden = !whole && !has(`${name} ${said(row)}`);
        any ||= !row.hidden;
      }
      part.hidden = !any;
      if (any) shows.push(part.dataset.settingsSection as SettingsSection);
    }
    return shows;
  }

  $effect(() => {
    const words = query
      .toLowerCase()
      .replaceAll("color", "colour")
      .split(/\s+/)
      .filter(Boolean);
    // A section that comes with a policy is searched too.
    void sections;
    if (!form) return;
    const shows = search(words, form);
    found = words.length > 0 ? shows : null;
    if (shows.length > 0 && !shows.includes(untrack(() => here)))
      here = shows[0];
  });

  /** The sizes offered, and one set by hand in the file. */
  const interfaceSizes = $derived(
    [...new Set([80, 90, 100, 110, 125, 150, current.interfaceSize])].sort(
      (one, other) => one - other,
    ),
  );
</script>

{#snippet part(id: SettingsSection, body: Snippet)}
  {@const name = SECTIONS.find((each) => each[0] === id)![1]}
  <section
    data-settings-section={id}
    data-words={WORDS[id]}
    aria-labelledby="settings-{id}"
  >
    <h3 id="settings-{id}" tabindex="-1">{name}</h3>
    {@render body()}
  </section>
{/snippet}

<!-- A view tab (#68): beside the terminals, so a change shows at once on
     a terminal in the pane next to it. Every field saves on change. -->
<div
  class="view"
  data-view="preferences"
  bind:this={view}
  {onscroll}
  onwheel={scrolls}
  onpointerdown={scrolls}
  onkeydown={scrolls}
  role="presentation"
>
  <div class="layout">
    <header>
      <h2 id="preferences-title">Settings</h2>
      <input
        type="search"
        name="settings-search"
        placeholder="Find a setting"
        aria-label="Find a setting"
        autocomplete="off"
        spellcheck="false"
        bind:value={query}
      />
    </header>
    <nav aria-label="Settings sections">
      {#each sections as [id, name] (id)}
        <button
          type="button"
          data-settings-link={id}
          aria-current={here === id ? "true" : undefined}
          disabled={found !== null && !found.includes(id)}
          onclick={() => jumpTo(id)}
          >{name}{#if lockedIn(id)}<Lock
              size={12}
              aria-label="set by your organisation"
            />{/if}</button
        >
      {/each}
    </nav>
    <div class="form" bind:this={form}>
      {#if preferences.error}
        <p class="error" role="alert">{preferences.error}</p>
      {/if}
      {#if found?.length}
        <p class="visually-hidden" role="status">
          Found in {sections
            .filter(([id]) => found?.includes(id))
            .map(([, name]) => name)
            .join(", ")}
        </p>
      {/if}
      {#if found?.length === 0}
        <p class="none" role="status" data-settings-none>
          No setting has "{query.trim()}" in it.
        </p>
      {/if}
      {@render part("appearance", appearance)}
      {@render part("terminal", terminal)}
      {@render part("keys", keys)}
      {@render part("safety", safety)}
      {@render part("connections", connections)}
      {@render part("jobs", jobs)}
      {@render part("logs", logs)}
      {@render part("vault", vault)}
      {@render part("python", python)}
      {@render part("updates", update)}
      {@render part("approvals", approvals)}
      {#if policy.view?.report.set}
        {@render part("organisation", organisation)}
      {/if}
    </div>
  </div>
</div>

{#snippet appearance()}
  <SettingRow
    label="Interface size"
    words="zoom scale"
    for="preference-interface-size"
  >
    <select
      id="preference-interface-size"
      name="preference-interface-size"
      value={String(current.interfaceSize)}
      title="The whole window, terminals included"
      onchange={(event) =>
        changePreferences({ interfaceSize: Number(event.currentTarget.value) })}
    >
      {#each interfaceSizes as size (size)}
        <option value={String(size)}>{size} %</option>
      {/each}
    </select>
  </SettingRow>

  <SettingRow label="Terminal font size" for="preference-font-size">
    <input
      id="preference-font-size"
      name="preference-font-size"
      type="number"
      min={FONT_SIZES.min}
      max={FONT_SIZES.max}
      value={current.fontSize}
      onchange={(event) => {
        const size = wholeNumber(event.currentTarget);
        if (size !== null) void changePreferences({ fontSize: size });
        else event.currentTarget.value = String(current.fontSize);
      }}
    />
  </SettingRow>

  <SettingRow label="Light or dark" for="preference-theme">
    <select
      id="preference-theme"
      name="preference-theme"
      value={current.theme}
      onchange={(event) =>
        changePreferences({ theme: event.currentTarget.value as Theme })}
    >
      <option value="system">Same as the system</option>
      <option value="light">Light</option>
      <option value="dark">Dark</option>
    </select>
  </SettingRow>

  <SettingRow label="Theme when dark" words="colours palette">
    <ThemeCards
      themes={DARK_THEMES}
      base="graphite"
      name="preference-dark-theme"
      label="Theme when dark"
      chosen={current.darkTheme}
      onchoose={(darkTheme) => changePreferences({ darkTheme })}
    />
  </SettingRow>

  <SettingRow label="Theme when light" words="colours palette">
    <ThemeCards
      themes={LIGHT_THEMES}
      base="daylight"
      name="preference-light-theme"
      label="Theme when light"
      chosen={current.lightTheme}
      onchoose={(lightTheme) => changePreferences({ lightTheme })}
    />
  </SettingRow>

  <SettingRow label="Terminal font" for="preference-font-family">
    <input
      id="preference-font-family"
      name="preference-font-family"
      list="preference-fonts"
      value={current.fontFamily}
      onchange={(event) =>
        changePreferences({ fontFamily: event.currentTarget.value })}
    />
    <datalist id="preference-fonts">
      {#each SUGGESTED_FONTS as font (font)}
        <option value={font}></option>
      {/each}
    </datalist>
  </SettingRow>

  <SettingRow label="Terminal line height (%)" for="preference-line-height">
    <input
      id="preference-line-height"
      name="preference-line-height"
      type="number"
      min={LINE_HEIGHTS.min}
      max={LINE_HEIGHTS.max}
      step="5"
      value={current.lineHeight}
      title="More room between the terminal's lines: easier to follow, fewer on the screen"
      onchange={(event) => {
        const height = wholeNumber(event.currentTarget);
        if (height !== null) void changePreferences({ lineHeight: height });
        else event.currentTarget.value = String(current.lineHeight);
      }}
    />
  </SettingRow>

  <SettingRow
    label="Terminal colours"
    words="scheme palette"
    for="preference-color-scheme"
  >
    <select
      id="preference-color-scheme"
      name="preference-color-scheme"
      value={current.colorScheme}
      title="The terminal's colours; highlight rules that name a colour follow them"
      onchange={(event) =>
        changePreferences({
          colorScheme: event.currentTarget.value as ColorScheme,
        })}
    >
      {#each COLOR_SCHEMES as scheme (scheme.id)}
        <option value={scheme.id}>{scheme.name}</option>
      {/each}
    </select>
  </SettingRow>

  <SettingRow label="Own colours">
    <details class="colors" data-own-colors>
      <summary>
        Own colours{Object.keys(current.customColors).length > 0
          ? ` (${Object.keys(current.customColors).length} changed)`
          : ""}
      </summary>
      <div class="swatches">
        {#each COLOR_NAMES as name (name)}
          <label class="swatch">
            <input
              type="color"
              name="preference-color-{name}"
              value={colorNow(name)}
              onchange={(event) => setColor(name, event.currentTarget.value)}
            />
            {name}
            {#if current.customColors[name]}
              <button
                type="button"
                class="reset"
                title="Back to the scheme's colour"
                onclick={(event) => {
                  event.preventDefault();
                  resetColor(name);
                }}>Reset</button
              >
            {/if}
          </label>
        {/each}
      </div>
    </details>
  </SettingRow>

  <SettingCheck
    label="Cursor"
    name="preference-cursor-blink"
    checked={current.cursorBlink}
    onchange={(cursorBlink) => changePreferences({ cursorBlink })}
    >Blinks</SettingCheck
  >

  <SettingCheck
    label="Highlighting"
    name="preference-highlighting"
    checked={current.highlighting}
    onchange={(highlighting) => changePreferences({ highlighting })}
  >
    Highlight keywords in output
    {#snippet after()}
      <button
        type="button"
        data-open-highlights
        onclick={() => openView("highlights")}>Rules…</button
      >
    {/snippet}
  </SettingCheck>
  <SettingCheck
    label="Left rail"
    name="preference-rail-names"
    checked={current.railNames}
    onchange={(railNames) => changePreferences({ railNames })}
    >Names under the icons</SettingCheck
  >
  <SettingCheck
    label="Red frame"
    name="preference-always-frame-production"
    title="With several panes open, the production pane that has the keys always gets the red frame"
    checked={current.alwaysFrameProduction}
    onchange={(alwaysFrameProduction) =>
      changePreferences({ alwaysFrameProduction })}
    >Round a production pane also when it is the only one</SettingCheck
  >
{/snippet}

{#snippet terminal()}
  <SettingRow label="Scrollback lines" for="preference-scrollback">
    <input
      id="preference-scrollback"
      name="preference-scrollback"
      type="number"
      min="0"
      max={MAX_SCROLLBACK}
      step="1000"
      value={current.scrollback}
      onchange={(event) => {
        const lines = wholeNumber(event.currentTarget);
        if (lines !== null)
          void changePreferences({ scrollback: Math.max(0, lines) });
        else event.currentTarget.value = String(current.scrollback);
      }}
    />
  </SettingRow>

  <SettingCheck
    label="Copy"
    name="preference-copy-on-select"
    checked={current.copyOnSelect}
    onchange={(copyOnSelect) => changePreferences({ copyOnSelect })}
    >Copy text when it is selected</SettingCheck
  >
  <SettingCheck
    label="Paste"
    name="preference-right-click-paste"
    checked={current.rightClickPaste}
    onchange={(rightClickPaste) => changePreferences({ rightClickPaste })}
    >Paste with a right click in the terminal</SettingCheck
  >

  <SettingRow label="Bell" for="preference-bell">
    <select
      id="preference-bell"
      name="preference-bell"
      value={current.bell}
      title="A tab that is not shown is marked when it prints something or rings"
      onchange={(event) =>
        changePreferences({
          bell: event.currentTarget.value as "off" | "mark" | "sound",
        })}
    >
      <option value="mark">Mark the tab</option>
      <option value="sound">Mark the tab and play a sound</option>
      <option value="off">Do nothing</option>
    </select>
  </SettingRow>

  <SettingRow label="Local shell" for="preference-local-shell">
    <select
      id="preference-local-shell"
      name="preference-local-shell"
      value={current.localShell}
      title="The shell a new local shell tab opens"
      onchange={(event) =>
        changePreferences({ localShell: event.currentTarget.value })}
    >
      <option value="">Default</option>
      {#each shells as shell (shell.id)}
        <option value={shell.id}>{shell.name}</option>
      {/each}
    </select>
  </SettingRow>

  <SettingRow label="Own shells"><OwnShells /></SettingRow>

  <SettingCheck
    label="Restored tabs"
    name="preference-reconnect-restored-tabs"
    title="A production host is never reconnected by itself: its tab names it, and you connect it"
    checked={current.reconnectRestoredTabs}
    onchange={(reconnectRestoredTabs) =>
      changePreferences({ reconnectRestoredTabs })}
    >Connect a restored layout's tabs at once; production hosts wait for you</SettingCheck
  >
{/snippet}

{#snippet keys()}
  <KeySettings />
{/snippet}

{#snippet safety()}
  <p class="hint">Production hosts always ask, whatever is chosen here.</p>
  <SettingCheck
    label="Several lines"
    name="preference-confirm-multi-line-paste"
    checked={current.confirmMultiLinePaste}
    onchange={(confirmMultiLinePaste) =>
      changePreferences({ confirmMultiLinePaste })}
    >Ask before pasting more than one line, or any line break in a multi-send
    group</SettingCheck
  >
  <SettingCheck
    label="Line break"
    name="preference-confirm-line-break-paste"
    checked={current.confirmLineBreakPaste}
    onchange={(confirmLineBreakPaste) =>
      changePreferences({ confirmLineBreakPaste })}
    >Ask before pasting a line that ends with a line break</SettingCheck
  >
  <SettingCheck
    label="Risky commands"
    name="preference-guard-outside-production"
    checked={current.guardOutsideProduction}
    onchange={(guardOutsideProduction) =>
      changePreferences({ guardOutsideProduction })}
    >Ask before a line that can take a device down, such as reload</SettingCheck
  >
{/snippet}

{#snippet connections()}
  <SettingRow label="Share jump host logins" for="preference-shared-jumps">
    <span>
      <select
        id="preference-shared-jumps"
        name="preference-shared-jumps"
        value={heldOr(heldSharing, current.shareJumpHosts)
          ? String(grace)
          : "never"}
        disabled={heldSharing !== null}
        aria-describedby={heldJumps ? "held-shared-jumps" : undefined}
        title="Tabs, Files tabs, jobs and tunnels through the same jump host with the same login go over one connection to it"
        onchange={(event) => {
          const chosen = event.currentTarget.value;
          void changePreferences(
            chosen === "never"
              ? { shareJumpHosts: false }
              : {
                  shareJumpHosts: true,
                  jumpHostGraceMinutes: Number(chosen),
                },
          );
        }}
      >
        <option value="never">Never: each tab logs in itself</option>
        {#each graceOffered as minutes (minutes)}
          <option value={String(minutes)}
            >{minutes === 0
              ? "Only while something uses it"
              : `And keep it ${minutes === 1 ? "1 minute" : `${minutes} minutes`} after the last use`}</option
          >
        {/each}
      </select>
      {#if !heldSharing}
        <span class="hint"
          >While a connection is open, the app and its jobs reach the hosts
          behind it without asking for that login again{heldGrace
            ? ""
            : ", for 12 hours at most"}.</span
        >
      {/if}
    </span>
    {#if heldJumps}
      <p class="status" id="held-shared-jumps" data-held={heldJumps.setting}>
        {heldJumps.note}
      </p>
    {/if}
  </SettingRow>
{/snippet}

{#snippet jobs()}
  <SettingRow label="Config git store" for="preference-config-git-repository">
    <span>
      <input
        id="preference-config-git-repository"
        type="text"
        name="preference-config-git-repository"
        placeholder={workspaceId === null
          ? "Open a workspace first"
          : "Off: no repository"}
        disabled={workspaceId === null}
        value={workspaceId === null ? "" : configGitRepositoryOf(workspaceId)}
        title="A local git repository folder: each config backup run of this workspace writes the newest configuration of its hosts there and makes one commit. Never pushed. Secrets are masked unless the box below is cleared."
        onchange={(event) =>
          workspaceId !== null &&
          setConfigGitRepository(workspaceId, event.currentTarget.value.trim())}
      />
      <button
        type="button"
        data-config-git-browse
        disabled={workspaceId === null}
        onclick={browseGitStore}>Browse…</button
      >
      <span class="hint"
        >For the open workspace only. Each workspace needs a repository of its
        own.</span
      >
      {#if workspaceId !== null}
        <OuterRepositoryNote
          folder={configGitRepositoryOf(workspaceId)}
          masked={current.configGitMaskSecrets}
          {shown}
        />
      {/if}
    </span>
  </SettingRow>

  <SettingCheck
    label="In the git store"
    name="preference-config-git-mask"
    title="A best effort: the known commands and forms of the built-in platforms, and each platform's secret patterns. Read a masked file before you share it."
    checked={current.configGitMaskSecrets}
    onchange={(configGitMaskSecrets) =>
      changePreferences({ configGitMaskSecrets })}
    >Mask secrets in the git store</SettingCheck
  >
  <SettingCheck
    label="Saved or copied"
    name="preference-config-export-mask"
    title="A best effort: the known commands and forms of the built-in platforms, and each platform's secret patterns. Read a masked file before you share it."
    checked={current.configExportMaskSecrets}
    onchange={(configExportMaskSecrets) =>
      changePreferences({ configExportMaskSecrets })}
    >Mask secrets in configurations saved or copied from the history</SettingCheck
  >

  <RunRetention />

  <NeighbourRefresh />
{/snippet}

{#snippet logs()}
  <LogSettings />
{/snippet}

{#snippet vault()}
  <VaultSection />

  <SecretManagersSection />
{/snippet}

{#snippet python()}
  <PythonSection />
{/snippet}

{#snippet update()}
  <span class="check updates">
    <label
      class="check"
      title="Off, the app connects nowhere unless you ask it to"
    >
      <input
        type="checkbox"
        name="preference-check-for-updates"
        checked={heldOr(heldCheck, current.checkForUpdates)}
        disabled={heldCheck !== null}
        aria-describedby={heldCheck ? "held-check-for-updates" : undefined}
        onchange={(event) =>
          changePreferences({
            checkForUpdates: event.currentTarget.checked,
          })}
      />
      Check for a new version at start
    </label>
    <button
      type="button"
      data-update-check-now
      disabled={updates.busy ||
        updates.build?.configured === false ||
        policyRule("update_check") === "forbidden"}
      onclick={() => void checkNow()}>Check now</button
    >
  </span>
  {#if heldCheck}
    <p class="status" id="held-check-for-updates" data-held={heldCheck.setting}>
      {heldCheck.note}
    </p>
  {/if}
  <p class="status" data-update-status={updates.status?.kind}>
    {#if updates.build}
      Version {updates.build.version}{updates.build.kind === "portable"
        ? " (portable: new versions are announced, never installed)"
        : updates.build.kind === "package"
          ? " (installed by a package: new versions are announced and installed with the system's package manager)"
          : ""}.
    {/if}
    {updates.busy ? "Checking…" : describeStatus(updates.status)}
  </p>
{/snippet}

{#snippet approvals()}
  <ApprovalsSection {shown} {active} />
{/snippet}

{#snippet organisation()}
  <PolicySection {shown} {active} />
{/snippet}

<style>
  .view {
    height: 100%;
    overflow: auto;
    container: settings / inline-size;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4) var(--space-6);
    width: min(38rem, 100%);
    margin: 0 auto;
    padding: var(--space-5) var(--space-4) var(--space-8);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  header input {
    width: min(16rem, 100%);
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  h3 {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    /* The keys come here from the list of sections, for the next Tab: it is
       not a control, and the page has moved to it already. */
    outline: none;
  }

  /* Beside the settings where there is room; else the page is one column
     and the search finds the way. */
  nav {
    display: none;
  }

  .form,
  section {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
    min-width: 0;
  }

  .form {
    gap: var(--space-8);
  }

  section {
    scroll-margin-top: var(--space-4);
  }

  @container settings (min-width: 680px) {
    .layout {
      grid-template-columns: 10rem minmax(0, 1fr);
      width: min(54rem, 100%);
    }

    header {
      grid-column: 1 / -1;
    }

    nav {
      position: sticky;
      top: var(--space-4);
      align-self: start;
      display: grid;
    }

    nav button {
      justify-content: flex-start;
      gap: var(--space-1-5);
      min-height: 28px;
      padding: var(--space-0-5) var(--space-2);
      border: 0;
      border-left: 2px solid transparent;
      border-radius: 0;
      background: none;
      color: var(--muted);
      text-align: left;
    }

    nav button:hover:not(:disabled) {
      color: var(--text);
    }

    nav button[aria-current="true"] {
      border-left-color: var(--accent);
      color: var(--text);
    }
  }

  :global([data-setting][hidden]),
  :global([data-settings-section][hidden]) {
    display: none;
  }

  .colors summary {
    cursor: pointer;
    color: var(--muted);
  }

  .swatches {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(11rem, 100%), 1fr));
    gap: var(--space-2);
    padding-top: var(--space-2);
  }

  .swatch {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .swatch .reset {
    margin-left: auto;
  }

  .check {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1-5);
  }

  .hint,
  .none,
  .status {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .hint,
  .status {
    font-size: var(--text-xs);
  }

  /* Under its field, not behind it. */
  span.hint {
    display: block;
    margin-top: var(--space-1);
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
