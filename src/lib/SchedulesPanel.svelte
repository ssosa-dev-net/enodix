<script lang="ts">
  import Button from "./Button.svelte";
  import IconButton from "./IconButton.svelte";
  import FoldingSection from "./FoldingSection.svelte";
  import X from "@lucide/svelte/icons/x";
  // The workspace's schedules on this computer (#329), in the Jobs side
  // view: a saved job or a config backup the system's scheduler runs by
  // itself. Each shows when it runs, when it is next due and how its last
  // run went; setting one shows its plan first, and the schedule runs only
  // that plan.

  import { lineLabel, type PlannedHost, type StoredRun } from "./jobs";
  import { sizeText } from "./files";
  import { visible } from "./visible";
  import { inventory, workspaceHere } from "./inventory.svelte";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { onlyTheVault } from "./policy.svelte";
  import { profiles } from "./profiles.svelte";
  import { openRunTab } from "./views";
  import { scheduleNotice } from "./scheduleNotice.svelte";
  import {
    DAYS,
    checkLines,
    dismissScheduleCheck,
    lastOutcome,
    leftOut,
    limitText,
    listSchedules,
    moveScheduleHere,
    nextDueText,
    planSchedule,
    removeSchedule,
    setSchedule,
    workText,
    type Day,
    type Schedule,
    type ScheduleLimit,
    type SchedulePlan,
    type SchedulesView,
    type ScheduledWork,
    type ScheduleWhen,
  } from "./schedules";

  let { runs = [] }: { runs?: StoredRun[] } = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  let view = $state<SchedulesView | null>(null);
  let error = $state<string | null>(null);
  let confirming = $state<string | null>(null);

  // The form: a new schedule, or a change to the one `editing` names.
  let form = $state(false);
  let editing = $state<string | null>(null);
  let name = $state("");
  /** "backup" or "job:<name>". */
  let what = $state("backup");
  let limitKind = $state<"all" | "folder" | "filter">("all");
  let limitValue = $state("");
  let whenKind = $state<ScheduleWhen["kind"]>("daily");
  let at = $state("02:00");
  let days = $state<Day[]>(["mon"]);
  let hours = $state(6);
  let production = $state(false);
  let guarded = $state(false);
  let allowSkipped = $state(false);
  let plan = $state<SchedulePlan | null>(null);
  let busy = $state(false);
  let formError = $state<string | null>(null);

  const jobs = $derived(inventory.workspace?.saved_jobs ?? []);
  const filters = $derived(inventory.workspace?.filters ?? []);
  const schedules = $derived(view?.schedules ?? []);
  /** Whether something was typed or chosen in the form open. */
  let typed = $state(false);
  closesWithWorkspace(
    () => {
      if (!form) return null;
      const edited = schedules.find((each) => each.id === editing);
      return `the form for ${edited ? `the schedule ${edited.name}` : "a new schedule"}`;
    },
    () => form && typed,
  );

  /** Only the newest answer counts. */
  let latest = 0;
  async function refresh() {
    const mine = ++latest;
    try {
      const listed = await listSchedules();
      if (mine !== latest) return;
      view = listed;
      error = null;
    } catch (reason) {
      if (mine === latest) error = String(reason);
    }
  }

  $effect(() => {
    void scheduleNotice.revision;
    // Whether a scheduled run has logins goes by both.
    void profiles.vault;
    void onlyTheVault();
    if (!inventory.workspace?.root) {
      latest += 1;
      view = null;
      return;
    }
    void refresh();
  });

  function work(): ScheduledWork {
    return what === "backup"
      ? { kind: "backup" }
      : { kind: "savedJob", name: what.slice("job:".length) };
  }

  function limit(): ScheduleLimit {
    return limitKind === "all"
      ? { kind: "all" }
      : { kind: limitKind, value: limitValue.trim() };
  }

  function when(): ScheduleWhen {
    switch (whenKind) {
      case "daily":
        return { kind: "daily", at };
      case "weekly":
        return {
          kind: "weekly",
          days: DAYS.map((entry) => entry.day).filter((day) =>
            days.includes(day),
          ),
          at,
        };
      case "everyHours":
        return { kind: "everyHours", hours: Number(hours), from: at };
    }
  }

  function begin(schedule: Schedule | null) {
    editing = schedule?.id ?? null;
    name = schedule?.name ?? "";
    what =
      schedule?.work.kind === "savedJob"
        ? `job:${schedule.work.name}`
        : schedule
          ? "backup"
          : jobs.length
            ? `job:${jobs[0].name}`
            : "backup";
    const kept = schedule?.limit;
    limitKind = kept && kept.kind !== "hosts" ? kept.kind : "all";
    limitValue =
      kept && (kept.kind === "folder" || kept.kind === "filter")
        ? kept.value
        : "";
    const timing = schedule?.when ?? { kind: "daily", at: "02:00" };
    whenKind = timing.kind;
    at = timing.kind === "everyHours" ? timing.from : timing.at;
    days = timing.kind === "weekly" ? [...timing.days] : ["mon"];
    hours = timing.kind === "everyHours" ? timing.hours : 6;
    production = schedule?.production ?? false;
    guarded = schedule?.guarded ?? false;
    allowSkipped = schedule?.allowSkipped ?? false;
    plan = null;
    formError = null;
    typed = false;
    form = true;
  }

  /** What the plan depends on changed: it must be shown again. */
  function changed() {
    plan = null;
  }

  async function review() {
    busy = true;
    formError = null;
    sentOpen = {};
    try {
      plan = await planSchedule(
        workspace,
        work(),
        limit(),
        production,
        guarded,
      );
    } catch (reason) {
      plan = null;
      formError = String(reason);
    } finally {
      busy = false;
    }
  }

  async function save() {
    if (!plan) return;
    busy = true;
    formError = null;
    try {
      await setSchedule(workspace, {
        id: editing,
        name: name.trim(),
        work: work(),
        limit: limit(),
        when: when(),
        digest: plan.digest,
        production,
        guarded,
        allowSkipped,
      });
      form = false;
      plan = null;
      await refresh();
    } catch (reason) {
      formError = String(reason);
    } finally {
      busy = false;
    }
  }

  async function remove(id: string) {
    confirming = null;
    try {
      await removeSchedule(workspace, id);
      error = null;
    } catch (reason) {
      error = String(reason);
    }
    const removed = error;
    await refresh();
    error ??= removed;
  }

  async function moveHere(id: string) {
    let failed: string | null = null;
    try {
      await moveScheduleHere(workspace, id);
    } catch (reason) {
      failed = String(reason);
    }
    await refresh();
    error ??= failed;
  }

  async function dismiss() {
    await dismissScheduleCheck().catch(() => {});
    await refresh();
  }

  const planProduction = $derived(plan ? leftOut(plan.plan, "production") : []);
  const planGuarded = $derived(plan ? leftOut(plan.plan, "guarded") : []);
  const otherSkipped = $derived(
    plan
      ? plan.plan.skipped.filter(
          (host) =>
            host.reason.kind !== "production" && host.reason.kind !== "guarded",
        )
      : [],
  );
  const untrusted = $derived(
    plan ? plan.plan.hosts.filter((host) => host.hostKeys) : [],
  );
  const lines = $derived(
    plan
      ? plan.plan.hosts.reduce(
          (sum, host) => sum + (host.lines?.length ?? 0),
          0,
        )
      : 0,
  );

  /** What the planned hosts are sent, or what is fetched from them, each
   * once with the hosts it is for. */
  const sent = $derived.by(() => {
    const groups: Record<string, { host: PlannedHost; names: string[] }> = {};
    for (const host of plan?.plan.hosts ?? []) {
      const key = JSON.stringify([
        host.lines,
        host.guarded?.map((hit) => hit.number),
        host.destination,
        host.fetchFrom,
        host.fetchInto,
      ]);
      (groups[key] ??= { host, names: [] }).names.push(host.name);
    }
    return Object.values(groups);
  });

  /** The groups of [`sent`] the user opened or closed. Only what is open is
   * drawn: thousands of hosts can each have lines of their own. */
  let sentOpen = $state<Record<string, boolean>>({});
  const isOpen = (host: PlannedHost) => sentOpen[host.id] ?? sent.length <= 20;
