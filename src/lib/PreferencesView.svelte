<script lang="ts">
  import { GRACE_MINUTES } from "./jumps.svelte";
  import {
    changePreferences,
    configGitRepositoryOf,
    FONT_SIZES,
    LINE_HEIGHTS,
    MAX_SCROLLBACK,
    preferences,
    reservedKeys,
    isDark,
    setConfigGitRepository,
    SUGGESTED_FONTS,
    terminalTheme,
    type ColorScheme,
    type Theme,
  } from "./preferences.svelte";
  import {
    COLOR_NAMES,
    COLOR_SCHEMES,
    themeKey,
    type ColorName,
  } from "./colorSchemes";
  import {
    DARK_THEMES,
    LIGHT_THEMES,
    type DarkTheme,
    type LightTheme,
  } from "./palettes";
  import {
    actionFor,
    activeKeys,
    chordFor,
    chordOf,
    SHORTCUT_ACTIONS,
    type KeyAction,
  } from "./keyBindings";
  import { inventory } from "./inventory.svelte";
  import { refreshShells, shellList } from "./localShells.svelte";
  import OuterRepositoryNote from "./OuterRepositoryNote.svelte";
  import OwnShells from "./OwnShells.svelte";
  import { openView } from "./views";
  import { pickWorkspaceFolder } from "./workspace";
  import { checkNow, describeStatus, updates } from "./updates.svelte";
  import { heldOr, heldPreference, policyRule } from "./policy.svelte";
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

  /** The keymap entries in force: they take their keys from the defaults. */
  const inForce = $derived(activeKeys(current.keymap, current.keymapResolved));

  const snippetNames = $derived(
    (inventory.workspace?.snippets ?? []).map((snippet) => snippet.name),
  );

  /** A key pressed in a binding field: the chord replaces the field's, or
   * (Escape) nothing changes. Tab and the like leave the field as usual. */
  function captureChord(event: KeyboardEvent): string | null {
    if (event.key === "Tab" && !event.ctrlKey && !event.altKey) return null;
    event.preventDefault();
    event.stopPropagation();
    return chordOf(event);
  }

  /** Why a chord cannot be used: what the app does with it, or null. */
  function reservedReason(chord: string): string | null {
    const found = reservedKeys.list.find((each) => each.chord === chord);
    return found ? `${chord} is kept by the app: it ${found.what}.` : null;
  }

  /** The refusal of the last key pressed, shown beside the fields. */
  let refused = $state<string | null>(null);

  /** A key to record: null (nothing changes, the reason shown) when the app
   * keeps it. */
  function allowed(chord: string | null): string | null {
    refused = chord === null ? null : reservedReason(chord);
    return refused === null ? chord : null;
  }

  /** What a chord is bound to now, for a warning on a clash. */
  function boundTo(chord: string, except: string): string | null {
    const action = actionFor(
      chord,
      current.shortcuts,
      current.snippetKeys,
      inForce,
    );
    if (action !== null && action !== except) {
      return SHORTCUT_ACTIONS.find((each) => each.id === action)!.name;
    }
    return current.snippetKeys[chord] !== undefined &&
      current.snippetKeys[chord] !== except
      ? `the snippet ${current.snippetKeys[chord]}`
      : null;
  }

  function moveShortcut(id: string, chord: string) {
    const default_ = SHORTCUT_ACTIONS.find((each) => each.id === id)!.chord;
    const { [id]: _old, ...rest } = current.shortcuts;
    void changePreferences({
      shortcuts: chord === default_ ? rest : { ...rest, [id]: chord },
    });
  }

  function bindSnippet(chord: string, name: string) {
    void changePreferences({
      snippetKeys: { ...current.snippetKeys, [chord]: name },
    });
  }

  function unbindSnippet(chord: string) {
    const { [chord]: _gone, ...rest } = current.snippetKeys;
    void changePreferences({ snippetKeys: rest });
  }

  let newChord = $state("");
  let newSnippet = $state("");

  // The keymap (#101).
  type Kind = KeyAction["kind"];
  const KINDS: [Kind, string][] = [
    ["send", "Sends text"],
    ["snippet", "Sends a snippet"],
    ["break", "Sends Break"],
    ["action", "Runs an action"],
  ];
  let mapChord = $state("");
  let mapKind = $state<Kind>("send");
  let mapValue = $state("");

  /** The mapping a kind and its value make; null while the value is
   * missing. */
  function actionOf(kind: Kind, value: string): KeyAction | null {
    if (kind === "break") return { kind };
    if (value === "") return null;
    if (kind === "send") return { kind, text: value };
    if (kind === "snippet") return { kind, name: value };
    return { kind, id: value };
  }

  function setMapping(chord: string, action: KeyAction) {
    void changePreferences({ keymap: { ...current.keymap, [chord]: action } });
  }

  function removeMapping(chord: string) {
    const { [chord]: _gone, ...rest } = current.keymap;
    void changePreferences({ keymap: rest });
  }

  /** Which default key a mapping has taken over, for its row. */
  function takenDefault(chord: string): string | null {
    return (
      SHORTCUT_ACTIONS.find(
        (each) =>
          each.chord === chord && current.shortcuts[each.id] === undefined,
      )?.name ?? null
    );
  }

  /** What a key to map would take over: another mapping, a key the user set
   * or a default key of the app's. */
  function mappingClash(chord: string): string | null {
    if (chord === "") return null;
    if (current.keymap[chord] !== undefined)
      return `Replaces the mapping already on ${chord}`;
    const name = takenDefault(chord);
    if (name) return `Takes the key of ${name}`;
    const taken = boundTo(chord, "");
    return taken !== null
      ? `${chord} is now ${taken}: the mapping waits`
      : null;
  }

  /** The core's count of the text as written, escapes read (#341: not the
   * text to paste, whose line breaks the core rewrites). */
  function bytesOf(chord: string): number {
    return current.keymapResolved[chord]?.bytes ?? 0;
  }

  const SHORTCUTS: [string, string][] = [
    ["Copy", "Ctrl+Shift+C, Ctrl+Insert, or Ctrl+C with text selected"],
    ["Paste", "Ctrl+Shift+V, Ctrl+V or Shift+Insert"],
    ["Search the scrollback", "Ctrl+Shift+F; then Enter / Shift+Enter"],
    ["Select all", "Ctrl+Shift+A"],
    ["Clear the scrollback", "Ctrl+Shift+K"],
    ["Save the scrollback as text", "Ctrl+Shift+X"],
    ["Font size", "Ctrl+scroll, Ctrl+= / Ctrl+- (Ctrl+0 resets)"],
  ];
