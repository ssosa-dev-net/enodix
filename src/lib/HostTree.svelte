<script lang="ts">
  import ChevronDown from "@lucide/svelte/icons/chevron-down";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";
  import PanelBottomOpen from "@lucide/svelte/icons/panel-bottom-open";
  import { untrack } from "svelte";
  import RoleIcon from "./RoleIcon.svelte";
  import {
    clickHost,
    folderShown,
    hostRole,
    hostSafety,
    hostShown,
    inventory,
    isHostSelected,
    select,
    type Item,
  } from "./inventory.svelte";
  import {
    rowPath,
    rowWindow,
    scrollToRow,
    treeRows,
    VIRTUAL_FROM,
  } from "./treeRows";
  import {
    folderEnvironments,
    rowEnvironment,
    type RowEnvironment,
  } from "./environments";
  import { ENVIRONMENT_NAMES } from "./paste";
  import { parentPath, type Folder, type Host } from "./workspace";

  interface Props {
    tree: Folder;
    /** The element the tree scrolls in (the Hosts view's `nav`). */
    scroller: HTMLElement | undefined;
    onconnect: (host: Host) => void;
    /** Opens the details sheet on an item (the row's details control). */
    ondetails: (item: Item) => void;
  }

  let { tree, scroller, onconnect, ondetails }: Props = $props();

  // Every row the tree shows, in order; with many of them only those on
  // screen are drawn (#146), the rest stand in as space above and below.
  const rows = $derived(
    treeRows(tree, inventory.expanded, folderShown, hostShown),
  );
  const virtual = $derived(rows.length >= VIRTUAL_FROM);

  let list = $state<HTMLUListElement>();
  let scrollTop = $state(0);
  let viewHeight = $state(0);
  /** Where the list starts in the scroller's content. */
  let listTop = $state(0);
  /** A row's height, measured from the rows drawn (the font and zoom set
   * it); every row is given it while only some are drawn. */
  let rowHeight = $state(28);

  const shown = $derived(
    virtual
      ? rowWindow(rows.length, scrollTop - listTop, viewHeight, rowHeight)
      : { start: 0, end: rows.length },
  );

  function measure() {
    if (!scroller || !list) return;
    scrollTop = scroller.scrollTop;
    viewHeight = scroller.clientHeight;
    listTop =
      list.getBoundingClientRect().top -
      scroller.getBoundingClientRect().top +
      scroller.scrollTop;
  }

  $effect(() => {
    const element = scroller;
    if (!element) return;
    const onscroll = () => (scrollTop = element.scrollTop);
    element.addEventListener("scroll", onscroll, { passive: true });
    const resized = new ResizeObserver(measure);
    resized.observe(element);
    measure();
    return () => {
      element.removeEventListener("scroll", onscroll);
      resized.disconnect();
    };
  });

  const environmentOf = (id: string) => hostSafety(id)?.environment ?? null;
  const folders = $derived(folderEnvironments(tree, environmentOf));
  /** The first row wholly in sight once the list is scrolled: the row that
   * said the environment may be above it. -1: not scrolled. */
  const firstInSight = $derived(
    scrollTop > listTop ? Math.ceil((scrollTop - listTop) / rowHeight) : -1,
  );

  // The rows drawn tell the height every row is given.
  $effect(() => {
    void shown;
    if (!list) return;
    let tallest = 0;
    for (const button of list.querySelectorAll<HTMLElement>(
      ":scope > li > button:first-child",
    )) {
      tallest = Math.max(tallest, button.offsetHeight);
    }
    untrack(() => {
      if (tallest > 0 && Math.abs(tallest - rowHeight) > 0.5) {
        rowHeight = tallest;
      }
    });
  });

  // The selected item stays in sight: with only some rows drawn, its row
  // is not in the page to be scrolled to until the tree is scrolled there.
  $effect(() => {
    const selected = inventory.selected;
    if (!selected || !scroller) return;
    untrack(() => {
      if (!virtual) return;
      const path = selected.kind === "host" ? selected.id : selected.path;
      const index = rows.findIndex((row) => rowPath(row) === path);
      if (index < 0) return;
      const to = scrollToRow(
        index,
        rowHeight,
        listTop,
        scroller.scrollTop,
        scroller.clientHeight,
      );
      if (to !== null) {
        scroller.scrollTop = to;
        scrollTop = scroller.scrollTop;
      }
    });
  });

  const indent = (depth: number) => `${0.6 + depth * 0.9}rem`;

  function folderSelected(path: string) {
    const selected = inventory.selected;
    return selected?.kind === "folder" && selected.path === path;
  }

  /** Ctrl or Shift on a folder does what a plain click does (#110). */
  function clickFolder(child: Folder) {
    select({ kind: "folder", path: child.path });
    inventory.expanded[child.path] = !inventory.expanded[child.path];
  }

  function onkeydown(event: KeyboardEvent, host: Host) {
    if (event.key === "Enter") {
      event.preventDefault();
      onconnect(host);
    }
  }
