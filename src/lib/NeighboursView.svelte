<script lang="ts">
  // The neighbour list, in its tab (#684; one at a time): what is on which
  // port of the hosts that were asked, and whether the workspace has it.
  // What it lacks can be chosen, named and added as hosts; what may be a
  // host already is only shown as such. Nothing is written before "Add".
  import { dateTimeText } from "./when";
  import {
    addNeighbours,
    inventory,
    openNeighbourSearch,
    revealHost,
    workspaceHere,
  } from "./inventory.svelte";
  import { liveJobs } from "./jobs.svelte";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import {
    asNewHost,
    clearNeighbours,
    deviceName,
    neighbourList,
    planNeighbours,
    type AddPlan,
    type AddReport,
    type Device,
    type Likely,
    type Link,
    type NeighbourList,
  } from "./neighbours";
  import { visible } from "./visible";
  import { sameName, type Folder } from "./workspace";

  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  type Show = "all" | Device["standing"]["kind"];

  let list = $state<NeighbourList | null>(null);
  let error = $state<string | null>(null);
  let query = $state("");
  let show = $state<Show>("all");
  /** The devices ticked, by key. */
  let ticked = $state<Record<string, boolean>>({});
  /** The folder the empty list offers to search ("" = the workspace). */
  let searched = $state("");
  let clearing = $state(false);
  let busy = $state(false);

  /** The form the ticked devices are added with. */
  let adding = $state<{
    folder: string;
    rows: {
      key: string;
      name: string;
      address: string;
      platform: string;
      addresses: string[];
    }[];
  } | null>(null);
  let plan = $state<AddPlan | null>(null);
  let planError = $state<string | null>(null);
  let report = $state<AddReport | null>(null);

  closesWithWorkspace(
    () => (adding ? "the form for the neighbours to add as hosts" : null),
    () => adding !== null,
    "neighbours",
  );

  const tree = $derived(inventory.workspace?.tree);
  /** Every folder of the tree, the root first. */
  function folders(tree: Folder): Folder[] {
    return [tree, ...tree.folders.flatMap(folders)];
  }
  const platforms = $derived(
    (inventory.workspace?.platforms ?? []).map(
      (platform) => platform.definition.name,
    ),
  );

  let latest = 0;
  $effect(() => {
    // A search kept something, or a host was added, changed or moved.
    void liveJobs.neighbours;
    void inventory.workspace?.revision;
    const mine = ++latest;
    neighbourList(workspace).then(
      (found) => {
        if (mine !== latest) return;
        list = found;
        error = null;
      },
      (reason) => {
        if (mine === latest) error = String(reason);
      },
    );
  });

  const devices = $derived(
    new Map((list?.devices ?? []).map((device) => [device.key, device])),
  );
  const hostNames = $derived(
    new Map((list?.hosts ?? []).map((host) => [host.id, host.name])),
  );

  interface Row {
    link: Link;
    device: Device;
  }

  const links = $derived<Row[]>(
    (list?.links ?? []).flatMap((link) => {
      const device = devices.get(link.device);
      return device ? [{ link, device }] : [];
    }),
  );

  function matches({ link, device }: Row): boolean {
    const words = query.trim().toLowerCase().split(/\s+/);
    const text = [
      hostNames.get(link.host),
      link.host,
      link.localPort,
      link.port,
      link.portDescription,
      device.name,
      device.chassis,
      device.serial,
      device.hardware,
      ...device.addresses,
    ]
      .join(" ")
      .toLowerCase();
    return words.every((word) => text.includes(word));
  }

  const rows = $derived(
    links.filter(
      (row) =>
        (show === "all" || row.device.standing.kind === show) && matches(row),
    ),
  );
  const count = (kind: Show) =>
    (list?.devices ?? []).filter((device) => device.standing.kind === kind)
      .length;

  /** The devices to add: ticked, and still missing. */
  const chosen = $derived(
    (list?.devices ?? []).filter(
      (device) => ticked[device.key] && device.standing.kind === "missing",
    ),
  );
  /** The missing devices of the rows shown. */
  const shownMissing = $derived([
    ...new Set(
      rows
        .filter((row) => row.device.standing.kind === "missing")
        .map((row) => row.device.key),
    ),
  ]);
  const allTicked = $derived(
    shownMissing.length > 0 && shownMissing.every((key) => ticked[key]),
  );

  function tickAll(on: boolean) {
    for (const key of shownMissing) ticked[key] = on;
  }

  /** The hosts of the list with something to say of their last search. */
  const remarks = $derived(
    (list?.hosts ?? []).filter((host) => host.failed || host.notes.length > 0),
  );

  const when = (at: string) => dateTimeText(new Date(at));

  const EVIDENCE = {
    serial: "serial number",
    address: "address",
    name: "name",
  } as const;

  function signs(host: Likely): string {
    const same = host.evidence.map((sign) => EVIDENCE[sign]).join(" and ");
    const against = host.against.length
      ? `, but ${host.against.join("; ")}`
      : "";
    return `same ${same}${against}`;
  }

  function search() {
    if (!tree) return;
    const chosen = folders(tree).find((f) => f.path === searched) ?? tree;
    openNeighbourSearch({ kind: "folder", path: chosen.path }, chosen.name);
  }

  function searchAgain() {
    const ids = (list?.hosts ?? []).map((host) => host.id);
    openNeighbourSearch(
      { kind: "hosts", ids },
      ids.length === 1 ? (hostNames.get(ids[0]) ?? ids[0]) : "the hosts asked",
    );
  }

  async function clear() {
    clearing = false;
    try {
      await clearNeighbours(workspace);
      list = await neighbourList(workspace);
      ticked = {};
      error = null;
    } catch (reason) {
      error = String(reason);
    }
  }

  function startAdding() {
    report = null;
    adding = {
      folder: "",
      rows: chosen.map((device) => {
        const host = asNewHost(device);
        return {
          key: device.key,
          name: host.name,
          address: host.address,
          platform: host.platform ?? "",
          addresses: device.addresses,
        };
      }),
    };
  }

  function stopAdding() {
    adding = null;
    plan = null;
    planError = null;
  }

  const wanted = () =>
    adding!.rows.map(({ name, address, platform }) => ({
      name,
      address,
      platform: platform.trim() || null,
    }));

  /** What is shown beside the form is always what "Add" writes: planned
   * again with every change of the form or of the workspace. */
  let planning = 0;
  $effect(() => {
    if (!adding) return;
    void inventory.workspace?.revision;
    const devices = wanted();
    const mine = ++planning;
    planNeighbours(workspace, adding.folder, devices).then(
      (found) => {
        if (mine !== planning) return;
        plan = found;
        planError = null;
      },
      (reason) => {
        if (mine !== planning) return;
        plan = null;
        planError = String(reason);
      },
    );
  });

  const writable = $derived(
    plan !== null &&
      plan.hosts.length === adding?.rows.length &&
      plan.hosts.length > 0 &&
      plan.hosts.every((host) => host.problem === null),
  );

  function leaveOut(key: string) {
    if (!adding) return;
    ticked[key] = false;
    adding.rows = adding.rows.filter((row) => row.key !== key);
    if (adding.rows.length === 0) stopAdding();
  }

  async function add() {
    if (!adding || !plan || busy) return;
    busy = true;
    planError = null;
    try {
      report = await addNeighbours(
        workspace,
        adding.folder,
        wanted(),
        plan.digest,
      );
      ticked = {};
      stopAdding();
    } catch (reason) {
      planError = String(reason);
    } finally {
      busy = false;
    }
  }

  const hosts = (n: number) => (n === 1 ? "1 host" : `${n} hosts`);