</script>

<FoldingSection
  data-schedules=""
  title="Schedules"
  count={schedules.length}
  toggle={{ "data-schedules-toggle": "" }}
>
  {#snippet actions()}
    {#if !form && view && !view.refused}
      <Button
        variant="ghost"
        size="compact"
        data-schedule-new
        title="Run a saved job or a config backup by itself, at set times"
        onclick={() => begin(null)}>New…</Button
      >
    {/if}
  {/snippet}
  {#if view?.refused}
    <p class="hint said" data-schedules-refused>{view.refused}</p>
  {/if}
  {#if scheduleNotice.text}
    <div class="notice" role="status" data-schedules-notice>
      <p>Saved job: {scheduleNotice.text}</p>
      <Button
        variant="ghost"
        size="compact"
        data-schedules-notice-dismiss
        onclick={() => (scheduleNotice.text = null)}>Dismiss</Button
      >
    </div>
  {/if}
  {#if view?.checked}
    <div class="notice" role="status" data-schedules-checked>
      {#each checkLines(view.checked) as line, index (index)}
        <p>{line}</p>
      {/each}
      <Button
        variant="ghost"
        size="compact"
        data-schedules-checked-dismiss
        onclick={() => void dismiss()}>Dismiss</Button
      >
    </div>
  {/if}
  {#if view?.vault && !view.refused}
    <p class="warning" data-schedules-vault>
      {#if onlyTheVault()}
        {onlyTheVault()}, and nobody is there to unlock it when a schedule runs,
        so each scheduled run is kept as not run.
      {:else}
        Your logins are in the vault, and nobody is there to unlock it when a
        schedule runs, so each scheduled run is kept as not run (vault locked).
        Schedules need the logins in the system keychain.
      {/if}
    </p>
  {/if}

  {#if form}
    <form
      class="form"
      data-schedule-form={editing ?? "new"}
      oninput={() => (typed = true)}
      onsubmit={(event) => {
        event.preventDefault();
        if (plan) void save();
        else void review();
      }}
    >
      <label>
        <span>Name</span>
        <input
          name="schedule-name"
          data-schedule-name
          bind:value={name}
          autocomplete="off"
          spellcheck="false"
          maxlength="100"
        />
      </label>
      <label>
        <span>Runs</span>
        <select data-schedule-what bind:value={what} onchange={changed}>
          {#each jobs as job (job.name)}
            <option value={`job:${job.name}`}>{job.name}</option>
          {/each}
          <option value="backup">Config backup</option>
        </select>
      </label>
      <label>
        <span>On</span>
        <select data-schedule-limit bind:value={limitKind} onchange={changed}>
          <option value="all"
            >{what === "backup" ? "Every host" : "The job's own hosts"}</option
          >
          <option value="folder">A folder</option>
          <option value="filter">A saved filter</option>
        </select>
      </label>
      {#if limitKind === "folder"}
        <label>
          <span>Folder</span>
          <input
            data-schedule-limit-value
            bind:value={limitValue}
            placeholder="Europe/Madrid"
            oninput={changed}
          />
        </label>
      {:else if limitKind === "filter"}
        <label>
          <span>Filter</span>
          <select
            data-schedule-limit-value
            bind:value={limitValue}
            onchange={changed}
          >
            {#each filters as filter (filter.name)}
              <option value={filter.name}>{filter.name}</option>
            {/each}
          </select>
        </label>
      {/if}
      <label>
        <span>When</span>
        <select data-schedule-when bind:value={whenKind}>
          <option value="daily">Every day</option>
          <option value="weekly">On some days of the week</option>
          <option value="everyHours">Every few hours</option>
        </select>
      </label>
      {#if whenKind === "weekly"}
        <fieldset class="days">
          <legend>Days</legend>
          {#each DAYS as entry (entry.day)}
            <label class="day">
              <input
                type="checkbox"
                data-schedule-day={entry.day}
                checked={days.includes(entry.day)}
                onchange={(event) => {
                  days = event.currentTarget.checked
                    ? [...days, entry.day]
                    : days.filter((day) => day !== entry.day);
                }}
              />{entry.name}
            </label>
          {/each}
        </fieldset>
      {/if}
      {#if whenKind === "everyHours"}
        <label>
          <span>Every</span>
          <input
            type="number"
            min="1"
            max="23"
            class="hours"
            data-schedule-hours
            bind:value={hours}
          />
          <span>hours</span>
        </label>
      {/if}
      <label>
        <span>{whenKind === "everyHours" ? "From" : "At"}</span>
        <input type="time" data-schedule-at bind:value={at} />
      </label>
      <label class="check">
        <input
          type="checkbox"
          data-schedule-production
          bind:checked={production}
          onchange={changed}
        />
        Run on production hosts too
      </label>
      <label class="check">
        <input
          type="checkbox"
          data-schedule-guarded
          bind:checked={guarded}
          onchange={changed}
        />
        Send the lines the command guard asks about
      </label>
      <label class="check">
        <input
          type="checkbox"
          data-schedule-allow-skipped
          bind:checked={allowSkipped}
        />
        Hosts left out do not count as a failure
      </label>

      {#if plan}
        <div class="plan" data-schedule-plan={plan.plan.hosts.length}>
          <p>
            Runs on {plan.plan.hosts.length}
            {plan.plan.hosts.length === 1 ? "host" : "hosts"},
            {plan.plan.defaultParallel} at a time ({lines}
            {lines === 1 ? "line" : "lines"} in all). Each run checks that the plan
            is still this one; once the job or its hosts change, it runs nothing until
            you review it again.
          </p>
          <ul>
            {#each plan.plan.hosts as host (host.id)}
              <li data-schedule-plan-host={host.id}>
                {visible(host.name)}
                <span class="meta">{visible(host.address)}</span>
              </li>
            {/each}
          </ul>
          {#each sent as { host, names } (host.id)}
            <details
              data-schedule-plan-sent={host.id}
              open={isOpen(host)}
              ontoggle={(event) =>
                (sentOpen[host.id] = event.currentTarget.open)}
            >
              <summary
                >{names.length === plan.plan.hosts.length
                  ? "Every host"
                  : visible(names.join(", "))}</summary
              >
              {#if isOpen(host) && host.destination && plan.plan.file}
                <p>
                  Gets the file <code>{visible(plan.plan.file.name)}</code>
                  ({sizeText(plan.plan.file.size)}) as
                  <code>{visible(host.destination)}</code>
                </p>
              {/if}
              {#if isOpen(host) && host.fetchFrom}
                <p>
                  <code>{visible(host.fetchFrom)}</code> is fetched into
                  <code>{visible(host.fetchInto ?? "")}</code>
                </p>
              {/if}
              {#if isOpen(host) && host.lines?.length}
                <ol>
                  {#each host.lines as line, index (index)}
                    <li>
                      <code>{visible(line.text)}</code>
                      {#if lineLabel(line.kind, plan.plan.step.kind)}
                        <span class="meta"
                          >{lineLabel(line.kind, plan.plan.step.kind)}</span
                        >
                      {/if}
                      {#if host.guarded?.some((hit) => hit.number === index + 1)}
                        <span class="warning">guarded</span>
                      {/if}
                    </li>
                  {/each}
                </ol>
              {/if}
            </details>
          {/each}
          {#if planProduction.length > 0}
            <p class="meta" data-schedule-plan-production>
              Production hosts left out: {planProduction.join(", ")}.
            </p>
          {/if}
          {#if planGuarded.length > 0}
            <p class="meta" data-schedule-plan-guarded>
              Left out for lines the command guard asks about: {planGuarded.join(
                ", ",
              )}.
            </p>
          {/if}
          {#each otherSkipped as host (host.id)}
            <p
              class="meta"
              data-schedule-plan-skipped={host.id}
              data-skip-reason={host.reason.kind}
            >
              {host.name}: {host.message}
            </p>
          {/each}
          {#each untrusted as host (host.id)}
            <p class="warning" data-schedule-plan-untrusted={host.id}>
              {host.name}: {host.hostKeys?.message} A scheduled run never trusts a
              key: connect once from a terminal first.
            </p>
          {/each}
          {#if production && plan.plan.production.length > 0}
            <p class="warning" data-schedule-plan-production-runs>
              Runs unattended on production hosts: {plan.plan.production.join(
                ", ",
              )}.
            </p>
          {/if}
          <p class="meta">
            Plan digest <code data-schedule-digest>{plan.digest}</code>
          </p>
        </div>
      {/if}
      <div class="actions">
        <Button
          size="compact"
          data-schedule-cancel
          onclick={() => {
            form = false;
            plan = null;
          }}>Cancel</Button
        >
        {#if plan}
          <Button
            type="submit"
            variant="primary"
            size="compact"
            data-schedule-save
            disabled={busy || !name.trim() || plan.plan.hosts.length === 0}
            >Set schedule</Button
          >
        {:else}
          <Button
            type="submit"
            variant="primary"
            size="compact"
            data-schedule-review
            disabled={busy}>Review the plan</Button
          >
        {/if}
      </div>
      {#if formError}
        <p class="error" role="alert" data-schedule-error>{formError}</p>
      {/if}
    </form>
  {:else if schedules.length === 0 && !view?.refused}
    <p class="hint" data-schedules-empty>
      Run a saved job or a config backup by itself, every day, on some days or
      every few hours: it is registered with this computer's scheduler and runs
      while you are logged on.
    </p>
  {:else}
    <ul>
      {#each schedules as schedule (schedule.id)}
        {@const last = lastOutcome(schedule, runs)}
        <li data-schedule={schedule.id} data-schedule-folder={schedule.folder}>
          <div class="row">
            <span class="name">{schedule.name}</span>
            <span class="meta"
              >{workText(schedule.work)} on {limitText(schedule.limit)} · {schedule.whenText}</span
            >
            <span
              class="meta"
              data-schedule-next={schedule.nextDue?.clock ?? ""}
              data-schedule-skipped={schedule.nextDue?.skipped ? "" : undefined}
              >Next: {nextDueText(schedule.nextDue)}</span
            >
            {#if last}
              <button
                class="last"
                data-schedule-last={last.kind}
                title="Open this run in a tab"
                onclick={() => openRunTab(last.run.id)}
                >Last: {last.text}</button
              >
            {:else}
              <span class="meta" data-schedule-last="none">Has not run yet</span
              >
            {/if}
            {#if last?.needsReview}
              <span class="warning" data-schedule-needs-review
                >The plan changed: review it again.</span
              >
            {/if}
            {#if schedule.folder === "other"}
              <span
                class="meta"
                data-schedule-elsewhere="other"
                title={schedule.workspace}
                >Runs another copy of this workspace, in {schedule.workspace}:
                change it from there.</span
              >
            {:else if schedule.folder === "left"}
              <span
                class="warning"
                data-schedule-elsewhere="left"
                title={schedule.workspace}
                >Set for {schedule.workspace}, which can't be found or holds
                another workspace: its runs fail until it is back or you run it
                here.</span
              >
            {/if}
          </div>
          {#if confirming === schedule.id}
            <Button
              variant="danger"
              size="compact"
              data-schedule-confirm-remove={schedule.id}
              onclick={() => void remove(schedule.id)}>Remove</Button
            >
            <Button
              variant="ghost"
              size="compact"
              data-schedule-keep={schedule.id}
              onclick={() => (confirming = null)}>Keep</Button
            >
          {:else}
            {#if !view?.refused && schedule.folder === "left"}
              <Button
                variant="ghost"
                size="compact"
                class="row-action"
                data-schedule-move-here={schedule.id}
                title="Run it on this folder from now on"
                onclick={() => void moveHere(schedule.id)}>Run it here</Button
              >
            {:else if !view?.refused && schedule.folder === "here"}
              <Button
                variant="ghost"
                size="compact"
                class="row-action"
                data-schedule-edit={schedule.id}
                title="Change it, or review its plan again"
                onclick={() => begin(schedule)}>Review…</Button
              >
            {/if}
            <IconButton
              icon={X}
              size="compact"
              class="row-action"
              data-schedule-remove={schedule.id}
              title="Remove this schedule and its task"
              label={`Remove ${schedule.name}`}
              onclick={() => (confirming = schedule.id)}
            />
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}
    <p class="error" role="alert" data-schedules-error>{error}</p>
  {/if}
</FoldingSection>

<style>
  .hint,
  .warning,
  .notice,
  .error {
    margin: var(--space-1-5) var(--space-3);
    font-size: var(--text-xs);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .hint {
    color: var(--muted);
  }

  .warning {
    color: var(--warning);
  }

  .error {
    color: var(--danger);
  }

  .notice p {
    margin: 0 0 var(--space-0-5);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    display: flex;
    align-items: center;
    gap: var(--space-0-5);
    padding: var(--space-0-5) var(--space-2) var(--space-0-5) var(--space-3);
  }

  .row {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .row span,
  .row .last {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row .warning {
    margin: 0;
  }

  .name {
    font-weight: var(--weight-semibold);
  }

  .meta {
    color: var(--muted);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .last {
    border-color: transparent;
    background: none;
    min-height: 0;
    padding: 0;
    text-align: left;
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .last:hover {
    color: var(--text);
  }

  .last[data-schedule-last="failed"],
  .last[data-schedule-last="leftOut"],
  .last[data-schedule-last="notRun"] {
    color: var(--warning);
  }

  /* The row's actions show on hover or focus. */
  li :global(.row-action) {
    visibility: hidden;
  }

  li:hover :global(.row-action),
  li:focus-within :global(.row-action) {
    visibility: visible;
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-3);
    font-size: var(--text-xs);
  }

  .form label {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
  }

  .form label > span:first-child {
    min-width: 3.5rem;
    color: var(--muted);
  }

  .form input:not([type="checkbox"]),
  .form select {
    flex: 1;
    min-width: 0;
  }

  .form input.hours {
    flex: 0 0 4rem;
  }

  .days {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin: 0;
    padding: var(--space-0-5) var(--space-1);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  .days legend {
    color: var(--muted);
  }

  .day {
    gap: var(--space-0-5);
  }

  .plan {
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    padding: var(--space-1) var(--space-1-5);
  }

  .plan p {
    margin: 0 0 var(--space-0-5);
    line-height: 1.5;
  }

  .plan .warning {
    margin: 0 0 var(--space-0-5);
  }

  .plan ul {
    margin: 0 0 var(--space-0-5);
  }

  .plan li {
    padding: 0;
    gap: var(--space-1);
  }

  .plan details {
    margin: 0 0 var(--space-0-5);
  }

  .plan ol {
    margin: 0;
    padding: 0 0 0 var(--space-3);
    max-height: 16rem;
    overflow: auto;
  }

  .plan ol li {
    display: list-item;
  }

  .plan code {
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-1);
  }

  /* The core's words, written to follow others. */
  .said::first-letter {
    text-transform: uppercase;
  }
</style>
