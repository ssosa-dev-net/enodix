<script lang="ts">
  // The keys (Settings): the app's own shortcuts, keys that send a snippet,
  // and the keymap (#101). A key is recorded by pressing it.
  import { inventory } from "./inventory.svelte";
  import {
    actionFor,
    activeKeys,
    chordFor,
    chordOf,
    SHORTCUT_ACTIONS,
    type KeyAction,
  } from "./keyBindings";
  import {
    changePreferences,
    preferences,
    reservedKeys,
  } from "./preferences.svelte";

  const current = $derived(preferences.current);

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

<div class="keys" data-key-bindings>
  <p class="hint">
    Click a field and press the keys. Ctrl or Alt is needed; a function key
    stands alone.
  </p>
  <details class="more">
    <summary>More about keys</summary>
    <p class="hint">
      A key bound to a snippet is no longer sent to the device. Keys the app
      keeps (copy and paste, search, the tab and font size keys, the side views)
      cannot be used. Where the key that prints a letter and the key at its
      place name different actions, the printed letter wins.
    </p>
  </details>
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
            onclick={() => moveShortcut(action.id, action.chord)}>Reset</button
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
  <h4>Snippet keys</h4>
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
      <select name="preference-new-snippet-key-snippet" bind:value={newSnippet}>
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
  <h4>Keymap</h4>
  <p class="hint">
    Any key with Ctrl or Alt, or a function key on its own, can send text, a
    snippet or Break, or run an action. Write Enter as \r.
  </p>
  <details class="more">
    <summary>More about the keymap</summary>
    <p class="hint">
      Text with no line break is typed as keys are and left on the line; text
      with its Enter (\r) is pasted, with the paste checks, as a snippet is. The
      escapes are \r \n \t \e \a \b \f \v \0 \\ \xNN and ^C style for control
      keys (\^ for a caret). A key of yours takes the default key of an app
      action; the key of a shortcut or snippet key above, and the keys the app
      keeps, stay theirs, and the mapping waits with its reason shown. Use the
      key for "Send the next key as it is" to send a key such as Ctrl+V as it
      is.
    </p>
  </details>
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
        <select name="preference-new-keymap-snippet" bind:value={mapValue}>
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
  <h4>Always there</h4>
  <dl>
    {#each SHORTCUTS as [what, keys] (what)}
      <dt>{what}</dt>
      <dd>{keys}</dd>
    {/each}
  </dl>
</div>

<style>
  .keys {
    display: grid;
    gap: var(--space-2);
    font-size: var(--text-sm);
  }

  .bindings {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-2) var(--space-3);
    align-items: center;
  }

  .bindings > label {
    color: var(--muted);
  }

  .binding {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  p {
    margin: 0;
  }

  .hint,
  .clash,
  summary {
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  summary {
    cursor: pointer;
  }

  h4 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
    font-size: var(--text-xs);
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0;
  }
</style>