</script>

<div
  class="view"
  data-view="neighbours"
  data-step={adding ? "add" : "list"}
  data-neighbour-links={list?.links.length}
>
  <section class="inner" aria-labelledby="neighbours-title">
    <h2 id="neighbours-title">Neighbours</h2>

    {#if adding}
      <p class="note">
        Each becomes a new host with the name, address and platform below.
        Nothing is written until you press Add. Names and addresses are what the
        devices say of themselves over LLDP and CDP, which nothing proves: check
        them before you log in to one.
      </p>
      <label class="folder">
        <span>Folder</span>
        <select name="neighbours-folder" bind:value={adding.folder}>
          {#each tree ? folders(tree) : [] as entry (entry.path)}
            <option value={entry.path}
              >{entry.path === ""
                ? `${entry.name} (top level)`
                : entry.path}</option
            >
          {/each}
        </select>
      </label>
      <div class="scroll">
        <table>
          <thead>
            <tr
              ><th>Name</th><th>Address</th><th>Platform</th><th
                >What is written</th
              ><th></th></tr
            >
          </thead>
          <tbody>
            {#each adding.rows as row, index (row.key)}
              {@const planned = plan?.hosts[index]}
              <tr data-neighbour-add={row.key}>
                <td
                  ><input
                    name="neighbour-name"
                    aria-label="Name"
                    autocomplete="off"
                    spellcheck="false"
                    bind:value={row.name}
                  /></td
                >
                <td>
                  <input
                    name="neighbour-address"
                    aria-label="Address of {row.name}"
                    autocomplete="off"
                    spellcheck="false"
                    list={row.addresses.length > 1
                      ? `neighbour-addresses-${index}`
                      : undefined}
                    bind:value={row.address}
                  />
                  {#if row.addresses.length > 1}
                    <datalist id="neighbour-addresses-{index}">
                      {#each row.addresses as address (address)}
                        <option value={address}></option>
                      {/each}
                    </datalist>
                  {/if}
                </td>
                <td>
                  <select
                    name="neighbour-platform"
                    aria-label="Platform of {row.name}"
                    bind:value={row.platform}
                  >
                    <option value="">The folder's, if it has one</option>
                    {#each platforms as platform (platform)}
                      <option value={platform}>{platform}</option>
                    {/each}
                    {#if row.platform && !platforms.some( (name) => sameName(name, row.platform) )}
                      <option value={row.platform}>{row.platform}</option>
                    {/if}
                  </select>
                </td>
                <td class="details">
                  {#if planned?.problem}
                    <span class="problem" data-neighbour-problem
                      >{visible(planned.problem)}</span
                    >
                  {:else if planned}
                    <code data-neighbour-file>{visible(planned.file)}</code>
                    {#each planned.warnings as warning (warning)}
                      <span class="warning" data-neighbour-warning
                        >{visible(warning)}</span
                      >
                    {/each}
                  {/if}
                </td>
                <td>
                  <button
                    type="button"
                    data-neighbour-leave-out={row.key}
                    onclick={() => leaveOut(row.key)}>Leave out</button
                  >
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if plan?.credentialProfile}
        <p class="note" data-neighbours-profile={plan.credentialProfile}>
          In this folder they take the credential profile <strong
            >{visible(plan.credentialProfile)}</strong
          >: connecting to one sends that login to its address.
        </p>
      {/if}
      {#if planError}
        <p class="error" role="alert" data-neighbours-add-error>{planError}</p>
      {/if}
      <div class="actions">
        <button type="button" data-neighbours="cancel" onclick={stopAdding}
          >Cancel</button
        >
        <button
          type="button"
          class="primary"
          data-neighbours="add"
          disabled={busy || !writable}
          onclick={add}>Add {hosts(adding.rows.length)}</button
        >
      </div>
    {:else if list === null}
      <p class="note">{error ? "" : "Loading…"}</p>
    {:else if list.hosts.length === 0}
      <div class="empty" data-neighbours-empty>
        <p class="note">
          No host has been asked for its neighbours yet. A search logs in to
          each host of a folder as any job does, shows what the device heard
          over LLDP and CDP, and lists here what is connected to which port. It
          configures nothing and leaves the workspace as it is: you choose what
          to add as hosts.
        </p>
        <div class="row">
          <select
            name="neighbours-search-folder"
            aria-label="Folder to search"
            bind:value={searched}
          >
            {#each tree ? folders(tree) : [] as entry (entry.path)}
              <option value={entry.path}
                >{entry.path === ""
                  ? `${entry.name} (all hosts)`
                  : entry.path}</option
              >
            {/each}
          </select>
          <button
            type="button"
            class="primary"
            data-neighbours="search"
            onclick={search}>Find neighbours…</button
          >
        </div>
      </div>
    {:else}
      {#if report}
        {@const added = report.hosts.filter((host) => host.id !== null)}
        <div class="report" role="status" data-neighbours-added={added.length}>
          <p>
            Added {hosts(added.length)}{added.length
              ? `: ${visible(added.map((host) => host.name).join(", "))}`
              : ""}.
          </p>
          {#each report.hosts.filter((host) => host.error) as host (host.name)}
            <p class="error">
              {visible(host.name)} was not added: {visible(host.error ?? "")}
            </p>
          {/each}
          {#if report.reloadError}
            <p class="error">
              The files were written, but the workspace could not be read again: {report.reloadError}
            </p>
          {/if}
        </div>
      {/if}
      <div class="bar">
        <input
          type="search"
          name="neighbours-query"
          aria-label="Filter the neighbours"
          placeholder="Filter by host, port, name or address"
          autocomplete="off"
          spellcheck="false"
          bind:value={query}
        />
        <select
          name="neighbours-show"
          aria-label="Which neighbours"
          bind:value={show}
        >
          <option value="all">All ({list.devices.length})</option>
          <option value="missing"
            >Not in the workspace ({count("missing")})</option
          >
          <option value="uncertain"
            >May be in the workspace ({count("uncertain")})</option
          >
          <option value="known">In the workspace ({count("known")})</option>
        </select>
        <button
          type="button"
          data-neighbours="again"
          title="Ask the hosts of this list again, as a job"
          onclick={searchAgain}>Search again…</button
        >
        <button
          type="button"
          data-neighbours="clear"
          onclick={() => (clearing = true)}>Clear list…</button
        >
      </div>
      {#if clearing}
        <div class="question" role="alert" data-neighbours-clear-question>
          <p>
            Forget what these {hosts(list.hosts.length)} told? The workspace stays
            as it is.
          </p>
          <div class="actions">
            <button type="button" data-neighbours="clear-yes" onclick={clear}
              >Clear list</button
            >
            <button type="button" onclick={() => (clearing = false)}
              >Cancel</button
            >
          </div>
        </div>
      {/if}
      {#if remarks.length > 0}
        <details class="remarks" data-neighbours-remarks={remarks.length}>
          <summary
            >{remarks.length === 1
              ? "1 host did not answer everything"
              : `${remarks.length} hosts did not answer everything`}</summary
          >
          <ul>
            {#each remarks as host (host.id)}
              <li data-neighbours-remark={host.id}>
                <strong>{visible(host.name)}</strong>:
                {#if host.failed}
                  <span class="problem"
                    >{visible(host.failed.reason)} ({when(
                      host.failed.at,
                    )}).</span
                  >
                  {host.answered
                    ? `What is listed is from ${when(host.answered)}.`
                    : ""}
                {/if}
                {visible(host.notes.join("; "))}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
      <div class="scroll">
        <table>
          <thead>
            <tr>
              <th
                >{#if shownMissing.length > 0}<input
                    type="checkbox"
                    name="neighbours-all"
                    aria-label="Choose every neighbour shown that is not in the workspace"
                    checked={allTicked}
                    onchange={(event) => tickAll(event.currentTarget.checked)}
                  />{/if}</th
              ><th>Host</th><th>Port</th><th>Neighbour</th><th>Its port</th><th
                >Address</th
              ><th>Heard over</th><th>In the workspace</th>
            </tr>
          </thead>
          <tbody>
            {#each rows as { link, device }, index (index)}
              {@const standing = device.standing}
              <tr
                data-neighbour={device.key}
                data-host={link.host}
                data-port={link.localPort}
                data-standing={standing.kind}
              >
                <td>
                  {#if standing.kind === "missing"}
                    <input
                      type="checkbox"
                      data-neighbour-tick={device.key}
                      aria-label="Choose {visible(deviceName(device))}"
                      bind:checked={ticked[device.key]}
                    />
                  {/if}
                </td>
                <td>
                  <button
                    type="button"
                    class="link"
                    title="Show in the tree"
                    onclick={() => revealHost(link.host)}
                    >{visible(hostNames.get(link.host) ?? link.host)}</button
                  >
                </td>
                <td>{visible(link.localPort)}</td>
                <td title={visible(device.description ?? "")}>
                  <span data-neighbour-name>{visible(deviceName(device))}</span>
                  {#if device.hardware}
                    <span class="meta">{visible(device.hardware)}</span>
                  {/if}
                </td>
                <td>
                  {visible(link.port ?? "")}
                  {#if link.portDescription}
                    <span class="meta">{visible(link.portDescription)}</span>
                  {/if}
                </td>
                <td>{visible(device.addresses.join(", "))}</td>
                <td>{link.heard.join(", ").toUpperCase()}</td>
                <td data-neighbour-standing>
                  {#if standing.kind === "known"}
                    <button
                      type="button"
                      class="link"
                      title={signs(standing.host)}
                      onclick={() => revealHost(standing.host.id)}
                      >{visible(standing.host.name)}</button
                    >
                  {:else if standing.kind === "uncertain"}
                    May be
                    {#each standing.hosts as host (host.id)}
                      <span class="maybe">
                        <button
                          type="button"
                          class="link"
                          title={visible(host.id)}
                          onclick={() => revealHost(host.id)}
                          >{visible(host.name)}</button
                        >
                        <span class="meta">{visible(signs(host))}</span>
                      </span>
                    {/each}
                  {:else}
                    <span class="missing">No</span>
                  {/if}
                </td>
              </tr>
            {:else}
              <tr
                ><td></td><td colspan="7" class="meta" data-neighbours-none
                  >{links.length === 0
                    ? "The hosts asked told of no neighbours."
                    : "No neighbour matches."}</td
                ></tr
              >
            {/each}
          </tbody>
        </table>
      </div>
      <div class="actions">
        <span class="meta"
          >Asked: {hosts(list.hosts.length)}. A neighbour is listed as its
          device names itself.</span
        >
        <button
          type="button"
          class="primary"
          data-neighbours="choose"
          disabled={chosen.length === 0}
          title={chosen.length === 0
            ? "Tick neighbours that are not in the workspace first"
            : undefined}
          onclick={startAdding}
          >{chosen.length === 0
            ? "Add as hosts…"
            : `Add ${chosen.length} as ${chosen.length === 1 ? "a host" : "hosts"}…`}</button
        >
      </div>
    {/if}

    {#if error}
      <p class="error" role="alert" data-neighbours-error>{error}</p>
    {/if}
  </section>
</div>

<style>
  .view {
    height: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  .inner {
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  p {
    margin: 0;
    line-height: 1.5;
  }

  .note,
  .meta,
  .details {
    color: var(--muted);
  }

  .note {
    max-width: 70rem;
  }

  .meta {
    display: block;
    font-size: var(--text-xs);
  }

  .empty,
  .report,
  .question {
    display: grid;
    gap: var(--space-2);
  }

  .bar,
  .row,
  .folder {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .bar input {
    flex: 1;
    min-width: 12rem;
  }

  .question {
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border-strong);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius-md);
    background: var(--surface);
  }

  .remarks {
    flex: none;
    max-height: 30%;
    overflow: auto;
  }

  .remarks ul {
    margin: 0;
    padding-left: var(--space-4);
    overflow-wrap: anywhere;
  }

  .scroll {
    overflow: auto;
    min-height: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th,
  td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    vertical-align: top;
    overflow-wrap: anywhere;
  }

  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    font-weight: var(--weight-semibold);
    white-space: nowrap;
  }

  td input:not([type="checkbox"]),
  td select {
    width: 100%;
    min-width: 8rem;
    box-sizing: border-box;
  }

  td button {
    white-space: nowrap;
  }

  .maybe,
  .warning {
    display: block;
  }

  .warning {
    color: var(--warning);
  }

  .missing {
    font-weight: var(--weight-semibold);
  }

  .link {
    min-height: 0;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    text-align: left;
    text-decoration: underline;
    cursor: pointer;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: var(--space-2);
  }

  .problem,
  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
