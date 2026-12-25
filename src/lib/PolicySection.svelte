<script lang="ts">
  // The Preferences view's "Set by your organisation" (#176): only while
  // this computer has a policy. What it decides, what of it is not applied
  // and why, who else can change it, where it is and when it was read.
  import {
    policy,
    refreshPolicy,
    type PolicyReport,
    type PolicySource,
  } from "./policy.svelte";

  /** `shown`: the view is on screen (a hidden tab stays mounted);
   * `active`: its pane is the one in use. */
  let { shown = true, active = shown }: { shown?: boolean; active?: boolean } =
    $props();

  // The time it was last read moves on without a change being told.
  $effect(() => {
    void active;
    if (shown) void refreshPolicy();
  });

  const report = $derived(policy.view?.report.set ? policy.view.report : null);

  type Decided = PolicyReport["settings"][number];
  const valuesOf = ({ value, values }: Decided) =>
    values ?? (value === undefined ? [] : [value]);

  /** Who says so, where the policy has two sources. */
  const saidBy = (source: PolicySource) =>
    report?.file && report.groupPolicy
      ? source === "file"
        ? " (policy file)"
        : " (Group Policy)"
      : "";

  const clock = new Intl.DateTimeFormat(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  /** The end of the sentence that says where the policy is. */
  const readAt = $derived(
    report?.readAtMs ? `, last read at ${clock.format(report.readAtMs)}.` : ".",
  );
</script>

{#if report}
  <section
    class="policy"
    aria-labelledby="policy-heading"
    data-policy={report.fullyApplied ? "applied" : "not-applied"}
  >
    <h3 id="policy-heading">Set by your organisation</h3>
    {#each report.notices as notice (notice)}
      <p class="problem" data-policy-problem>{notice}</p>
    {/each}
    {#if report.settings.length > 0}
      <dl>
        {#each report.settings as each (each.setting)}
          <dt>{each.title}</dt>
          <dd data-policy-setting={each.setting} data-policy-rule={each.rule}>
            {#each valuesOf(each) as value, index (index)}
              <code class="value" data-policy-value>{value}</code>
            {:else}
              <span class="rule">{each.rule}</span>
            {/each}
            {each.explanation}{saidBy(each.source)}
          </dd>
        {/each}
      </dl>
      <p class="hint">
        Holds from the next connection; what is open goes on. Your own settings
        and the workspace's files stay as they are.
      </p>
    {:else}
      <p>The policy decides nothing at the moment.</p>
    {/if}
    {#if report.notApplied.length > 0}
      <h4>Not applied as written</h4>
      <ul>
        {#each report.notApplied as mistake, index (index)}
          <li data-policy-not-applied={mistake.kind}>
            {#if mistake.key}<code>{mistake.key}</code>{/if}
            {mistake.what}{mistake.line
              ? ` (line ${mistake.line})`
              : ""}{saidBy(mistake.source)}
          </li>
        {/each}
      </ul>
    {/if}
    {#if report.alsoChangeableBy.length > 0}
      <p class="hint" data-policy-changeable-by>
        Can also be changed by {report.alsoChangeableBy.join(", ")}.
      </p>
    {/if}
    <p class="hint">
      From
      {#if report.groupPolicy}
        Group Policy (<code data-policy-key>{report.groupPolicy}</code
        >){report.file ? " and" : readAt}
      {/if}
      {#if report.file}
        <code data-policy-file>{report.file}</code>{readAt}
      {/if}
    </p>
  </section>
{/if}

<style>
  .policy {
    display: grid;
    gap: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--border);
    font-size: var(--text-sm);
  }

  h3,
  h4 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  h4 {
    font-size: var(--text-sm);
  }

  p {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
  }

  dt {
    color: var(--muted);
  }

  dd {
    margin: 0;
    line-height: 1.5;
  }

  .rule {
    font-weight: var(--weight-semibold);
  }

  .rule::after {
    content: ".";
  }

  .value {
    display: block;
    overflow-wrap: anywhere;
  }

  .hint {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  .problem {
    color: var(--warning);
  }

  ul {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    overflow-wrap: anywhere;
  }

  code {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
</style>
