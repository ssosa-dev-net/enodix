<script lang="ts">
  import IconButton from "./IconButton.svelte";
  // The Hosts side view: the workspace's name (opening the switcher), a
  // filter field with the saved filters as chips, the host tree, one add
  // control and a line for the workspace's problems at the foot.
  import Plus from "@lucide/svelte/icons/plus";
  import Search from "@lucide/svelte/icons/search";
  import TriangleAlert from "@lucide/svelte/icons/triangle-exclamation-point";
  import X from "@lucide/svelte/icons/x";
  import HostTree from "./HostTree.svelte";
  import { openView } from "./views";
  import {
    canMoveInto,
    clearSelection,
    connectHosts,
    inTreeOrder,
    inventory,
    moveInto,
    newFilter,
    newFolder,
    newHost,
    openBackup,
    exportHosts,
    openJob,
    remove,
    removeFilter,
    rename,
    select,
    targetFolder,
    viewThrough,
    workspaceHere,
    type Item,
  } from "./inventory.svelte";
  import {
    filterEntries,
    folderEntries,
    hostEntries,
    importEntries,
    severalEntries,
  } from "./itemMenus";
  import Button from "./Button.svelte";
  import Menu, { type MenuEntry } from "./Menu.svelte";
  import MenuButton from "./MenuButton.svelte";
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import {
    allHosts,
    findHost,
    resolveSettings,
    type EffectiveSettings,
    type Host,
    type HostSelection,
    type Protocol,
  } from "./workspace";

  interface Props {
    /** Opens the workspace switcher. */
    onopen: () => void;
    /** Connects to `host`. `together`: it is one of several asked for in
     * one go, and when that was (`Date.now()`, #488); it answers
     * false for one that needs a login typed, instead of asking. */
    onconnect: (
      host: Host,
      protocol?: Protocol,
      together?: number,
    ) => Promise<boolean | void> | boolean | void;
    /** Opens the details sheet on an item. */
    ondetails: (item: Item) => void;
  }

  let { onopen, onconnect, ondetails }: Props = $props();

  const workspace = $derived(inventory.workspace);
  /** The workspace whose hosts it lists (#518): it is shown afresh for
   * another one. */
  const here = workspaceHere();
  /** Whether the open workspace holds no host at all (folders aside). */
  const empty = $derived(!!workspace && allHosts(workspace.tree).length === 0);

  /** Whether the list of workspace problems is open. */
  let problemsOpen = $state(false);
  /** The tree's scrolling element, which the tree draws its rows in. */
  let treeScroller = $state<HTMLElement>();

  /** The item under the pointer while the button is held. */
  let pressed: { item: Item; label: string; x: number; y: number } | null =
    null;
  /** Where the dragged item's label follows the pointer, once dragging. */
  let ghost = $state<{ label: string; x: number; y: number } | null>(null);
  let menu = $state<{
    item: Item;
    /** The hosts of a selection of several the menu acts on, in tree
     * order (#110); null for one item. */
    hosts: string[] | null;
    x: number;
    y: number;
    /** A host's settings, once the core gave them (for its ways in). */
    settings: EffectiveSettings | null;
  } | null>(null);
  /** Counts the context menus opened, so that a late answer for an
   * earlier one is dropped. */
  let menus = 0;
  /** Applies the saved filter `name`, or clears it when it is applied. */
  function toggleFilter(name: string) {
    viewThrough(inventory.activeFilter === name ? null : name);
  }

  function itemAt(target: EventTarget | null): Item | null {
    const row = (target as Element | null)?.closest<HTMLElement>("[data-item]");
    if (!row) return null;
    const path = row.dataset.path ?? "";
    return row.dataset.item === "host"
      ? { kind: "host", id: path }
      : { kind: "folder", path };
  }

  /** The folder under the pointer: a folder row, a host row's folder, or
   * the empty part of the tree for the top level. */
  function dropFolderAt(x: number, y: number): string | null {
    const element = document.elementFromPoint(x, y);
    return element?.closest<HTMLElement>("[data-drop]")?.dataset.drop ?? null;
  }

  function onpointerdown(event: PointerEvent) {
    if (event.button !== 0) return;
    const item = itemAt(event.target);
    const row = (event.target as Element).closest<HTMLElement>("[data-item]");
    if (!item || !row) return;
    pressed = {
      item,
      label: row.dataset.label ?? "",
      x: event.clientX,
      y: event.clientY,
    };
  }

  function onpointermove(event: PointerEvent) {
    if (!pressed) return;
    if (
      !ghost &&
      Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y) < 5
    ) {
      return;
    }
    ghost = { label: pressed.label, x: event.clientX, y: event.clientY };
    const folder = dropFolderAt(event.clientX, event.clientY);
    inventory.dropTarget =
      folder !== null && canMoveInto(pressed.item, folder) ? folder : null;
  }

  function onpointerup() {
    const dragged = ghost !== null;
    const item = pressed?.item;
    const target = inventory.dropTarget;
    pressed = null;
    ghost = null;
    inventory.dropTarget = null;
    if (!dragged || !item) return;
    // A drag moves only the row dragged, and ends a selection of several.
    if (inventory.several.length > 0) clearSelection();
    // The click that ends a drag is not a selection.
    const swallow = (event: Event) => {
      event.stopPropagation();
      event.preventDefault();
    };
    window.addEventListener("click", swallow, { capture: true, once: true });
    setTimeout(() => window.removeEventListener("click", swallow, true), 0);
    if (target !== null) moveInto(item, target);
  }

  function oncontextmenu(event: MouseEvent) {
    event.preventDefault();
    const item = itemAt(event.target) ?? { kind: "folder", path: "" };
    // On a row of a selection of several, the menu acts on all of them;
    // on any other row, that row is selected alone.
    const several =
      item.kind === "host" && inventory.several.includes(item.id)
        ? inTreeOrder(inventory.several)
        : null;
    if (!several) select(item);
    menu = {
      item,
      hosts: several,
      x: event.clientX,
      y: event.clientY,
      settings: null,
    };
    const opened = ++menus;
    if (item.kind === "host" && !several) {
      resolveSettings(here, item)
        .then((settings) => {
          if (menu && menus === opened) menu.settings = settings;
        })
        .catch(() => {
          // The ways in stay offered; connecting says what is wrong.
        });
    }
  }

  function ontreekeydown(event: KeyboardEvent) {
    // Escape ends a selection of several (after closing a menu, if open).
    if (event.key === "Escape" && !menu && inventory.several.length > 0) {
      event.preventDefault();
      clearSelection();
      return;
    }
    // Renaming and deleting are about one item: not offered for several.
    if (inventory.several.length > 0) return;
    const item = itemAt(event.target);
    if (!item) return;
    if (event.key === "F2") {
      event.preventDefault();
      rename(item);
    } else if (event.key === "Delete") {
      event.preventDefault();
      remove(item);
    }
  }

  function connect(item: Item, protocol?: Protocol) {
    const host =
      item.kind === "host" && workspace
        ? findHost(workspace.tree, item.id)
        : null;
    if (host) onconnect(host, protocol);
  }

  /** Connects to each of `selection`'s hosts in a tab of its own (#147). */
  function connectAll(selection: HostSelection) {
    // From when the first opens: the questions before it take their time.
    let together: number | undefined;
    return connectHosts(selection, async (id) => {
      const host = workspace ? findHost(workspace.tree, id) : null;
      if (!host) return "gone";
      together ??= Date.now();
      return (await onconnect(host, undefined, together)) === false
        ? "needs-login"
        : "opened";
    });
  }

  /** The name a job tab gives a folder. */
  function folderLabel(path: string): string {
    if (path === "") return workspace?.tree.name ?? "the workspace";
    return path.split("/").pop() ?? path;
  }

  /** Runs a snippet on the hosts the saved filter `name` shows. */
  function runOnFilter(name: string) {
    openJob({ kind: "filter", name }, `the hosts of ${name}`);
  }

  /** Backs up the configs of the hosts the saved filter `name` shows. */
  function backUpFilter(name: string) {
    openBackup({ kind: "filter", name }, `the hosts of ${name}`);
  }

  /** The entries of the tree's context menu, for what it opened on. */
  function menuEntries(at: NonNullable<typeof menu>): MenuEntry[] {
    const { item, hosts } = at;
    if (hosts)
      return severalEntries(
        hosts,
        () => void connectAll({ kind: "hosts", ids: hosts }),
      );
    if (item.kind === "host") {
      const host = workspace ? findHost(workspace.tree, item.id) : null;
      return hostEntries(
        { id: item.id, name: host?.name ?? item.id },
        at.settings,
        { connect: (protocol) => connect(item, protocol) },
      );
    }
    return folderEntries(
      { path: item.path, name: folderLabel(item.path) },
      {
        connect: () => void connectAll({ kind: "folder", path: item.path }),
        details: () => ondetails(item),
      },
    );
  }

  /** What the Add button offers, in the selected folder (or the selected
   * host's). */
  const additions: MenuEntry[] = [
    { id: "host", label: "Host…", run: () => newHost(targetFolder()) },
    { id: "folder", label: "Folder…", run: () => newFolder(targetFolder()) },
    { id: "import", label: "Import", entries: importEntries(targetFolder) },
    { separator: true },
    {
      id: "export",
      label: "Export hosts…",
      attributes: { "data-export-hosts": "" },
      title: "Save the hosts the list shows as CSV or JSON",
      run: () => void exportHosts(),
    },
  ];

  /** The menu on the workspace's name: what is about the whole of it. */
  const workspaceEntries = $derived<MenuEntry[]>([
    {
      id: "workspaces",
      label: workspace ? "Switch workspace…" : "Open a workspace…",
      attributes: { "data-open-workspaces": "" },
      shortcut: "Ctrl+Shift+O",
      title: "Switch to, create or add a workspace",
      run: onopen,
    },
    ...(workspace
      ? [
          {
            id: "search",
            label: "Search everything…",
            shortcut: "Ctrl+K",
            title: "Hosts, snippets and every action",
            run: () => void (inventory.palette = true),
          },
          { separator: true as const },
          {
            id: "settings",
            label: "Workspace settings",
            title: "What every host inherits (the top folder's settings)",
            attributes: { "data-workspace-settings": "" },
            run: () => select({ kind: "folder" as const, path: "" }),
          },
          {
            id: "platforms",
            label: "Platform definitions",
            title: "How jobs drive each kind of device",
            attributes: { "data-open-platforms": "" },
            run: () => openView("platforms"),
          },
          {
            id: "highlights",
            label: "Highlight rules",
            title: "The words coloured in terminals",
            run: () => openView("highlights"),
          },
        ]
      : []),
  ]);
