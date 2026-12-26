<script lang="ts">
  // The MAC vendor lookup in the Network tools tab (#685): one address, or a
  // device's whole table pasted. The list is the app's own: nothing is asked
  // online.
  import {
    lookUpMac,
    macListDate,
    type MacAnswer,
  } from "./networkTools.svelte";

  let text = $state("");
  let answer = $state<MacAnswer | null>(null);
  let hint = $state<string | null>(null);
  let listDate = $state<string | null>(null);

  macListDate().then(
    (date) => (listDate = date),
    () => {},
  );

  $effect(() => {
    if (text.trim() === "") {
      answer = null;
      hint = null;
      return;
    }
    let stale = false;
    lookUpMac(text).then(
      (found) => {
        if (stale) return;
        answer = found;
        hint = null;
      },
      (reason) => {
        if (stale) return;
        answer = null;
        hint = String(reason);
      },
    );
    return () => {
      stale = true;
    };
  });
</script>

<section>
  <label>
    <span>MAC addresses: one, or a device's MAC address table pasted</span>
    <textarea
      name="mac"
      rows="3"
      spellcheck="false"
      autocomplete="off"
      placeholder="00:1b:54:c2:33:01, 001b.54c2.3301 or 00-1B-54"
      bind:value={text}></textarea>
  </label>
  {#if hint}<p class="hint" role="status" data-mac-hint>{hint}</p>{/if}
  {#if answer}
    <table>
      <thead>
        <tr><th>Address</th><th>Cisco form</th><th>Maker</th><th>Note</th></tr>
      </thead>
      <tbody>
        {#each answer.addresses as found (found.colon)}
          <tr data-mac={found.colon}>
            <td><code>{found.colon}</code></td>
            <td><code>{found.dotted ?? ""}</code></td>
            <td data-mac-vendor
              >{#if found.vendor}{found.vendor}{:else}<span class="hint"
                  >Not in the list</span
                >{/if}</td
            >
            <td>{found.note ?? ""}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if answer.more}
      <p class="hint">
        Only the first {answer.addresses.length} addresses are shown.
      </p>
    {/if}
  {/if}
  <p class="hint" data-mac-list-date={listDate}>
    The makers come from the public list of the IEEE{listDate
      ? ` of ${listDate}`
      : ""}, which is part of the app and is renewed with each version. Nothing
    is looked up online.
  </p>
</section>

<style>
  section {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
  }

  label {
    display: grid;
    gap: var(--space-1);
    max-width: 100%;
  }

  label > span {
    color: var(--muted);
    font-size: var(--text-xs);
  }

  textarea {
    width: 36rem;
    max-width: 100%;
    box-sizing: border-box;
    resize: vertical;
    font-family: var(--font-mono);
  }

  p {
    margin: 0;
    max-width: 48rem;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .hint {
    color: var(--muted);
  }

  table {
    border-collapse: collapse;
  }

  th,
  td {
    padding: var(--space-1) var(--space-4) var(--space-1) 0;
    border-bottom: 1px solid var(--border);
    text-align: left;
    vertical-align: top;
  }

  th {
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  code {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
</style>
