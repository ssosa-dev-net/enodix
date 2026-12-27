<script lang="ts">
  // What a finished backup means for the configuration checks (#710): the
  // hosts of it that fail a rule, the ones that did not before first. Nothing
  // when the workspace has no rule that is on.
  import { failing, followChecks } from "./checkReport.svelte";
  import { inventory } from "./inventory.svelte";
  import { openView } from "./views";
  import { visible } from "./visible";
  import { allHosts } from "./workspace";

  interface Props {
    /** The hosts of the backup. */
    hosts: string[];
  }

  let { hosts }: Props = $props();
  /** How many hosts are named. */
  const NAMED = 5;

  const checks = followChecks();
  const mine = $derived(new Set(hosts));
  const ofBackup = (onlyNew: boolean) =>
    [...failing(checks.report, onlyNew)].filter(([host]) => mine.has(host));
  const all = $derived(ofBackup(false));
  const fresh = $derived(ofBackup(true));
  const names = $derived(
    new Map(
      inventory.workspace
        ? allHosts(inventory.workspace.tree).map(({ id, name }) => [id, name])
        : [],
    ),
  );
  const counted = (n: number) => (n === 1 ? "1 host" : `${n} hosts`);
</script>

{#if checks.report && checks.report.rules.length > 0 && !checks.running}
  <div
    class="checks"
    role="status"
    data-backup-checks={all.length}
    data-backup-checks-new={fresh.length}
  >
    {#if fresh.length > 0}
      <p class="fresh">
        Configuration checks: {counted(fresh.length)}
        {fresh.length === 1 ? "fails" : "fail"} since this backup, and passed with
        the version before:
        {fresh
          .slice(0, NAMED)
          .map(
            ([host, rules]) =>
              `${visible(names.get(host) ?? host)} (${visible(rules.join(", "))})`,
          )
          .join("; ")}{fresh.length > NAMED
          ? `; and ${fresh.length - NAMED} more`
          : ""}.
      </p>
    {/if}
    <p>
      {all.length === 0
        ? "Configuration checks: none of these hosts fails a rule."
        : `Configuration checks: ${counted(all.length)} of this backup ${all.length === 1 ? "fails" : "fail"} a rule.`}
      <button type="button" data-open-checks onclick={() => openView("checks")}
        >Show the checks</button
      >
    </p>
  </div>
{/if}

<style>
  .checks {
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .fresh {
    color: var(--danger);
  }

  button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
  }
</style>