</script>

<svelte:window {onpointermove} {onpointerup} />

<div class="hosts">
  <header data-window-bar data-tauri-drag-region="deep">
    <MenuButton
      label={workspace?.tree.name ?? "No workspace"}
      entries={workspaceEntries}
      variant="ghost"
      class="workspace"
      data-workspace-menu
      title={workspace?.root ?? "No workspace open"}
    />
    <MenuButton
      label="Add"
      entries={additions}
      icon={Plus}
      marker="data-add"
      data-add-menu
      menuAttributes={{ "data-add-entries": "" }}
      title="Add a host or folder, or import hosts, in the selected folder"
      disabled={!workspace}
    />
  </header>

  {#if workspace}
    <div class="filtering">
      <label class="field">
        <Search size={14} aria-hidden="true" />
        <input
          name="host-filter"
          data-host-filter
          type="search"
          placeholder="Find a host, address or site"
          aria-label="Filter hosts"
          autocomplete="off"
          spellcheck="false"
          bind:value={inventory.query}
          onkeydown={(event) => {
            if (event.key === "Escape" && inventory.query) {
              event.stopPropagation();
              inventory.query = "";
            }
          }}
        />
        {#if inventory.query}
          <button
            class="clear"
            aria-label="Clear the filter"
            title="Clear the filter"
            onclick={() => (inventory.query = "")}
            ><X size={14} aria-hidden="true" /></button
          >
        {/if}
      </label>
      <div class="chips" data-filter-chips>
        {#each workspace.filters as filter (filter.name)}
          <button
            class="chip"
            data-filter-chip={filter.name}
            aria-pressed={inventory.activeFilter === filter.name}
            title={inventory.activeFilter === filter.name
              ? `Showing the hosts of ${filter.name}: click to show all`
              : `Show only the hosts of the saved filter ${filter.name}`}
            onclick={() => toggleFilter(filter.name)}>{filter.name}</button
          >
        {/each}
        {#if inventory.activeFilter === null}
          <button
            class="chip save"
            data-save-filter
            aria-label="Save a filter"
            title={inventory.query.trim()
              ? "Save these words as a filter in the workspace"
              : "Save a filter to the workspace"}
            onclick={() => newFilter(inventory.query.trim())}
            ><Plus
              size={14}
              aria-hidden="true"
            />{#if workspace.filters.length === 0}Save a filter…{/if}</button
          >
        {/if}
      </div>
      {#if inventory.activeFilter !== null}
        {@const name = inventory.activeFilter}
        <div class="filter-actions" data-filter-actions>
          <span class="count">
            {inventory.filterView
              ? inventory.filterView.hosts.size === 1
                ? "1 host"
                : `${inventory.filterView.hosts.size} hosts`
              : ""}
          </span>
          <Button
            size="compact"
            variant="ghost"
            data-filter-run-snippet
            title="Run a saved snippet on the hosts this filter shows, as a job"
            disabled={!inventory.filterView?.hosts.size}
            onclick={() => runOnFilter(name)}>Run snippet…</Button
          >
          <Button
            size="compact"
            variant="ghost"
            data-filter-back-up
            title="Back up the configuration of the hosts this filter shows"
            disabled={!inventory.filterView?.hosts.size}
            onclick={() => backUpFilter(name)}>Back up</Button
          >
          <MenuButton
            label="More for this filter"
            icon={Ellipsis}
            iconOnly
            variant="ghost"
            data-filter-more
            entries={filterEntries(
              name,
              inventory.filterView?.hosts.size ?? 0,
              () => removeFilter(name),
            )}
          />
        </div>
      {/if}
    </div>
  {/if}

  {#if inventory.openError}
    <p class="error" role="alert">{inventory.openError}</p>
  {/if}

  {#if workspace?.unavailable}
    {@const unavailable = workspace.unavailable}
    <div
      class="unavailable"
      role="alert"
      data-workspace-unavailable={unavailable.kind}
    >
      <p class="unavailable-line">
        <TriangleAlert size={14} aria-hidden="true" />
        <span
          >{unavailable.message.charAt(0).toUpperCase() +
            unavailable.message.slice(1)}.</span
        >
      </p>
      <p class="unavailable-explanation">{unavailable.explanation}</p>
      {#if unavailable.kind === "otherWorkspace"}
        <button data-workspace-unavailable-open onclick={onopen}
          >Workspaces…</button
        >
      {/if}
    </div>
  {/if}

  {#if inventory.editError}
    <p class="error edit-error" role="alert">
      <span>{inventory.editError}</span>
      <IconButton
        icon={X}
        size="compact"
        class="dismiss"
        label="Dismiss"
        onclick={() => (inventory.editError = null)}
      />
    </p>
  {/if}

  {#if inventory.exportNotice}
    <p class="notice edit-error" role="status" data-export-notice>
      <span>{inventory.exportNotice}</span>
      <IconButton
        icon={X}
        size="compact"
        class="dismiss"
        label="Dismiss"
        onclick={() => (inventory.exportNotice = null)}
      />
    </p>
  {/if}

  {#if inventory.moveReport}
    {@const report = inventory.moveReport}
    <div class="move-report" role="alert" data-move-report={report.item}>
      <p class="move-report-line">
        <span
          >{report.item} moved, but not everything that belongs to it followed:</span
        >
        <IconButton
          icon={X}
          size="compact"
          class="dismiss"
          label="Dismiss"
          data-move-report-dismiss
          onclick={() => (inventory.moveReport = null)}
        />
      </p>
      <ul>
        {#each report.left as left (left.kind + left.from)}
          <li data-move-left={left.host} data-kind={left.kind}>
            {left.kind === "sessionLogs" ? "Session logs" : "Config history"}
            of {left.host} stayed in <code>{left.folder}</code>: {left.reason}
          </li>
        {/each}
        {#each report.notRewritten as problem, index (index)}
          <li data-move-not-rewritten={problem.file}>
            {problem.file} still names the old path: {problem.message}
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if workspace}
    {#if empty}
      <div class="empty" data-hosts-empty>
        <p>
          No hosts yet. Each host is a small file in the workspace folder: add
          one here, or import a list from a CSV file or a Nornir inventory.
        </p>
        <Button
          variant="primary"
          data-hosts-empty-add="host"
          onclick={() => newHost(targetFolder())}>New host…</Button
        >
        <MenuButton
          label="Import hosts"
          size="default"
          entries={importEntries(targetFolder)}
          data-hosts-empty-import
        />
      </div>
    {/if}

    <!-- The rows are buttons; the tree only delegates their pointer, menu
         and key events. -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <nav
      bind:this={treeScroller}
      class="tree"
      class:drop-target={inventory.dropTarget === ""}
      aria-label="Inventory"
      data-drop=""
      {onpointerdown}
      {oncontextmenu}
      onkeydown={ontreekeydown}
    >
      <HostTree
        tree={workspace.tree}
        scroller={treeScroller}
        onconnect={(host) => onconnect(host)}
        {ondetails}
      />
      {#if inventory.filterView?.hosts.size === 0 && !empty}
        <p class="hint">No host matches this filter.</p>
      {/if}
    </nav>

    <!-- Under the tree, so that its rows stay put when it appears. -->
    {#if inventory.several.length > 0}
      <div
        class="selection"
        data-selection={inventory.several.length}
        title="Right-click one of them for the jobs to run on them all"
      >
        <span class="count">{inventory.several.length} hosts selected</span>
        <IconButton
          icon={X}
          data-selection-clear
          label="Clear the selection"
          title="Clear the selection (Escape)"
          onclick={clearSelection}
        />
      </div>
    {/if}

    {#if workspace.problems.length > 0}
      <footer class="problems">
        {#if problemsOpen}
          <ul data-problems-list>
            {#each workspace.problems as problem, index (index)}
              <li><strong>{problem.file}</strong>: {problem.message}</li>
            {/each}
          </ul>
        {/if}
        <button
          class="problems-line"
          data-problems={workspace.problems.length}
          aria-expanded={problemsOpen}
          title={problemsOpen ? "Hide the list" : "Show which files and why"}
          onclick={() => (problemsOpen = !problemsOpen)}
        >
          <TriangleAlert size={14} aria-hidden="true" />
          {workspace.problems.length === 1
            ? "1 problem in the workspace's files"
            : `${workspace.problems.length} problems in the workspace's files`}
        </button>
      </footer>
    {/if}
  {:else if !inventory.openError}
    <p class="hint" data-needs-workspace>
      No workspace is open. Open or create one from the welcome view, or from
      “No workspace” above, to see its hosts here.
    </p>
  {/if}
</div>

{#if ghost}
  <div class="ghost" style:left="{ghost.x + 12}px" style:top="{ghost.y + 8}px">
    {ghost.label}
  </div>
{/if}

{#if menu}
  <Menu
    entries={menuEntries(menu)}
    x={menu.x}
    y={menu.y}
    label={menu.hosts ? `${menu.hosts.length} hosts` : "Actions"}
    attributes={{ "data-menu-hosts": menu.hosts?.length }}
    onclose={() => (menu = null)}
  />
{/if}

<style>
  .hosts {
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
    padding: var(--space-1-5) var(--space-1-5) var(--space-1-5) var(--space-2);
    border-bottom: 1px solid var(--border);
  }

  /* The workspace's name, as long as there is room; Add stays whole. */
  header :global(.workspace) {
    flex: 0 1 auto;
    min-width: 0;
    margin-right: auto;
    padding: 0 var(--space-1-5);
    font-weight: var(--weight-semibold);
    font-size: var(--text-sm);
  }

  .filtering {
    display: grid;
    gap: var(--space-1-5);
    padding: var(--space-2);
    border-bottom: 1px solid var(--border);
  }

  .field {
    display: flex;
    align-items: center;
    height: var(--control-height);
    gap: var(--space-1-5);
    padding: 0 var(--space-1-5) 0 var(--space-2);
    background: var(--input);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    color: var(--muted);
  }

  .field:focus-within {
    border-color: var(--accent);
  }

  .field input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    height: 100%;
    padding: 0;
    font-size: var(--text-sm);
    outline: none;
  }

  .field input::-webkit-search-cancel-button {
    display: none;
  }

  .field .clear {
    display: inline-grid;
    place-items: center;
    width: var(--control-height-small);
    height: var(--control-height-small);
    min-height: 0;
    padding: 0;
    border: 0;
    background: none;
    color: var(--muted);
  }

  /* The saved filters, as words over the list: the one applied is
     underlined. */
  .chips {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--space-3);
  }

  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-0-5);
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-height: var(--control-height-small);
    padding: 0;
    border: 0;
    border-bottom: 2px solid transparent;
    border-radius: 0;
    background: none;
    font-size: var(--text-xs);
    color: var(--muted);
  }

  .chip:hover:not(:disabled) {
    color: var(--text);
  }

  .chip[aria-pressed="true"] {
    color: var(--text);
    border-bottom-color: var(--accent);
  }

  .filter-actions {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
  }

  .filter-actions .count {
    flex: 1;
    color: var(--muted);
    font-size: var(--text-xs);
    white-space: nowrap;
  }

  .selection {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-1-5) var(--space-1) var(--space-2-5);
    border-top: 1px solid var(--border);
    background: var(--selected);
  }

  .selection .count {
    flex: 1;
    min-width: 0;
    font-size: var(--text-xs);
  }

  .tree {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--space-1) 0;
  }

  .tree.drop-target {
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }

  .empty {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding: var(--space-3);
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .empty p {
    margin: 0;
  }

  .hint,
  .error {
    margin: var(--space-3) var(--space-2);
    color: var(--muted);
  }

  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }

  .edit-error {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1-5);
    margin: var(--space-2) var(--space-2) 0;
    font-size: var(--text-xs);
  }

  .edit-error span {
    flex: 1;
  }

  .notice {
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .unavailable {
    margin: var(--space-2) var(--space-2) 0;
    border: 1px solid var(--warning-border);
    border-radius: var(--radius-md);
    background: var(--warning-bg);
    padding: var(--space-1-5) var(--space-2);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .unavailable-line {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1-5);
    margin: 0;
    color: var(--warning);
  }

  .unavailable-explanation {
    margin: var(--space-1) 0 0;
    color: var(--text);
  }

  .unavailable button {
    margin-top: var(--space-1-5);
  }

  .move-report {
    margin: var(--space-2) var(--space-2) 0;
    border: 1px solid var(--warning-border);
    border-radius: var(--radius-md);
    background: var(--warning-bg);
    padding: var(--space-1-5) var(--space-2);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .move-report-line {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1-5);
    margin: 0;
    color: var(--warning);
  }

  .move-report-line span {
    flex: 1;
  }

  .move-report ul {
    margin: var(--space-1) 0 0;
    padding-left: var(--space-4);
  }

  .problems {
    border-top: 1px solid var(--warning-border);
    background: var(--warning-bg);
    font-size: var(--text-xs);
  }

  .problems-line {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    width: 100%;
    border: 0;
    border-radius: 0;
    background: none;
    min-height: 0;
    justify-content: normal;
    padding: var(--space-1-5) var(--space-2-5);
    color: var(--warning);
    text-align: left;
  }

  .problems ul {
    margin: 0;
    padding: var(--space-1-5) var(--space-2-5) 0 var(--space-5);
    max-height: 10rem;
    overflow: auto;
    overflow-wrap: anywhere;
    color: var(--text);
  }

  .ghost {
    position: fixed;
    z-index: 30;
    pointer-events: none;
    padding: var(--space-0-5) var(--space-2);
    font-size: var(--text-xs);
    background: var(--surface);
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
    opacity: 0.9;
  }
</style>