</script>

<!-- A view tab (#68): beside the terminals, so a change shows at once on
     a terminal in the pane next to it. Every field saves on change. -->
<div class="view" data-view="preferences">
  <section aria-labelledby="preferences-title">
    <h2 id="preferences-title">Preferences</h2>
    <div class="fields">
      <label for="preference-theme">Theme</label>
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

      <label for="preference-dark-theme">When dark</label>
      <select
        id="preference-dark-theme"
        name="preference-dark-theme"
        value={current.darkTheme}
        title="The colours of the whole window, terminals included, when it is dark"
        onchange={(event) =>
          changePreferences({
            darkTheme: event.currentTarget.value as DarkTheme,
          })}
      >
        {#each DARK_THEMES as each (each.id)}
          <option value={each.id}>{each.name}</option>
        {/each}
      </select>

      <label for="preference-light-theme">When light</label>
      <select
        id="preference-light-theme"
        name="preference-light-theme"
        value={current.lightTheme}
        title="The colours of the whole window, terminals included, when it is light"
        onchange={(event) =>
          changePreferences({
            lightTheme: event.currentTarget.value as LightTheme,
          })}
      >
        {#each LIGHT_THEMES as each (each.id)}
          <option value={each.id}>{each.name}</option>
        {/each}
      </select>

      <label for="preference-color-scheme">Terminal colours</label>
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

      <label for="preference-bell">Terminal bell</label>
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

      <span></span>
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

      <span></span>
      <details class="colors" data-key-bindings>
        <summary>
          Key bindings{Object.keys(current.shortcuts).length +
            Object.keys(current.snippetKeys).length +
            Object.keys(current.keymap).length >
          0
            ? " (changed)"
            : ""}
        </summary>
        <p class="hint">
          Click a field and press the keys. Ctrl or Alt is needed (a function
          key stands alone). A key bound to a snippet is no longer sent to the
          device. Keys the app keeps (copy and paste, search, the tab and font
          size keys, the side views) cannot be used. Where the key that prints a
          letter and the key at its place name different actions, the printed
          letter wins.
        </p>
        {#if refused}
          <p class="clash" role="status" data-key-refused>{refused}</p>
        {/if}
        <div class="bindings">
          {#each SHORTCUT_ACTIONS as action (action.id)}
            {@const chord = chordFor(
              action.id,
              current.shortcuts,
              current.snippetKeys,
              inForce,
            )}
            <label for="preference-key-{action.id}">{action.name}</label>
            <span class="binding">
              <input
                id="preference-key-{action.id}"
                name="preference-key-{action.id}"
                data-chord-capture
                readonly
                value={chord}
                placeholder="none: the key is used by something else"
                onkeydown={(event) => {
                  const next = allowed(captureChord(event));
                  if (next !== null) moveShortcut(action.id, next);
                }}
              />
              {#if current.shortcuts[action.id]}
                <button
                  type="button"
                  onclick={() => moveShortcut(action.id, action.chord)}
                  >Reset</button
                >
              {/if}
              {#if boundTo(chord, action.id)}
                <span class="clash" role="status"
                  >Also {boundTo(chord, action.id)}</span
                >
              {/if}
            </span>
          {/each}
        </div>
        <h3>Snippet keys</h3>
        <div class="bindings">
          {#each Object.entries(current.snippetKeys) as [chord, name] (chord)}
            <span class="chord">{chord}</span>
            <span class="binding">
              {name}
              {#if !snippetNames.includes(name)}
                <span class="clash">no such snippet</span>
              {/if}
              <button type="button" onclick={() => unbindSnippet(chord)}
                >Remove</button
              >
            </span>
          {/each}
          <input
            name="preference-new-snippet-key"
            data-chord-capture
            readonly
            placeholder="Press keys"
            value={newChord}
            onkeydown={(event) => {
              const next = allowed(captureChord(event));
              if (next !== null) newChord = next;
            }}
          />
          <span class="binding">
            <select
              name="preference-new-snippet-key-snippet"
              bind:value={newSnippet}
            >
              <option value="">Snippet…</option>
              {#each snippetNames as name (name)}
                <option value={name}>{name}</option>
              {/each}
            </select>
            <button
              type="button"
              disabled={newChord === "" || newSnippet === ""}
              onclick={() => {
                bindSnippet(newChord, newSnippet);
                newChord = "";
                newSnippet = "";
              }}>Add</button
            >
          </span>
        </div>
        <h3>Keymap</h3>
        <p class="hint">
          Any key with Ctrl or Alt, or a function key on its own, can send text,
          a snippet or Break, or run an action. Text with no line break is typed
          as keys are and left on the line; text with its Enter (\r) is pasted,
          with the paste checks, as a snippet is. Write a line break as \r; the
          escapes are \r \n \t \e \a \b \f \v \0 \\ \xNN and ^C style for
          control keys (\^ for a caret). A key of yours takes the default key of
          an app action; the key of a shortcut or snippet key above, and the
          keys the app keeps, stay theirs, and the mapping waits with its reason
          shown. Use the key for "Send the next key as it is" to send a key such
          as Ctrl+V as it is.
        </p>
        <div class="bindings" data-keymap>
          {#each Object.entries(current.keymap) as [chord, action] (chord)}
            {@const resolved = current.keymapResolved[chord]}
            <span class="chord" data-keymap-chord={chord}>{chord}</span>
            <span class="binding" data-keymap-row={chord}>
              <span class="kind"
                >{KINDS.find(([kind]) => kind === action.kind)?.[1]}</span
              >
              {#if action.kind === "send"}
                <input
                  name="preference-keymap-text-{chord}"
                  aria-label="Text {chord} sends"
                  value={action.text}
                  spellcheck="false"
                  onchange={(event) => {
                    const text = event.currentTarget.value;
                    if (text === "") event.currentTarget.value = action.text;
                    else setMapping(chord, { kind: "send", text });
                  }}
                />
                {#if resolved && !resolved.problem}
                  <span class="hint">{bytesOf(chord)} bytes</span>
                {/if}
              {:else if action.kind === "snippet"}
                <select
                  name="preference-keymap-snippet-{chord}"
                  aria-label="Snippet {chord} sends"
                  value={action.name}
                  onchange={(event) =>
                    setMapping(chord, {
                      kind: "snippet",
                      name: event.currentTarget.value,
                    })}
                >
                  {#if !snippetNames.includes(action.name)}
                    <option value={action.name}>{action.name || "…"}</option>
                  {/if}
                  {#each snippetNames as name (name)}
                    <option value={name}>{name}</option>
                  {/each}
                </select>
                {#if !snippetNames.includes(action.name)}
                  <span class="clash">no such snippet</span>
                {/if}
              {:else if action.kind === "action"}
                <select
                  name="preference-keymap-action-{chord}"
                  aria-label="Action {chord} runs"
                  value={action.id}
                  onchange={(event) =>
                    setMapping(chord, {
                      kind: "action",
                      id: event.currentTarget.value,
                    })}
                >
                  {#each SHORTCUT_ACTIONS as each (each.id)}
                    <option value={each.id}>{each.name}</option>
                  {/each}
                  {#if !SHORTCUT_ACTIONS.some((each) => each.id === action.id)}
                    <option value={action.id}>{action.id}</option>
                  {/if}
                </select>
              {/if}
              <button type="button" onclick={() => removeMapping(chord)}
                >Remove</button
              >
              {#if resolved?.problem}
                <span class="clash" role="status" data-keymap-problem
                  >Not in force: {resolved.problem}</span
                >
              {:else if takenDefault(chord)}
                <span class="clash" data-keymap-takes
                  >Takes the key of {takenDefault(chord)}</span
                >
              {/if}
            </span>
          {/each}
          <input
            name="preference-new-keymap-key"
            data-chord-capture
            readonly
            placeholder="Press keys"
            value={mapChord}
            onkeydown={(event) => {
              const next = allowed(captureChord(event));
              if (next !== null) mapChord = next;
            }}
          />
          <span class="binding">
            <select name="preference-new-keymap-kind" bind:value={mapKind}>
              {#each KINDS as [kind, label] (kind)}
                <option value={kind}>{label}</option>
              {/each}
            </select>
            {#if mapKind === "send"}
              <input
                name="preference-new-keymap-text"
                placeholder={"Text, as in show version\\r"}
                spellcheck="false"
                bind:value={mapValue}
              />
            {:else if mapKind === "snippet"}
              <select
                name="preference-new-keymap-snippet"
                bind:value={mapValue}
              >
                <option value="">Snippet…</option>
                {#each snippetNames as name (name)}
                  <option value={name}>{name}</option>
                {/each}
              </select>
            {:else if mapKind === "action"}
              <select name="preference-new-keymap-action" bind:value={mapValue}>
                <option value="">Action…</option>
                {#each SHORTCUT_ACTIONS as each (each.id)}
                  <option value={each.id}>{each.name}</option>
                {/each}
              </select>
            {/if}
            <button
              type="button"
              data-keymap-add
              disabled={mapChord === "" || actionOf(mapKind, mapValue) === null}
              onclick={() => {
                const made = actionOf(mapKind, mapValue);
                if (made === null) return;
                setMapping(mapChord, made);
                mapChord = "";
                mapValue = "";
              }}>Add</button
            >
            {#if mappingClash(mapChord)}
              <span class="clash" role="status" data-keymap-clash
                >{mappingClash(mapChord)}</span
              >
            {/if}
          </span>
        </div>
      </details>

      <label for="preference-font-family">Terminal font</label>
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

      <label for="preference-font-size">Font size</label>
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

      <label for="preference-line-height">Line height (%)</label>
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

      <label for="preference-cursor-blink">Cursor</label>
      <label class="check">
        <input
          id="preference-cursor-blink"
          name="preference-cursor-blink"
          type="checkbox"
          checked={current.cursorBlink}
          onchange={(event) =>
            changePreferences({ cursorBlink: event.currentTarget.checked })}
        />
        Blinks
      </label>

      <label for="preference-rail-names">Left rail</label>
      <label class="check">
        <input
          id="preference-rail-names"
          name="preference-rail-names"
          type="checkbox"
          checked={current.railNames}
          onchange={(event) =>
            changePreferences({ railNames: event.currentTarget.checked })}
        />
        Names under the icons
      </label>

      <label for="preference-always-frame-production">Red frame</label>
      <label class="check">
        <input
          id="preference-always-frame-production"
          name="preference-always-frame-production"
          type="checkbox"
          checked={current.alwaysFrameProduction}
          title="With several panes open, the production pane that has the keys always gets the red frame"
          onchange={(event) =>
            changePreferences({
              alwaysFrameProduction: event.currentTarget.checked,
            })}
        />
        Round production with one pane too
      </label>

      <label for="preference-scrollback">Scrollback lines</label>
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

      <label for="preference-local-shell">Local shell</label>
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
      <span></span>
      <OwnShells />

      <label for="preference-shared-jumps">Share jump host logins</label>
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
        <span></span>
        <p class="status" id="held-shared-jumps" data-held={heldJumps.setting}>
          {heldJumps.note}
        </p>
      {/if}

      <label for="preference-config-git-repository">Config git store</label>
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
            setConfigGitRepository(
              workspaceId,
              event.currentTarget.value.trim(),
            )}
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

      <span></span>
      <label
        class="check"
        title="A best effort: the known commands and forms of the built-in platforms, and each platform's secret patterns. Read a masked file before you share it."
      >
        <input
          type="checkbox"
          name="preference-config-git-mask"
          checked={current.configGitMaskSecrets}
          onchange={(event) =>
            changePreferences({
              configGitMaskSecrets: event.currentTarget.checked,
            })}
        />
        Mask secrets in the git store
      </label>

      <span></span>
      <label
        class="check"
        title="A best effort: the known commands and forms of the built-in platforms, and each platform's secret patterns. Read a masked file before you share it."
      >
        <input
          type="checkbox"
          name="preference-config-export-mask"
          checked={current.configExportMaskSecrets}
          onchange={(event) =>
            changePreferences({
              configExportMaskSecrets: event.currentTarget.checked,
            })}
        />
        Mask secrets in configurations saved or copied from the history
      </label>

      <span></span>
      <label class="check">
        <input
          type="checkbox"
          name="preference-copy-on-select"
          checked={current.copyOnSelect}
          onchange={(event) =>
            changePreferences({ copyOnSelect: event.currentTarget.checked })}
        />
        Copy text when it is selected
      </label>

      <span></span>
      <label class="check">
        <input
          type="checkbox"
          name="preference-right-click-paste"
          checked={current.rightClickPaste}
          onchange={(event) =>
            changePreferences({
              rightClickPaste: event.currentTarget.checked,
            })}
        />
        Paste with a right click in the terminal
      </label>

      <span></span>
      <label
        class="check"
        title="Production hosts always ask, whatever this is set to"
      >
        <input
          type="checkbox"
          name="preference-confirm-multi-line-paste"
          checked={current.confirmMultiLinePaste}
          onchange={(event) =>
            changePreferences({
              confirmMultiLinePaste: event.currentTarget.checked,
            })}
        />
        Ask before pasting more than one line, or any line break in a multi-send group
        (production hosts always ask)
      </label>

      <span></span>
      <label
        class="check"
        title="Production hosts always ask, whatever this is set to"
      >
        <input
          type="checkbox"
          name="preference-confirm-line-break-paste"
          checked={current.confirmLineBreakPaste}
          onchange={(event) =>
            changePreferences({
              confirmLineBreakPaste: event.currentTarget.checked,
            })}
        />
        Ask before pasting a line that ends with a line break
      </label>

      <span></span>
      <label
        class="check"
        title="Production hosts always ask, whatever this is set to"
      >
        <input
          type="checkbox"
          name="preference-guard-outside-production"
          checked={current.guardOutsideProduction}
          onchange={(event) =>
            changePreferences({
              guardOutsideProduction: event.currentTarget.checked,
            })}
        />
        Ask before a line that can take a device down, such as reload (production
        hosts always ask)
      </label>

      <span></span>
      <span class="check">
        <label class="check">
          <input
            type="checkbox"
            name="preference-highlighting"
            checked={current.highlighting}
            onchange={(event) =>
              changePreferences({ highlighting: event.currentTarget.checked })}
          />
          Highlight keywords in output
        </label>
        <button
          type="button"
          data-open-highlights
          onclick={() => openView("highlights")}>Rules…</button
        >
      </span>

      <span></span>
      <label
        class="check"
        title="A production host is never reconnected by itself: its tab names it, and you connect it"
      >
        <input
          type="checkbox"
          name="preference-reconnect-restored-tabs"
          checked={current.reconnectRestoredTabs}
          onchange={(event) =>
            changePreferences({
              reconnectRestoredTabs: event.currentTarget.checked,
            })}
        />
        Connect a restored layout's tabs at once (production hosts stay closed until
        you connect them)
      </label>

      <span></span>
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
        <span></span>
        <p
          class="status"
          id="held-check-for-updates"
          data-held={heldCheck.setting}
        >
          {heldCheck.note}
        </p>
      {/if}
      <span></span>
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
    </div>

    {#if preferences.error}
      <p class="error" role="alert">{preferences.error}</p>
    {/if}

    <PolicySection {shown} {active} />

    <LogSettings />

    <RunRetention />

    <NeighbourRefresh />

    <VaultSection />

    <SecretManagersSection />

    <PythonSection />

    <ApprovalsSection {shown} {active} />

    <dl>
      {#each SHORTCUTS as [what, keys] (what)}
        <dt>{what}</dt>
        <dd>{keys}</dd>
      {/each}
    </dl>
  </section>
</div>

<style>
  .colors summary {
    cursor: pointer;
    color: var(--muted);
  }

  .swatches {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(11rem, 1fr));
    gap: var(--space-2);
    padding-top: var(--space-2);
  }

  .swatch {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }

  .bindings {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-2);
    align-items: center;
    padding-top: var(--space-2);
    font-size: var(--text-sm);
  }

  .binding {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .hint,
  .clash {
    color: var(--muted);
    font-size: var(--text-sm);
  }

  h3 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .swatch .reset {
    margin-left: auto;
  }

  .view {
    height: 100%;
    overflow: auto;
    background: var(--bg);
  }

  section {
    width: min(36rem, 100%);
    display: grid;
    gap: var(--space-3);
    padding: var(--space-5) var(--space-4);
    margin: 0 auto;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  .fields {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2) var(--space-3);
    font-size: var(--text-sm);
  }

  .fields > label:not(.check) {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  .check {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }

  .status {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0;
  }
</style>
