<script lang="ts">
  // A job tab (#69): the job from its start (the snippet or script to run,
  // the variables no host fills, the pre-flight list) to its progress and
  // results. Closing the tab while the job runs leaves it running: the Jobs
  // side view lists it, and opening it there shows its run.
  import { onDestroy, untrack } from "svelte";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import { sizeText } from "./files";
  import {
    cancelJob,
    DEFAULT_COMMAND_SECONDS,
    DEFAULT_PARALLEL,
    DEFAULT_FILE_PARALLEL,
    DEFAULT_QUIET_SECONDS,
    listScripts,
    MAX_PARALLEL,
    MAX_TIMEOUT_SECONDS,
    foundText,
    gitOutcomeText,
    outcomeText,
    planJob,
    SCRIPT_OUTPUT,
    stepTitle,
    type ErrorRule,
    type HostState,
    type HostTimeouts,
    type JobPlan,
    type JobSettings,
    type JobStep,
    type SaveOutcome,
    type ShownPlan,
    allLinesText,
    guardAsks,
    hostLinesText,
    hostsBelowText,
    jobGuardedLines,
    lineLabel,
    notTriedText,
    stateReason,
    stateText,
    type SpaceReading,
    type UploadVerification,
  } from "./jobs";
  import { forgetFinished, launchJob, type LiveJob } from "./jobs.svelte";
  import BackupChecks from "./BackupChecks.svelte";
  import CopyButton from "./CopyButton.svelte";
  import JobRoutes from "./JobRoutes.svelte";
  import JobSpace from "./JobSpace.svelte";
  import JumpLoginCards from "./JumpLoginCards.svelte";
  import LoginWarnings from "./LoginWarnings.svelte";
  import { JumpLogin } from "./jumpLogin.svelte";
  import {
    draftTitle,
    jobDrafts,
    runsAsTable,
    showPlan,
    started,
  } from "./jobTabs.svelte";
  import { closesWithWorkspace } from "./leftBehind.svelte";
  import { goOnAnyway, inventory } from "./inventory.svelte";
  import PlatformReview from "./PlatformReview.svelte";
  import GuardedLines from "./GuardedLines.svelte";
  import { focusUncovered } from "./overWindow";
  import { preferences } from "./preferences.svelte";
  import { visible } from "./visible";
  import SaveJobForm from "./SaveJobForm.svelte";
  import { approvalsChanged } from "./approvals.svelte";
  import { approvePlatform, type PlatformInUse } from "./workspace";
  import { openSettings, openView } from "./views";
  import { detachRun } from "./windows";
  import { policyRule } from "./policy.svelte";
  import { python, pythonOff, refreshPython } from "./python.svelte";
  import { SpaceCheck } from "./spaceCheck.svelte";
  import { stepsText } from "./steps";

  interface Props {
    /** The tab's subject: the key of its draft (see `jobTabs.svelte.ts`). */
    subject: string;
    /** Closes the tab; `quiet`: without saying a running job goes on. */
    onclose: (quiet?: boolean) => void;
  }

  let { subject, onclose }: Props = $props();
  const draft = untrack(() => jobDrafts[subject]);
  /** The workspace it was asked for in (#518). */
  const workspace = draft.workspace;
  const target = draft.target;
  const label = draft.label;

  type Step =
    "snippet" | "script" | "file" | "variables" | "preflight" | "running";

  const snippets = $derived(inventory.workspace?.snippets ?? []);
  const initial = draft.planned;
  /** Whether the job backs up configs (fixed for the tab's life). */
  const backingUp = draft.kind === "backup";
  /** Whether the job runs a script (fixed for the tab's life). */
  const scripting = draft.kind === "script";
  /** Whether the job fills in hosts from devices (fixed too). */
  const enriching = draft.kind === "enrich";
  /** Whether a Python process runs (a script, or filling in). */
  const usesPython = scripting || enriching;
  /** Whether it asks the hosts for their neighbours (fixed too). */
  const finding = draft.kind === "neighbours";
  /** Whether there is nothing to choose before pre-flight. */
  const fixed = backingUp || enriching || finding;
  /** Whether the job sends a file (fixed too). */
  const sending = draft.kind === "file";
  /** Whether it fetches a file from each host (fixed too). */
  const fetching = draft.kind === "fetch";
  /** Whether it moves a file (sends or fetches): one file per host. */
  const filing = sending || fetching;
  const initialStep = initial?.step.kind === "snippet" ? initial.step : null;
  const initialFile = initial?.step.kind === "sendFile" ? initial.step : null;
  const initialFetch = initial?.step.kind === "fetchFile" ? initial.step : null;
  let step = $state<Step>(
    fixed
      ? "preflight"
      : initial === null
        ? scripting
          ? "script"
          : filing
            ? "file"
            : "snippet"
        : initial.missingVariables.length > 0
          ? "variables"
          : "preflight",
  );
  /** The step to go back to from pre-flight. */
  const firstStep: Step = scripting ? "script" : filing ? "file" : "snippet";

  /** The local file to send, its destination folder and overwrite. */
  let filePath = $state(initialFile?.file ?? "");
  let destination = $state(initialFile?.destination ?? "");
  let overwrite = $state(initialFile?.overwrite ?? false);
  /** The file to fetch from each host, the local folder, and overwrite. */
  let fetchPath = $state(initialFetch?.path ?? "");
  let fetchFolder = $state(initialFetch?.folder ?? "");
  let fetchOverwrite = $state(initialFetch?.overwrite ?? false);
  /** Whether a snippet job carries on after errors the device prints. */
  let carryOn = $state(initialStep?.carryOn ?? false);

  async function browseFile() {
    const chosen = await openDialog({
      title: "Choose the file to send",
      multiple: false,
      directory: false,
    });
    if (typeof chosen === "string") filePath = chosen;
  }

  async function browseFolder() {
    const chosen = await openDialog({
      title: "Choose the folder to fetch into",
      multiple: false,
      directory: true,
    });
    if (typeof chosen === "string") fetchFolder = chosen;
  }

  /** The workspace's scripts, once listed. */
  let scripts = $state<string[] | null>(null);
  let scriptPath = $state(
    initial?.step.kind === "script" ? initial.step.path : "",
  );
  /** Why a script cannot run now (no usable Python), with how to fix it. */
  const scriptOff = $derived(usesPython ? pythonOff() : null);
  /** The policy lets no script of the workspace run (#176). */
  const notAllowed = $derived(
    scripting && policyRule("script_jobs") === "forbidden",
  );
  // The interpreter may have changed since the app started.
  if (usesPython) void refreshPython();
  if (scripting) {
    listScripts()
      .then((found) => {
        scripts = found;
        if (!scriptPath) byItself(() => (scriptPath = found[0] ?? ""));
      })
      .catch((reason) => {
        scripts = [];
        error = String(reason);
      });
  }

  /** Opens Preferences (its Python section) in a tab of its own. */
  function openPreferences() {
    openSettings("python");
  }
  let snippet = $state(
    untrack(() => initialStep?.name ?? snippets[0]?.name ?? ""),
  );
  const chosenSnippet = $derived(
    snippets.find((entry) => entry.name === snippet),
  );
  /** The chosen snippet's steps, if it has some: each host runs them (#162). */
  const chosenSteps = $derived(chosenSnippet?.steps ?? null);
  let answers = $state<Record<string, string>>({
    ...(initialStep?.answers ?? {}),
    ...Object.fromEntries(
      (initial?.missingVariables ?? []).map((name) => [name, ""]),
    ),
  });
  /** The plan the pre-flight shows: the shell keeps it under its id, and
   * Start runs exactly it (#121). */
  let plan = $state<ShownPlan | null>(initial);
  let productionConfirmed = $state(false);
  /** The user's yes to the lines that can take a device down (#120). */
  let guardedConfirmed = $state(false);
  /** Whether every host is logged in to, also once one refused the password
   * (#488). */
  let anyway = $state(draft.goOnAnyway ?? false);
  /** Whether the shell refused to start the plan shown (then it can be
   * planned again from here). */
  let refused = $state(false);
  /** How many hosts run at once. */
  // Before a plan, the default for this kind of job: a file job's differs,
  // and any other number would be sent as the job's own setting.
  let parallel = $state<number | null>(
    initial?.settings?.parallel ??
      initial?.defaultParallel ??
      (filing ? DEFAULT_FILE_PARALLEL : DEFAULT_PARALLEL),
  );
  /** What a saved job set for itself: kept even when it equals the default. */
  const savedParallel = initial?.settings?.parallel ?? null;
  const parallelValid = $derived(
    parallel !== null &&
      Number.isInteger(parallel) &&
      parallel >= 1 &&
      parallel <= MAX_PARALLEL,
  );
  /** The quiet time and the longest command the job sets, in seconds (null:
   * the platform's, else the app's: #157). */
  let quiet = $state<number | null>(initial?.settings?.quietTimeout ?? null);
  let longest = $state<number | null>(
    initial?.settings?.commandTimeout ?? null,
  );
  const timesValid = $derived(
    [quiet, longest].every(
      (seconds) =>
        seconds === null ||
        (Number.isInteger(seconds) &&
          seconds >= 1 &&
          seconds <= MAX_TIMEOUT_SECONDS),
    ),
  );
  /** Whether the job has times of its own to set (it drives devices). */
  const timed = $derived(!usesPython && !filing);
  /** What the job sets for itself: what differs from the built-in defaults. */
  const settings = $derived<JobSettings>({
    ...(timed && quiet !== null ? { quietTimeout: quiet } : {}),
    ...(timed && longest !== null ? { commandTimeout: longest } : {}),
    ...(parallel !== null &&
    // Against the app's own default, not the plan's: a replan with this
    // job's settings reports its own hosts at once as the default.
    (parallel === savedParallel ||
      parallel !== (filing ? DEFAULT_FILE_PARALLEL : DEFAULT_PARALLEL))
      ? { parallel }
      : {}),
  });
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** A jump host was logged in to while something else was under way. */
  let planOnceMore = false;

  /** The running (or finished) job, kept beyond this tab. */
  let live = $state<LiveJob | null>(null);
  const finished = $derived(live?.finished ?? false);
  const states = $derived<Record<string, HostState>>(live?.states ?? {});
  const outputs = $derived<Record<string, string>>(live?.outputs ?? {});
  const backups = $derived<Record<string, SaveOutcome>>(live?.backups ?? {});
  const gitStore = $derived(live?.gitStore ?? null);
  const waits = $derived<Record<string, string>>(live?.waits ?? {});
  const progress = $derived<Record<string, [number, number | null]>>(
    live?.progress ?? {},
  );

  /** What was chosen and typed for the job, to compare. */
  const entered = () =>
    JSON.stringify([
      [filePath, destination, overwrite],
      [fetchPath, fetchFolder, fetchOverwrite],
      [scriptPath, snippet, carryOn],
      // A value asked for is empty until it is typed.
      Object.entries(answers).filter(([, value]) => value !== ""),
      [parallel, quiet, longest],
    ]);
  /** What it was before the user changed anything. */
  let enteredFirst = $state(untrack(entered));
  const changed = $derived(live === null && entered() !== enteredFirst);
  /** Runs what fills in something by itself: not the user's change. */
  function byItself(fill: () => void) {
    const before = changed;
    fill();
    if (!before) enteredFirst = entered();
  }
  closesWithWorkspace(
    () =>
      changed ? `what you entered for the job “${draftTitle(subject)}”` : null,
    () => changed,
    "tab",
  );

  /** Closes the tab; a running job goes on (see the Jobs side view). */
  function close(quiet = false) {
    onclose(quiet);
  }

  // A finished job's progress is no longer needed here: its run is kept.
  onDestroy(() => {
    if (live?.finished) forgetFinished();
  });

  let firstInput = $state<HTMLElement>();
  $effect(() => {
    void step;
    focusUncovered(firstInput);
  });

  async function attempt(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await action();
    } catch (reason) {
      error = String(reason);
    } finally {
      busy = false;
    }
    if (planOnceMore) {
      planOnceMore = false;
      if (step === "preflight") await preflight();
    }
  }

  /** The step the job runs. */
  function jobStep(): JobStep {
    if (backingUp) return { kind: "configBackup" };
    if (enriching) return { kind: "enrich" };
    if (finding) return { kind: "neighbours" };
    if (scripting) return { kind: "script", path: scriptPath };
    if (fetching) {
      return {
        kind: "fetchFile",
        path: fetchPath.trim(),
        folder: fetchFolder.trim(),
        overwrite: fetchOverwrite,
      };
    }
    if (sending) {
      return {
        kind: "sendFile",
        file: filePath.trim(),
        destination: destination.trim(),
        overwrite,
      };
    }
    return {
      kind: "snippet",
      name: snippet,
      answers: { ...answers },
      carryOn,
    };
  }

  /** The check of the devices' free space (#686); planning ends it, so it is
   * made before anything plans. */
  const space = new SpaceCheck();

  // Nothing to choose first: straight to pre-flight.
  if (fixed && initial === null) void preflight();

  /** What every host is sent, while it is the same for all; else null: each
   * host's own lines say it. */
  const sameLines = $derived.by(() => {
    const first = plan?.hosts[0]?.lines ?? [];
    if (first.length === 0 || plan?.hosts.some((host) => host.differs))
      return null;
    return first
      .filter((line) => line.kind !== "privilege" && line.kind !== "paging")
      .filter((line) => line.kind !== "enableSecret")
      .map((line) => visible(line.text))
      .join("\n");
  });

  /** Whether the lines above leave out what gets a session ready. */
  const readied = $derived(
    !!plan?.hosts.some((host) =>
      (host.lines ?? []).some(
        ({ kind }) =>
          kind === "privilege" || kind === "paging" || kind === "enableSecret",
      ),
    ),
  );

  /** Back to the choice of what runs: the tab is named after no plan then. */
  function chooseAgain() {
    step = firstStep;
    draft.step = undefined;
  }

  /** Plans with the answers so far; asks for missing variables first. */
  function preflight() {
    space.stop();
    return attempt(async () => {
      const planned = await planJob(
        workspace,
        target,
        jobStep(),
        settings,
        initial?.savedJob,
      );
      // The plan shown before is forgotten by the shell.
      showPlan(subject, planned.id);
      // A number the user changed is kept when planning again.
      if (plan === null || parallel === plan.defaultParallel) {
        byItself(() => (parallel = planned.defaultParallel));
      }
      plan = planned;
      draft.step = planned.step;
      productionConfirmed = false;
      guardedConfirmed = false;
      refused = false;
      if (planned.missingVariables.length > 0) {
        for (const name of planned.missingVariables) answers[name] ??= "";
        step = "variables";
      } else {
        step = "preflight";
      }
    });
  }

  /** "Log in now" to a jump host of the plan (#125): then the hosts behind
   * it count. Given up once the pre-flight is left. */
  const jumpLogin = new JumpLogin(() => {
    // Made without it, maybe, by a planning under way: once more after it.
    if (busy) planOnceMore = true;
    else void preflight();
  });
  onDestroy(() => jumpLogin.giveUp());
  $effect(() => {
    if (step !== "preflight") untrack(() => jumpLogin.giveUp());
  });

  /** "Check the free space of every device first" (#686). It keeps no run,
   * so where the organisation wants a record of every job the job looks at
   * each device itself, just before it sends. */
  const canCheckSpace = $derived(
    sending && policyRule("session_logs") !== "required",
  );
  let spaceFirst = $state(true);
  onDestroy(() => space.stop());
  $effect(() => {
    if (step !== "preflight") untrack(() => space.stop());
  });
  /** How many devices have too little room, as they said. */
  const short = $derived(
    Object.values(space.hosts).filter((said) => said.kind === "short").length,
  );

  /** Start, or first the check of the free space: a job whose file fits
   * everywhere goes on by itself, and any other waits for the user. */
  async function begin() {
    const shown = plan;
    if (!shown || !canCheckSpace || !spaceFirst) return start();
    let goOn = false;
    await attempt(async () => {
      try {
        goOn = await space.run(shown, {
          confirmedProduction: productionConfirmed ? [...shown.production] : [],
          confirmedGuarded: guardedConfirmed,
          parallel: parallel ?? shown.defaultParallel,
          goOnAnyway: anyway,
        });
      } catch (reason) {
        refused = true;
        throw reason;
      }
    });
    if (goOn && plan === shown && step === "preflight") await start();
  }

  /** The hosts whose lines are open in the pre-flight. */
  let openLines = $state<Record<string, boolean>>({});

  /** `ignoreSpace`: also to the devices that say they have no room. */
  function start(ignoreSpace = false) {
    return attempt(async () => {
      if (!plan) return;
      try {
        live = await launchJob(
          plan,
          // What this pre-flight's question confirmed: the shell refuses a
          // plan whose production hosts are not all named.
          productionConfirmed ? [...plan.production] : [],
          target,
          label,
          parallel ?? plan.defaultParallel,
          guardedConfirmed,
          anyway,
          ignoreSpace,
        );
      } catch (reason) {
        refused = true;
        throw reason;
      }
      started(subject, live.run);
      step = "running";
    });
  }

  /**
   * Approves a definition from the workspace as the pre-flight shows it
   * (#89), then plans again so that its hosts no longer warn.
   */
  async function approve(platform: PlatformInUse) {
    let approved = false;
    await attempt(async () => {
      await approvePlatform(
        workspace,
        platform.definition.name,
        platform.digest,
      );
      approved = true;
      approvalsChanged();
    });
    if (approved) await preflight();
  }

  /** Where a host's definition comes from, after its name. */
  /** What pre-flight says of a snippet host's error rule. */
  function errorRuleText(rule: ErrorRule | undefined): string {
    if (!rule) return "";
    if (rule.kind === "stop")
      return `Stops at the first error line matching ${visible(rule.patterns)}`;
    if (rule.kind === "carryOn") return "Carries on after errors";
    return "No error patterns: carries on after errors";
  }

  /** What pre-flight says of a host's two times, and where each is from. */
  function timesText(timeouts: HostTimeouts | undefined): string {
    if (!timeouts) return "";
    const from = {
      job: "the job's",
      platform: "its platform's",
      default: "the default",
    };
    const one = (name: string, time: HostTimeouts["quiet"]) =>
      `${name} ${time.seconds} s (${from[time.source]})`;
    return `${one("Quiet time", timeouts.quiet)}, ${one("longest command", timeouts.longest)}`;
  }

  /** What pre-flight says of the check of an upload on a host (#166). */
  function verificationText(verification: UploadVerification | undefined) {
    if (!verification) return "";
    if (verification.kind === "command")
      return `Checked on the device with ${visible(verification.command)} (${verification.algorithm})`;
    if (verification.kind === "off") return "Upload not checked (switched off)";
    return `Upload not checked: ${visible(verification.reason)}`;
  }

  /** How a host's free space is read before the file is sent (#686). */
  function spaceReadingText(reading: SpaceReading | undefined) {
    if (!reading) return "";
    if (reading.kind === "command")
      return `Free space asked over SFTP, or with ${visible(reading.command)}`;
    return `Free space only known if SFTP says it: ${visible(reading.reason)}`;
  }

  function sourceText(platform: PlatformInUse | undefined): string {
    if (platform?.source === "changed") return " (changed by the workspace)";
    if (platform?.source === "workspace") return " (the workspace's)";
    return "";
  }

  /** The hosts whose algorithms a script's libraries may lack, by name (#496). */
  const legacyHosts = $derived(
    (plan?.hosts ?? [])
      .filter((host) => host.legacyCrypto)
      .map((host) => host.name),
  );
  /** Planned hosts the run would refuse for a host key (#129). */
  const untrustedKeys = $derived(
    plan?.hosts.filter((host) => host.hostKeys).length ?? 0,
  );

  /** The lines that can take a device down (#120), and whether the start
   * needs the user's yes to them (production: always; elsewhere the
   * preference). */
  const guardedLines = $derived(plan ? jobGuardedLines(plan) : []);
  const guarding = $derived(
    plan !== null &&
      guardAsks(plan, preferences.current.guardOutsideProduction),
  );

  const ready = $derived(
    plan !== null &&
      plan.hosts.length > 0 &&
      plan.missingVariables.length === 0 &&
      // A definition the run would refuse stops it here, as a missing
      // value does (#89): approve it, or plan without its hosts.
      plan.unapprovedPlatforms.length === 0 &&
      parallelValid &&
      timesValid &&
      scriptOff === null &&
      !notAllowed &&
      (plan.production.length === 0 || productionConfirmed) &&
      (!guarding || guardedConfirmed),
  );

  /** The production hosts that will run, by name (their id if names clash). */
  function productionNames(plan: JobPlan): string[] {
    return plan.production.map((id) => {
      const host = plan.hosts.find((entry) => entry.id === id);
      const name = host?.name ?? id;
      const clash =
        plan.hosts.filter((entry) => entry.name === name).length > 1;
      return clash ? `${name} (${id})` : name;
    });
  }

  const STATE_LABELS: Record<HostState["kind"], string> = {
    waiting: "Waiting",
    waitingForPort: "Waiting for its port",
    connecting: "Connecting",
    running: sending ? "Sending" : fetching ? "Fetching" : "Running",
    done: sending ? "Sent" : fetching ? "Fetched" : "Done",
    alreadyThere: "Already there",
    failed: "Failed",
    notTried: "Not tried",
    cancelled: "Cancelled",
  };

  /** A host's progress while sending, for the user: "1.2 MiB of 4.0 MiB (30 %)". */
  function progressText(done: number, total: number | null): string {
    if (total === null || total === 0) return sizeText(done);
    const percent = Math.floor((done / total) * 100);
    return `${sizeText(done)} of ${sizeText(total)} (${percent} %)`;
  }

  const counts = $derived.by(() => {
    const count = {
      done: 0,
      alreadyThere: 0,
      failed: 0,
      notTried: 0,
      cancelled: 0,
    };
    for (const state of Object.values(states)) {
      if (state.kind in count) count[state.kind as keyof typeof count] += 1;
    }
    return count;
  });

  /** Whether the step shown has no buttons of its own: it only waits, or
   * there is nothing to choose. */
  const noButtons = $derived(
    (step === "script" && !scripts?.length) ||
      (step === "snippet" && snippets.length === 0) ||
      (step === "preflight" && !plan),
  );