</script>

{#snippet detailsControl(item: Item, path: string, name: string)}
  <!-- Beside the row rather than in it (a button cannot hold a button);
       shown while the row is hovered, focused or selected. -->
  <button
    class="row-details"
    data-row-details={path}
    aria-label="Details of {name}"
    title="Details (Ctrl+Shift+D)"
    tabindex="-1"
    onclick={() => ondetails(item)}
    ><PanelBottomOpen size={14} aria-hidden="true" /></button
  >
{/snippet}

{#snippet environmentMark(
  says: RowEnvironment,
  on: "host" | "folder",
  name: string,
)}
  {#if says.line}
    <!-- A folder called "Lab" says it already. -->
    {@const word = says.word && name.toLowerCase() !== says.line}
    <span
      class="env-line {says.line}"
      data-host-environment={on === "host" ? says.line : undefined}
      data-folder-environment={on === "folder" ? says.line : undefined}
      aria-hidden="true"
    ></span>
    <span
      class={word ? `env ${says.line}` : "visually-hidden"}
      data-environment-word={word ? says.line : undefined}
      >{ENVIRONMENT_NAMES[says.line].toLowerCase()}</span
    >
  {:else if says.someProduction}
    <span class="env production" data-environment-word="some"
      >some production</span
    >
  {/if}
{/snippet}

<!-- Rows carry data-item (what is dragged or acted on) and data-drop (the
     folder something dropped on them goes into); HostsView handles
     dragging and the context menu for the whole tree. Under a filter, only
     its hosts and the folders holding them show. Each row says where it is
     among all of them (aria-setsize, aria-posinset), drawn or not, so that
     a screen reader tells the place in the list as with every row in the
     page. -->
<ul
  bind:this={list}
  data-tree-rows={rows.length}
  data-tree-virtual={virtual || undefined}
  style:padding-top={virtual ? `${shown.start * rowHeight}px` : undefined}
  style:padding-bottom={virtual
    ? `${(rows.length - shown.end) * rowHeight}px`
    : undefined}
>
  {#each rows.slice(shown.start, shown.end) as row, i (rowPath(row))}
    {#if row.kind === "folder"}
      {@const child = row.folder}
      {@const says = rowEnvironment(
        row,
        parentPath(child.path),
        folders,
        environmentOf,
        folderSelected(child.path) || shown.start + i === firstInSight,
      )}
      <li
        style:height={virtual ? `${rowHeight}px` : undefined}
        aria-setsize={rows.length}
        aria-posinset={shown.start + i + 1}
      >
        <button
          class="folder"
          class:selected={folderSelected(child.path)}
          class:drop-target={inventory.dropTarget === child.path}
          aria-expanded={row.open}
          style:padding-left={indent(row.depth)}
          title={child.description ?? child.path}
          data-item="folder"
          data-path={child.path}
          data-drop={child.path}
          data-label={child.name}
          onclick={() => clickFolder(child)}
        >
          <span class="twisty" aria-hidden="true"
            >{#if row.open}<ChevronDown size={14} />{:else}<ChevronRight
                size={14}
              />{/if}</span
          >
          <span class="label">{child.name}</span>
          {@render environmentMark(says, "folder", child.name)}
        </button>
        {@render detailsControl(
          { kind: "folder", path: child.path },
          child.path,
          child.name,
        )}
      </li>
    {:else}
      {@const host = row.host}
      {@const role = hostRole(host.id)}
      {@const environment = environmentOf(host.id)}
      {@const selected = isHostSelected(host.id)}
      {@const says = rowEnvironment(
        row,
        row.parent,
        folders,
        environmentOf,
        selected ||
          inventory.filterView !== null ||
          shown.start + i === firstInSight,
      )}
      <li
        style:height={virtual ? `${rowHeight}px` : undefined}
        aria-setsize={rows.length}
        aria-posinset={shown.start + i + 1}
      >
        <button
          class="host"
          aria-pressed={selected}
          class:selected
          style:padding-left={indent(row.depth)}
          data-host={host.id}
          data-item="host"
          data-path={host.id}
          data-drop={row.parent}
          data-label={host.name}
          data-environment={environment ?? undefined}
          title={[host.address, role?.name, environment]
            .filter(Boolean)
            .join(" · ")}
          onclick={(event) =>
            clickHost(host.id, {
              toggle: event.ctrlKey || event.metaKey,
              range: event.shiftKey,
            })}
          ondblclick={() => onconnect(host)}
          onkeydown={(event) => onkeydown(event, host)}
        >
          <span class="twisty"></span>
          {#if role}
            <RoleIcon {role} />
          {/if}
          <span class="label">{host.name}</span>
          {@render environmentMark(says, "host", host.name)}
          <span class="address"><bdi>{host.address}</bdi></span>
        </button>
        {@render detailsControl(
          { kind: "host", id: host.id },
          host.id,
          host.name,
        )}
      </li>
    {/if}
  {/each}
</ul>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    position: relative;
  }

  /* At the row's right end while it is hovered; the address makes room. */
  .row-details {
    position: absolute;
    top: 2px;
    right: var(--space-1);
    width: 24px;
    height: 24px;
    min-height: 0;
    padding: 0;
    justify-content: center;
    background: var(--surface-raised);
    color: var(--muted);
    opacity: 0;
  }

  li:hover > .row-details,
  li:focus-within > .row-details {
    opacity: 1;
  }

  li:hover > button:has(~ .row-details) .address,
  li:focus-within > button:has(~ .row-details) .address {
    margin-right: 20px;
  }

  .row-details:hover:not(:disabled) {
    color: var(--text);
    background: var(--selected);
  }

  button {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    width: 100%;
    min-height: 28px;
    justify-content: normal;
    border: 0;
    border-radius: 0;
    background: none;
    padding: var(--space-0-5) var(--space-3) var(--space-0-5) var(--space-2);
    text-align: left;
    white-space: nowrap;
    user-select: none;
  }

  button:hover:not(:disabled) {
    background: var(--surface-raised);
  }

  button:focus-visible {
    outline-offset: -2px;
  }

  .selected,
  .selected:hover:not(:disabled) {
    background: var(--selected);
  }

  .selected .label {
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  .drop-target,
  .drop-target:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 25%, transparent);
  }

  .twisty {
    width: 14px;
    flex: none;
    display: inline-flex;
    color: var(--muted);
  }

  /* The name keeps its room until the address has given all of its own. */
  .label {
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .folder .label {
    font-weight: var(--weight-medium);
    color: var(--muted);
  }

  /* The environment's word, where its line starts. */
  .env {
    flex: none;
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  .env.production {
    color: var(--env-production-text);
  }

  .env.staging {
    color: var(--env-staging);
  }

  .env.lab {
    color: var(--env-lab);
  }

  .address {
    margin-left: auto;
    padding-left: var(--space-2);
    color: var(--muted);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    flex: 0 9999 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    /* Cut at its beginning: the end is what tells two hosts apart. */
    direction: rtl;
  }
</style>