</script>

{#snippet dismiss()}
  <button
    type="button"
    data-job="dismiss"
    disabled={busy}
    onclick={() => close()}>Cancel</button
  >
{/snippet}

<div
  class="job-tab"
  role="region"
  aria-labelledby="job-title-{subject}"
  data-view="job"
  data-step={step}
  data-plan={plan?.id}
>
  <h2 id="job-title-{subject}">
    {backingUp
      ? `Back up configs of ${label}`
      : enriching
        ? `Fill in ${label} from devices`
        : finding
          ? `Find the neighbours of ${label}`
          : scripting
            ? `Run a script for ${label}`
            : sending
              ? `Send a file to ${label}`
              : fetching
                ? `Fetch a file from ${label}`
                : plan && step !== firstStep && plan.step.kind === "snippet"
                  ? `${stepTitle(plan.step)} on ${label}`
                  : `Run a snippet on ${label}`}
  </h2>

  {#if notAllowed && step !== "running"}
    <div class="python-off" role="status" data-held="script_jobs">
      <p>
        Your organisation does not allow jobs that run a script of the
        workspace.
      </p>
    </div>
  {:else if scriptOff !== null && step !== "running"}
    <div class="python-off" role="status" data-job-python-off>
      <p>{python.busy ? "Checking the Python interpreter…" : scriptOff}</p>
      <button
        type="button"
        data-job-python-preferences
        onclick={openPreferences}>Open Settings</button
      >
    </div>
  {/if}

  {#if step === "file" && fetching}
    <form
      data-job-fetch-form
      onsubmit={(event) => {
        event.preventDefault();
        void preflight();
      }}
    >
      <label>
        File on each host
        <input
          name="job-fetch-path"
          bind:this={firstInput}
          bind:value={fetchPath}
          placeholder="/var/tmp/tech-support.tgz, or flash:crash.txt"
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      <label>
        Folder on this computer
        <span class="file-row">
          <input
            name="job-fetch-folder"
            bind:value={fetchFolder}
            placeholder="Each host gets a folder of its name in it"
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" data-job="browse-folder" onclick={browseFolder}
            >Browse…</button
          >
        </span>
      </label>
      <label class="check">
        <input
          type="checkbox"
          name="job-fetch-overwrite"
          bind:checked={fetchOverwrite}
        />
        <span>Replace a file of that name already in the host folder</span>
      </label>
      <p class="note" data-job-fetch-note>
        The path may use the host variables snippets use, such as <code
          >{"/flash/{{name}}-tech.tgz"}</code
        >. Each file goes into <code>folder/host name/</code> under the name it
        has on the host; a host name that is not a plain folder name (slashes,
        reserved Windows names, trailing dots) is made one, and two hosts whose
        names differ only in case get folders of their own. A file already there
        is never replaced without the box above: the new one gets a numbered
        name, such as <code>tech (2).tgz</code>. Nothing is written through a
        link. Each host logs in with its own credential profile over a file
        connection of its own (SFTP, or SCP where the device has no SFTP); a
        host without the file fails with the device's message and the others go
        on. Nothing is fetched before you start.
      </p>
      <div class="actions">
        {@render dismiss()}
        <button
          type="submit"
          class="primary"
          data-job="plan"
          disabled={busy || !fetchPath.trim() || !fetchFolder.trim()}
          >Next</button
        >
      </div>
    </form>
  {:else if step === "file"}
    <form
      data-job-file-form
      onsubmit={(event) => {
        event.preventDefault();
        void preflight();
      }}
    >
      <label>
        File
        <span class="file-row">
          <input
            name="job-file"
            bind:this={firstInput}
            bind:value={filePath}
            placeholder="The file on this computer"
            autocomplete="off"
            spellcheck="false"
          />
          <button type="button" data-job="browse-file" onclick={browseFile}
            >Browse…</button
          >
        </span>
      </label>
      <label>
        Destination folder
        <input
          name="job-destination"
          bind:value={destination}
          placeholder="Empty: each host's platform file folder"
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      <label class="check">
        <input type="checkbox" name="job-overwrite" bind:checked={overwrite} />
        <span>Overwrite a file of that name already on the device</span>
      </label>
      <p class="note" data-job-file-note>
        The file keeps its name. A typed folder applies to every host and may
        use the host variables snippets use, such as <code
          >{"/images/{{site}}"}</code
        >. Each host logs in with its own credential profile over a file
        connection of its own (SFTP, or SCP where the device has no SFTP).
        Without overwrite, a host that already has a file of that name and size
        counts as done, and one with another size fails. Nothing is sent before
        you start.
      </p>
      <div class="actions">
        {@render dismiss()}
        <button
          type="submit"
          class="primary"
          data-job="plan"
          disabled={busy || !filePath.trim()}>Next</button
        >
      </div>
    </form>
  {:else if step === "script"}
    {#if scripts === null}
      <p class="note">Looking for scripts…</p>
    {:else if scripts.length === 0}
      <p class="note" data-job-no-scripts>
        The workspace has no Python scripts yet: put a <code>.py</code> file in its
        folder (or a folder below it) first.
      </p>
    {:else}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          void preflight();
        }}
      >
        <label>
          Script
          <select
            name="job-script"
            bind:this={firstInput}
            bind:value={scriptPath}
          >
            {#each scripts as path (path)}
              <option value={path}>{path}</option>
            {/each}
          </select>
        </label>
        <p class="note" data-job-script-note>
          The script runs once, on this computer, with the Python chosen in
          Settings, in the workspace folder. Its inventory (the enodix package
          and its Nornir plugin) holds only the hosts of this job, with the
          logins of their credential profiles; it connects to them itself.
          Nothing runs before you start.
        </p>
        <div class="actions">
          {@render dismiss()}
          <button
            type="submit"
            class="primary"
            data-job="plan"
            disabled={busy || !scriptPath}>Next</button
          >
        </div>
      </form>
    {/if}
  {:else if step === "snippet"}
    {#if snippets.length === 0}
      <p class="note">
        The workspace has no snippets yet: add one in the snippets panel first.
      </p>
    {:else}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          void preflight();
        }}
      >
        <label>
          Snippet
          <select
            name="job-snippet"
            bind:this={firstInput}
            bind:value={snippet}
          >
            {#each snippets as entry (entry.name)}
              <option value={entry.name}>{entry.name}</option>
            {/each}
          </select>
        </label>
        <pre class="text" data-job-snippet-text>{chosenSteps
            ? stepsText(chosenSteps)
            : (chosenSnippet?.text ?? "")}</pre>
        <label class="check">
          <input type="checkbox" name="job-carry-on" bind:checked={carryOn} />
          <span>Carry on after errors</span>
        </label>
        {#if chosenSteps}
          <p class="note" data-job-steps-note>
            This snippet has steps. Each host logs in with its own credential
            profile, over its own session (your terminals are not touched), and
            runs the steps as a terminal does: each line waits for what its step
            waits for, questions get their answers, and values a step keeps are
            the host's own. A stop pattern, a wait that runs out (a question
            nothing answers) or a line that matches the platform's error
            patterns fails that host at that step, and it is sent nothing more;
            the other hosts carry on. With the option on, the platform's error
            patterns are left alone; the snippet's own stops still stop. Nothing
            is sent before you start.
          </p>
        {:else}
          <p class="note" data-job-carry-on-note>
            Each host logs in with its own credential profile, over its own
            session (your terminals are not touched), and gets the snippet line
            by line, waiting for its prompt after each. A host stops at the
            first line its device prints that matches its platform's error
            patterns (such as <code>% Invalid input</code>), fails with that
            line and is sent nothing more; with the option on, every line is
            sent whatever the device answers. Nothing is sent before you start.
          </p>
        {/if}
        <div class="actions">
          {@render dismiss()}
          <button
            type="submit"
            class="primary"
            data-job="plan"
            disabled={busy || !snippet}>Next</button
          >
        </div>
      </form>
    {/if}
  {:else if step === "variables" && plan}
    <form
      onsubmit={(event) => {
        event.preventDefault();
        void preflight();
      }}
    >
      <p class="note">
        Some hosts do not fill these variables of {snippet}. The values given
        here apply to every host that lacks them.
      </p>
      {#each plan.missingVariables as name, index (name)}
        <label>
          {name}
          {#if index === 0}
            <input
              name="job-variable-{index}"
              data-variable={name}
              bind:this={firstInput}
              bind:value={answers[name]}
              autocomplete="off"
              spellcheck="false"
            />
          {:else}
            <input
              name="job-variable-{index}"
              data-variable={name}
              bind:value={answers[name]}
              autocomplete="off"
              spellcheck="false"
            />
          {/if}
        </label>
      {/each}
      <div class="actions">
        {@render dismiss()}
        <button type="button" onclick={chooseAgain}>Back</button>
        <button type="submit" class="primary" data-job="plan" disabled={busy}
          >Next</button
        >
      </div>
    </form>
  {:else if step === "preflight" && !plan}
    <p class="note">{busy ? "Working out which hosts can run…" : ""}</p>
  {:else if step === "preflight" && plan}
    {#if backingUp}
      <p class="note" data-job-backup-note>
        Each host logs in with its own credential profile and shows its
        configuration with its platform's show-config command. A new version is
        kept in the host's config history only if the configuration changed.
        Backups are kept outside the workspace, unencrypted: they are as
        sensitive as the configurations themselves.
      </p>
    {/if}
    {#if enriching}
      <p class="note" data-job-enrich-note>
        Each host is asked for its vendor, model, serial number and OS version
        with NAPALM (in the Python chosen in Settings), logging in with its own
        credential profile. Nothing is written yet: you see what the devices
        report and choose what to fill in afterwards.
      </p>
    {/if}
    {#if finding}
      <p class="note" data-job-neighbours-note>
        Each host logs in with its own credential profile and shows what it
        heard over LLDP and CDP; nothing is configured on it. The answers go
        into the neighbour list on this computer. No host is added to the
        workspace: you choose from the list afterwards.
      </p>
    {/if}
    <p class="note" data-job-summary>
      {#if enriching}
        {plan.hosts.length === 1
          ? "1 host is asked"
          : `${plan.hosts.length} hosts are asked`},
        {plan.skipped.length} skipped.
      {:else if scripting}
        {plan.step.kind === "script" ? plan.step.path : ""} runs for
        {plan.hosts.length === 1 ? "1 host" : `${plan.hosts.length} hosts`},
        {plan.skipped.length} skipped.
      {:else if fetching && plan.step.kind === "fetchFile"}
        <strong data-job-fetch-path>{plan.step.path}</strong> is fetched from
        {plan.hosts.length === 1 ? "1 host" : `${plan.hosts.length} hosts`}
        into <span data-job-fetch-folder>{plan.step.folder}</span>,
        {plan.skipped.length} skipped{plan.step.overwrite
          ? "; a file of that name is replaced"
          : "; a file already there is kept (the new one gets a numbered name)"}.
      {:else if sending && plan.file}
        <strong data-job-file-name>{plan.file.name}</strong>
        (<span data-job-file-size={plan.file.size}
          >{sizeText(plan.file.size)}</span
        >) goes to
        {plan.hosts.length === 1 ? "1 host" : `${plan.hosts.length} hosts`},
        {plan.skipped.length} skipped{plan.step.kind === "sendFile" &&
        plan.step.overwrite
          ? "; a file of that name is overwritten"
          : ""}.
      {:else}
        {plan.hosts.length === 1
          ? "1 host runs"
          : `${plan.hosts.length} hosts run`},
        {plan.skipped.length} skipped.
      {/if}
      {#if untrustedKeys > 0}
        <span class="untrusted" data-job-untrusted={untrustedKeys}
          >{untrustedKeys === 1
            ? "1 host has a host key not trusted yet and will be refused."
            : `${untrustedKeys} hosts have a host key not trusted yet and will be refused.`}</span
        >
      {/if}
    </p>
    {#if legacyHosts.length > 0}
      <p class="folder-problem" data-job-legacy-crypto={legacyHosts.length}>
        {legacyHosts.length === 1
          ? "1 host has"
          : `${legacyHosts.length} hosts have`} Legacy crypto on:
        <strong data-job-legacy-crypto-hosts
          >{visible(hostsBelowText(legacyHosts))}</strong
        >.
        {#if policyRule("legacy_crypto") === "forbidden"}
          The Python libraries cannot reach a device that has only SHA-1 key
          exchanges or <code>ssh-rsa</code> host keys. Your organisation does not
          allow those algorithms, so no other job reaches it either.
        {:else if policyRule("script_tunnels") === "forbidden"}
          The Python libraries cannot reach a device that has only SHA-1 key
          exchanges or <code>ssh-rsa</code> host keys, and your organisation
          does not allow the tunnels through which enodix would log in for them.
          {#if enriching}
            Such a device reports nothing here: fill in its fields by hand.
          {:else}
            A snippet job reaches it as a terminal does.
          {/if}
        {:else if enriching}
          The Python libraries lack the outdated algorithms such a device may
          need, so enodix logs in to it for them, with its saved login. That
          works for Cisco IOS, for NX-OS over SSH and for Arista EOS.
        {:else}
          The Python libraries lack the outdated algorithms such a device may
          need. With the enodix inventory for Nornir, enodix logs in to it for
          the script, with its saved login. Any other script has to ask for that
          (<code>legacy_login</code>).
        {/if}
      </p>
    {/if}
    {#each plan.folderProblems ?? [] as problem, index (index)}
      <p class="folder-problem" data-job-folder-problem={problem.file}>
        <strong>{visible(problem.file)}</strong>: {visible(problem.message)}.
        <span data-job-folder-problem-hosts
          >Hosts of this job below it: {visible(
            hostsBelowText(problem.hosts),
          )}.</span
        >
      </p>
    {/each}
    <JobRoutes
      plan={plan.id}
      routes={plan.routes ?? []}
      login={jumpLogin}
      disabled={busy}
    />
    {#each plan.unapprovedPlatforms as platform (platform.digest)}
      <div
        class="unapproved-platform"
        data-job-unapproved-platform={platform.definition.name}
      >
        <p>
          The workspace's definition of <strong
            >{visible(platform.definition.name)}</strong
          >
          drives some of these hosts and is not approved on this computer:
          {#if sending}
            the job sends the file into its file folder, <code
              data-job-unapproved-folder
              >{visible(platform.definition.fileFolder ?? "")}</code
            >, on those hosts.
          {:else}
            the job sends its commands, and types the enable secret when its
            privilege question matches.
          {/if}
          Read it before you approve it: the job cannot start until you do, or until
          you go back and plan it without those hosts.
        </p>
        <PlatformReview {platform} />
        <div class="approve-row">
          <button
            type="button"
            data-platform-approve={platform.definition.name}
            disabled={busy}
            onclick={() => approve(platform)}>Approve on this computer</button
          >
        </div>
      </div>
    {/each}
    {#if sameLines}
      <!-- What will be sent, before who gets it. -->
      <div class="sends" data-job-sends>
        <span class="details"
          >{plan.hosts.length === 1 ? "It is sent" : "Every host is sent"}</span
        >
        <pre>{sameLines}</pre>
        {#if readied}
          <span class="details"
            >and before that, what gets a session ready (privileged mode, no
            paging): see a host's lines.</span
          >
        {/if}
      </div>
    {/if}
    {#if plan.hosts.some((host) => (host.lines ?? []).length > 0)}
      <div class="lines-bar" data-job-lines-bar>
        <span class="details"
          >Open a host's lines to read exactly what it will be sent; secrets are
          hidden.</span
        >
        {#if plan.hosts.some((host) => host.differs)}
          <span class="details" data-job-differs-count
            >{plan.hosts.filter((host) => host.differs).length} differ from the others.</span
          >
        {/if}
        <span data-job-copy-all
          ><CopyButton
            value={allLinesText(plan)}
            what="all lines as text"
          /></span
        >
      </div>
    {/if}
    <div class="scroll">
      <table>
        <thead>
          <tr><th></th><th>Host</th><th>Address</th><th>Details</th></tr>
        </thead>
        <tbody>
          {#each plan.hosts as host (host.id)}
            <tr
              data-job-host={host.id}
              class:production={host.environment === "production"}
              class:refused={!!host.hostKeys}
            >
              <td class="outcome"
                >{host.hostKeys
                  ? "Will be refused"
                  : enriching || finding
                    ? "Asked"
                    : scripting
                      ? "In inventory"
                      : sending
                        ? "Gets it"
                        : fetching
                          ? "Fetches"
                          : "Runs"}</td
              >
              <td class="host">{host.name}</td>
              <td class="host">{host.address}</td>
              <td
                class="details"
                data-job-destination={host.destination}
                data-job-verification={host.verification?.kind}
                data-job-space-reading={host.spaceReading?.kind}
              >
                {[
                  host.destination ? `To ${host.destination}` : "",
                  host.fetchFrom ? `From ${host.fetchFrom}` : "",
                  host.fetchInto ? `Into ${host.fetchInto}` : "",
                  host.platform
                    ? `Platform ${host.platform}${sourceText(host.platformInUse)}`
                    : "",
                  spaceReadingText(host.spaceReading),
                  verificationText(host.verification),
                  host.environment === "production" ? "production" : "",
                ]
                  .filter(Boolean)
                  .join(" · ")}
                {#if (host.lines ?? []).length > 0}
                  <button
                    type="button"
                    class="lines-toggle"
                    data-job-lines-toggle={host.id}
                    aria-expanded={openLines[host.id] === true}
                    onclick={() => (openLines[host.id] = !openLines[host.id])}
                    >{openLines[host.id] ? "Hide" : "Show"} lines ({host.lines
                      ?.length})</button
                  >
                  {#if host.differs}
                    <span class="differs" data-job-differs={host.id}
                      >Differs from the other hosts</span
                    >
                  {/if}
                {/if}
                {#if host.onError || host.timeouts}
                  <details class="limits" data-job-limits>
                    <summary>Errors and time limits</summary>
                    {[errorRuleText(host.onError), timesText(host.timeouts)]
                      .filter(Boolean)
                      .join(" · ")}
                  </details>
                {/if}
                {#if (host.protocol === "telnet" && !host.tls) || host.protocol === "raw"}
                  <span class="unencrypted" data-job-unencrypted
                    >{host.protocol === "raw" ? "raw TCP" : "telnet"} (unencrypted):
                    the login and everything sent go in the clear</span
                  >
                {/if}
                {#if host.protocol === "serial" && host.serialPort}
                  <span class="console" data-job-serial={host.serialPort}
                    >serial console on {host.serialPort}: one host at a time on
                    the port, and none while a terminal has it open</span
                  >
                  {#if host.logout}
                    <span class="console" data-job-logout
                      >logs out at the end with "{visible(host.logout)}"</span
                    >
                  {:else}
                    <span class="unencrypted" data-job-no-logout
                      >its platform has no logout command: the console stays
                      logged in after the job</span
                    >
                  {/if}
                {/if}
                {#if host.platformWarning}
                  <span class="host-key-warning" data-job-platform-warning
                    >{visible(host.platformWarning)}</span
                  >
                {/if}
                {#if host.hostKeys}
                  <span
                    class="host-key-warning"
                    data-job-host-key={host.hostKeys.keys.some(
                      (key) => key.jumpHost,
                    )
                      ? "jumpHost"
                      : "device"}>{host.hostKeys.message}</span
                  >
                {/if}
              </td>
            </tr>
            {#if openLines[host.id] && (host.lines ?? []).length > 0}
              <tr class="lines-row" data-job-lines={host.id}>
                <td></td>
                <td colspan="3">
                  <ol class="sent-lines">
                    {#each host.lines ?? [] as line, index (index)}
                      <li data-job-line-kind={line.kind}>
                        <code>{visible(line.text)}</code>
                        {#if lineLabel(line.kind, plan.step.kind)}
                          <span class="line-label"
                            >{lineLabel(line.kind, plan.step.kind)}</span
                          >
                        {/if}
                      </li>
                    {/each}
                  </ol>
                  <span hidden data-job-lines-text>{hostLinesText(host)}</span>
                </td>
              </tr>
            {/if}
          {/each}
          {#each plan.skipped as host (host.id)}
            <tr
              class="skipped"
              data-job-skipped={host.id}
              data-skip-reason={host.reason.kind}
            >
              <td class="outcome">Skipped</td>
              <td>{visible(host.name)}</td>
              <td></td>
              <td class="details">{visible(host.message)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if guardedLines.length > 0}
      <div class="guarded" data-job-guarded>
        <GuardedLines lines={guardedLines} />
        {#if guarding}
          <label class="production-confirm">
            <input
              type="checkbox"
              name="job-confirm-guarded"
              bind:checked={guardedConfirmed}
            />
            <span>Send these lines</span>
          </label>
        {/if}
      </div>
    {/if}
    {#if plan.production.length > 0}
      <label class="production-confirm" data-job-production>
        <input
          type="checkbox"
          name="job-confirm-production"
          bind:this={firstInput}
          bind:checked={productionConfirmed}
        />
        <span>
          {enriching || finding
            ? "Ask"
            : scripting
              ? "Run the script for"
              : sending
                ? "Send to"
                : fetching
                  ? "Fetch from"
                  : "Run on"}
          {plan.production.length === 1
            ? "the production host"
            : `${plan.production.length} production hosts`}:
          <strong data-job-production-names
            >{productionNames(plan).join(", ")}</strong
          >
        </span>
      </label>
    {/if}
    {#if !usesPython}
      <label class="parallel" data-job-parallel>
        <span>Hosts at once</span>
        <input
          type="number"
          name="job-parallel"
          min="1"
          max={MAX_PARALLEL}
          step="1"
          bind:value={parallel}
          aria-invalid={!parallelValid}
        />
        <span class="hint">1 to {MAX_PARALLEL}</span>
      </label>
      {#if plan.hosts.length > 1}
        <label class="check" data-job-anyway>
          <input
            type="checkbox"
            name="job-go-on-anyway"
            bind:checked={anyway}
          />
          <span>
            Go on anyway if a host refuses the password.
            <span class="hint"
              >Otherwise the other hosts with that password are not tried, so
              that it does not lock the account.</span
            >
          </span>
        </label>
      {/if}
    {/if}
    {#if canCheckSpace}
      <label class="check" data-job-space-first>
        <input
          type="checkbox"
          name="job-space-first"
          bind:checked={spaceFirst}
          disabled={space.running}
        />
        <span>
          Check the free space of every device first
          <span class="hint"
            >nothing is sent until every device has answered; if the file does
            not fit on one, or one cannot say, you decide</span
          >
        </span>
      </label>
    {/if}
    {#if timed}
      <div class="times" data-job-times>
        <label data-job-quiet>
          <span>Quiet time</span>
          <input
            type="number"
            name="job-quiet-timeout"
            min="1"
            max={MAX_TIMEOUT_SECONDS}
            step="1"
            placeholder={String(DEFAULT_QUIET_SECONDS)}
            bind:value={quiet}
            aria-invalid={!timesValid}
            onchange={() => timesValid && void preflight()}
          />
          <span class="hint"
            >seconds without output before a host fails; empty: its platform's,
            else {DEFAULT_QUIET_SECONDS}</span
          >
        </label>
        <label data-job-longest>
          <span>Longest command</span>
          <input
            type="number"
            name="job-command-timeout"
            min="1"
            max={MAX_TIMEOUT_SECONDS}
            step="1"
            placeholder={String(DEFAULT_COMMAND_SECONDS)}
            bind:value={longest}
            aria-invalid={!timesValid}
            onchange={() => timesValid && void preflight()}
          />
          <span class="hint"
            >seconds one command may take; empty: its platform's, else {DEFAULT_COMMAND_SECONDS}</span
          >
        </label>
      </div>
    {/if}
    {#if !fixed}
      <div class="save-row">
        <SaveJobForm
          {settings}
          step={plan.step}
          {target}
          suggested={`${stepTitle(plan.step)} on ${label}`}
        />
      </div>
    {/if}
    {#if sending}
      <JobSpace {plan} check={space} />
    {/if}
    <div class="actions">
      {@render dismiss()}
      {#if !fixed}
        <button type="button" onclick={chooseAgain}>Back</button>
      {/if}
      {#if space.running}
        <button
          type="button"
          data-job="stop-space-check"
          onclick={() => space.stop()}>Stop checking</button
        >
      {/if}
      {#if space.done}
        <button
          type="button"
          data-job="check-space"
          disabled={busy || !ready}
          onclick={begin}>Check again</button
        >
        {#if short > 0}
          <button
            type="button"
            data-job="start-all"
            disabled={busy || !ready}
            onclick={() => start(true)}>Send to all of them anyway</button
          >
        {/if}
      {/if}
      {#if refused}
        <button
          type="button"
          data-job="replan"
          disabled={busy}
          onclick={preflight}>Plan again</button
        >
      {/if}
      <button
        type="button"
        class="primary"
        data-job="start"
        disabled={busy || !ready || (space.done && short === plan.hosts.length)}
        onclick={() => (space.done ? start() : begin())}
        >{enriching || finding
          ? "Ask"
          : scripting
            ? "Run the script for"
            : sending
              ? "Send to"
              : fetching
                ? "Fetch from"
                : "Run on"}
        {#if untrustedKeys > 0 && !space.done}
          {plan.hosts.length - untrustedKeys} of
        {/if}
        {plan.hosts.length - (space.done ? short : 0)}
        {plan.hosts.length - (space.done ? short : 0) === 1
          ? "host"
          : "hosts"}{space.done && short > 0
          ? `, not to the ${short} without room`
          : ""}</button
      >
    </div>
  {:else if step === "running" && plan && usesPython}
    {@const state = states[SCRIPT_OUTPUT] ?? { kind: "waiting" }}
    {@const exit = live?.exits[SCRIPT_OUTPUT]}
    <p class="note" data-job-progress data-finished={finished ? "" : undefined}>
      {finished
        ? state.kind === "done"
          ? "Finished: the script succeeded"
          : state.kind === "cancelled"
            ? "Finished: cancelled"
            : "Finished: the script failed"
        : "Running"}{exit !== undefined ? ` (exit status ${exit})` : ""}.
      {#if enriching && finished}
        Review what the devices reported before anything is written.
      {/if}
    </p>
    <div class="scroll results">
      <details
        data-job-result={SCRIPT_OUTPUT}
        data-host-state={state.kind}
        data-exit-status={exit}
        open
      >
        <summary>
          <span class="state {state.kind}"
            >{stateText(state, STATE_LABELS)}</span
          >
          <span
            >{plan.step.kind === "script"
              ? plan.step.path
              : stepTitle(plan.step)}</span
          >
          {#if state.kind === "failed"}
            <span class="reason" data-job-reason>{state.reason}</span>
          {/if}
        </summary>
        <pre data-job-output={SCRIPT_OUTPUT}>{outputs[SCRIPT_OUTPUT] ??
            ""}</pre>
      </details>
    </div>
    <div class="actions">
      {#if !finished && live !== null}
        {@const id = live.id}
        <button
          type="button"
          data-job="cancel"
          onclick={() => cancelJob(id).catch((e) => (error = String(e)))}
          >Cancel job</button
        >
      {/if}
      {#if live !== null && enriching && finished}
        {@const run = live.run}
        <button
          type="button"
          class="primary"
          data-job="review"
          onclick={() => {
            // The review takes the job tab's place in its pane.
            openView("enrich", run);
            close(true);
          }}>Review what the devices reported</button
        >
      {/if}
      {#if live !== null}
        {@const run = live.run}
        <button
          type="button"
          data-job="view"
          title="The kept run, with search, compare, save and run again"
          onclick={() => {
            openView("run", run);
            close(true);
          }}>Open run</button
        >
        <button
          type="button"
          data-job="detach"
          title="Show the run in a window of its own; this tab closes"
          onclick={() =>
            detachRun(workspace, run).then(
              () => close(true),
              (reason) => (error = String(reason)),
            )}>Open in window</button
        >
      {/if}
      <button
        type="button"
        class:primary={finished && !enriching}
        data-job="close"
        title={finished
          ? "Close this tab; the run is kept in Jobs"
          : "Close this tab; the job goes on running (see Jobs)"}
        onclick={() => close()}>Close tab</button
      >
    </div>
  {:else if step === "running" && plan}
    <p class="note" data-job-progress data-finished={finished ? "" : undefined}>
      {finished ? "Finished" : "Running"}: {counts.done}
      {sending ? "sent" : fetching ? "fetched" : "done"}{counts.alreadyThere
        ? `, ${counts.alreadyThere} already there`
        : ""}, {counts.failed}
      failed{counts.notTried
        ? `, ${counts.notTried} not tried`
        : ""}{counts.cancelled ? `, ${counts.cancelled} cancelled` : ""} of
      {plan.hosts.length}.
    </p>
    {#if finished && live !== null && counts.notTried > 0}
      {@const run = live.run}
      <div class="not-tried" data-job-not-tried={counts.notTried}>
        <p class="note">{notTriedText(counts.notTried)}</p>
        <button
          type="button"
          data-job="anyway"
          title="Plan the job again for the hosts that were not tried"
          disabled={busy}
          onclick={() => attempt(() => goOnAnyway(workspace, run))}
          >Go on anyway…</button
        >
      </div>
    {/if}
    {#if gitStore}
      <p
        class={gitStore.kind === "failed" ? "note error" : "note"}
        data-job-git-store={gitStore.kind}
      >
        {gitOutcomeText(gitStore)}
      </p>
    {/if}
    <LoginWarnings
      hosts={plan.hosts.map(({ id, name }) => ({
        name,
        warnings: live?.loginWarnings[id],
      }))}
    />
    <div class="scroll results">
      {#each plan.hosts as host (host.id)}
        {@const state = states[host.id] ?? { kind: "waiting" }}
        <details
          data-job-result={host.id}
          data-host-state={state.kind}
          open={plan.hosts.length === 1}
        >
          <summary>
            <span class="state {state.kind}"
              >{stateText(state, STATE_LABELS)}</span
            >
            <span>{host.name}</span>
            {#if stateReason(state) !== null}
              <span
                class="reason"
                class:quiet={state.kind === "notTried"}
                data-job-reason>{stateReason(state)}</span
              >
            {/if}
            {#if waits[host.id]}
              <span class="reason quiet" data-job-waits
                >waits for {waits[host.id]}</span
              >
            {/if}
            {#if backups[host.id]}
              {@const outcome = backups[host.id]}
              <span
                class="backup"
                class:shrunk={outcome.kind === "saved" && outcome.shrunk}
                data-job-backup={outcome.kind}
                data-version={outcome.version}>{outcomeText(outcome)}</span
              >
            {/if}
            {#if live?.neighbours[host.id]}
              <span
                class="backup"
                data-job-neighbours={live.neighbours[host.id].count}
                >{visible(foundText(live.neighbours[host.id]))}</span
              >
            {/if}
            {#if filing && state.kind === "running" && progress[host.id]}
              {@const [done, total] = progress[host.id]}
              <span
                class="sending"
                data-job-sending={host.id}
                data-done={done}
                data-total={total}
              >
                <progress value={done} max={total ?? undefined}></progress>
                {progressText(done, total)}
              </span>
            {/if}
            {#if filing && live?.bytes[host.id] !== undefined}
              <span class="backup" data-job-bytes={live.bytes[host.id]}
                >{sizeText(live.bytes[host.id])}</span
              >
            {/if}
            {#if fetching && live?.fetched[host.id]}
              <span class="backup" data-job-fetched={live.fetched[host.id].path}
                >{live.fetched[host.id].path}</span
              >
            {/if}
          </summary>
          {#if live?.retention?.[host.id]}
            <p class="retention" data-job-retention={host.id}>
              {live.retention[host.id]}
            </p>
          {/if}
          <pre data-job-output={host.id}>{outputs[host.id] ?? ""}</pre>
        </details>
      {/each}
    </div>
    {#if backingUp && finished}
      <BackupChecks hosts={plan.hosts.map(({ id }) => id)} />
    {/if}
    <div class="actions">
      {#if !finished && live !== null}
        {@const id = live.id}
        <button
          type="button"
          data-job="cancel"
          onclick={() => cancelJob(id).catch((e) => (error = String(e)))}
          >Cancel job</button
        >
      {/if}
      {#if finding && finished}
        <button
          type="button"
          class="primary"
          data-job="neighbours"
          onclick={() => {
            openView("neighbours");
            close(true);
          }}>Show the neighbours</button
        >
      {/if}
      {#if live !== null}
        {@const run = live.run}
        {#if finished && plan.step.kind === "snippet"}
          <button
            type="button"
            data-job="table"
            title="What the hosts answered, side by side"
            onclick={() => {
              runsAsTable[run] = true;
              openView("run", run);
              close(true);
            }}>Show as table</button
          >
        {/if}
        <button
          type="button"
          data-job="view"
          title="The kept run, with search, compare, save and run again"
          onclick={() => {
            openView("run", run);
            close(true);
          }}>Open run</button
        >
        <button
          type="button"
          data-job="detach"
          title="Show the run in a window of its own; this tab closes"
          onclick={() =>
            detachRun(workspace, run).then(
              () => close(true),
              (reason) => (error = String(reason)),
            )}>Open in window</button
        >
      {/if}
      <button
        type="button"
        class:primary={finished && !finding}
        data-job="close"
        title={finished
          ? "Close this tab; the run is kept in Jobs"
          : "Close this tab; the job goes on running (see Jobs)"}
        onclick={() => close()}>Close tab</button
      >
    </div>
  {/if}

  {#if error}
    <p class="error" role="alert" data-job-error>{error}</p>
  {/if}
  {#if noButtons}
    <div class="actions">{@render dismiss()}</div>
  {/if}
</div>
<!-- Over the whole tab, however far it is scrolled: in the slot it is in. -->
<JumpLoginCards login={jumpLogin} {workspace} />

<style>
  .job-tab {
    height: 100%;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--bg);
    overflow: auto;
    /* What scrolls into view (a click, Tab) stops above the sticky
       Back / Run row, not under it (#158). */
    scroll-padding-bottom: calc(
      var(--control-height) + 2 * var(--space-2) + var(--space-3)
    );
    font-size: var(--text-sm);
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
  }

  form {
    display: grid;
    gap: var(--space-1-5);
  }

  label {
    display: grid;
    gap: var(--space-0-5);
  }

  pre {
    margin: 0;
    padding: var(--space-1-5) var(--space-2);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--surface);
    border-radius: var(--radius-sm);
  }

  .text {
    max-height: 8rem;
    overflow: auto;
  }

  .scroll {
    overflow: auto;
    /* In a short window the tab scrolls as a whole: the list never
       shrinks below a few rows (#158). */
    flex: 0 0 auto;
    min-height: 9rem;
    max-height: 24rem;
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
    vertical-align: middle;
  }

  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    font-weight: var(--weight-semibold);
  }

  .details {
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .outcome {
    white-space: nowrap;
  }

  tr.skipped td {
    color: var(--muted);
  }

  /* Read whole: the details beside them wrap. */
  td.host {
    white-space: nowrap;
  }

  .lines-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  /* Beside each other: a host's row stays two lines high. */
  .lines-toggle {
    margin: var(--space-0-5) var(--space-3) 0 0;
  }

  .differs {
    display: block;
    color: var(--warning);
  }

  .unencrypted {
    display: block;
    color: var(--warning);
  }

  .console {
    display: block;
  }

  .sent-lines {
    margin: 0;
    padding: var(--space-1-5) var(--space-2) var(--space-1-5) var(--space-4);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    background: var(--surface);
    border-radius: var(--radius-sm);
  }

  /* A snippet's steps (#162) say their own numbers ("1. Send ..."). */
  .sent-lines li[data-job-line-kind="step"] {
    list-style: none;
  }

  .sent-lines code {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .line-label {
    margin-left: var(--space-2);
    color: var(--muted);
    font-family: var(--font-ui);
  }

  .host-key-warning {
    display: block;
    color: var(--warning);
  }

  .folder-problem {
    margin: 0;
    color: var(--warning);
    overflow-wrap: anywhere;
  }

  .untrusted {
    color: var(--warning);
  }

  .unapproved-platform {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--warning-border);
    border-radius: var(--radius-md);
    background: var(--warning-bg);
  }

  .unapproved-platform p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .approve-row {
    display: flex;
    justify-content: flex-end;
  }

  .outcome {
    font-weight: var(--weight-semibold);
  }

  tr.refused .outcome {
    color: var(--warning);
  }

  .limits {
    display: inline-block;
    margin-top: var(--space-0-5);
    overflow-wrap: anywhere;
  }

  .check .hint {
    color: var(--muted);
  }

  .limits summary {
    width: max-content;
    max-width: 100%;
    color: var(--muted);
    cursor: pointer;
  }

  .sends {
    display: grid;
    gap: var(--space-1);
  }

  .sends pre {
    max-height: 8rem;
    overflow: auto;
    font-size: var(--text-sm);
  }

  .times {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }
  .times label {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .times input {
    width: 6rem;
  }
  .times input[aria-invalid="true"] {
    border-color: var(--danger);
  }
  .times .hint {
    color: var(--muted, inherit);
    font-size: var(--text-sm);
  }
  .parallel {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .parallel input {
    width: 5rem;
  }
  .parallel input[aria-invalid="true"] {
    border-color: var(--danger);
  }
  .parallel .hint {
    color: var(--muted, inherit);
    font-size: var(--text-sm);
  }
  .guarded {
    display: grid;
    gap: var(--space-2);
  }

  .production-confirm {
    display: flex;
    gap: var(--space-2);
    align-items: center;
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--env-production);
    border-radius: var(--radius-sm);
  }

  .results details {
    border-bottom: 1px solid var(--border);
  }

  .results summary {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
    padding: var(--space-1) var(--space-2);
    cursor: pointer;
  }

  /* A host's name in one piece; its reason wraps beside it. */
  .results summary > .state + span {
    flex: none;
    max-width: 40%;
    overflow-wrap: anywhere;
  }

  /* What the devices answer takes the room there is. */
  .scroll.results {
    flex: 1 0 9rem;
    max-height: none;
    overflow: visible;
  }

  .results pre {
    margin: 0 var(--space-2) var(--space-1-5);
    max-height: 60vh;
    overflow: auto;
  }

  .state {
    min-width: 6rem;
    font-weight: var(--weight-semibold);
  }

  .state.done,
  .state.alreadyThere {
    color: var(--ok);
  }

  .sending {
    display: inline-flex;
    gap: var(--space-1-5);
    align-items: center;
    color: var(--muted);
  }

  .file-row {
    display: flex;
    gap: var(--space-1-5);
  }

  .file-row input {
    flex: 1 1 auto;
    min-width: 0;
  }

  .check {
    display: flex;
    gap: var(--space-2);
    align-items: center;
  }

  .state.failed,
  .reason {
    color: var(--danger);
  }

  .backup {
    color: var(--muted);
  }

  .backup.shrunk {
    color: var(--warning);
  }

  .retention {
    margin: var(--space-1) 0;
    padding-left: var(--space-1-5);
    border-left: 2px solid var(--warning);
    font-size: var(--text-xs);
  }

  .reason.quiet {
    color: var(--muted);
  }

  .state.notTried,
  .state.cancelled {
    color: var(--warning);
  }

  .not-tried {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
  }

  .note {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }

  .python-off {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
    justify-content: space-between;
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--warning, var(--border));
    border-radius: var(--radius-sm);
  }

  .python-off p {
    margin: 0;
    flex: 1 1 20rem;
  }

  .save-row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  /* The buttons stay in reach while the tab scrolls. */
  .actions {
    position: sticky;
    /* Down to the tab's edge: what scrolls by never shows under them. */
    bottom: calc(-1 * var(--space-3));
    margin-bottom: calc(-1 * var(--space-3));
    padding-block: var(--space-2) calc(var(--space-2) + var(--space-3));
    background: var(--bg);
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  [data-job-progress],
  [data-job-summary] {
    font-variant-numeric: tabular-nums;
  }
</style>
