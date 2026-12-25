<script lang="ts">
  // A folder's description, in its details: saved as the box is left. One
  // that changed on disk (a git pull) while the user typed here is shown
  // beside theirs, for them to choose (#596). Mounted per folder.
  import { onDestroy, tick } from "svelte";
  import ChangedOnDisk from "./ChangedOnDisk.svelte";
  import CopyButton from "./CopyButton.svelte";
  import { inventory, setFolderDescription } from "./inventory.svelte";
  import { listDescription } from "./leftFields";
  import { followOnDisk } from "./onDisk.svelte";
  import type { WorkspaceRoot } from "./madeFor";
  import { ChangedOnDisk as Changed } from "./workspace";

  interface Props {
    /** The workspace the details were opened in (#518). */
    workspace: WorkspaceRoot;
    path: string;
    description: string | null;
  }

  let { workspace, path, description }: Props = $props();

  // Read once: when the details close during a save, the prop is already the
  // next folder's.
  // svelte-ignore state_referenced_locally
  const here = path;

  /** A folder without a description has a blank one here, never none. */
  const entry = (text: string | null) => ({ name: here, text: text ?? "" });

  // svelte-ignore state_referenced_locally
  let shown = $state.raw(entry(description));
  // svelte-ignore state_referenced_locally
  let text = $state(description ?? "");
  let saving = $state(false);
  /** Ends with the saves begun so far. */
  let running: Promise<unknown> = Promise.resolve();
  let closed = false;
  const folder = here || "the workspace folder";
  onDestroy(() => {
    closed = true;
    if (disk.other)
      inventory.editError = `What you typed as the description of ${folder} was not saved: it changed on disk meanwhile.`;
  });
  listDescription({
    unsaved: () => (text === shown.text ? null : folder),
    saved: () => running,
  });

  const disk = followOnDisk({
    shown: () => shown,
    listed: () => entry(description),
    mine: () => entry(text),
    edited: () => text !== shown.text,
    saving: () => saving,
    take: (now) => {
      shown = entry(now?.text ?? null);
      text = shown.text;
    },
    keep: (now) => (shown = entry(now?.text ?? null)),
  });

  /** The box was left, with other text than what is being saved. */
  let leftAgain = false;

  function begin() {
    running = Promise.allSettled([running, save()]);
  }

  async function save() {
    // The user chooses first.
    if (disk.other) return;
    if (saving) {
      leftAgain = true;
      return;
    }
    if (text === shown.text) return;
    saving = true;
    leftAgain = false;
    const sent = text;
    let saved = await setFolderDescription(workspace, here, shown.text, sent);
    // Another item may be shown by now, or none: nowhere left to choose.
    if (closed) {
      if (saved === true && leftAgain)
        saved = await setFolderDescription(workspace, here, sent.trim(), text);
      if (saved instanceof Changed) inventory.editError = String(saved);
      return;
    }
    saving = false;
    if (saved instanceof Changed) {
      const now = entry(saved.now as string | null);
      disk.refused(new Changed(saved.why, now));
    } else if (text === sent) {
      // What the file holds: the old one if the edit was refused.
      shown = entry(description);
      text = shown.text;
    } else {
      // Typed on meanwhile. What came from the disk since is not shown yet.
      if (saved) shown = entry(sent.trim());
      if (leftAgain) {
        // Until then the version heard of before the save counts as another.
        await tick();
        await save();
      }
    }
  }
</script>

{#if disk.other}
  <ChangedOnDisk
    title="This description changed on disk while you edited it here. Yours is not saved."
    changes={[
      {
        id: "description",
        label: null,
        values: [
          { label: null, mine: text, theirs: disk.other.now?.text ?? "" },
        ],
      },
    ]}
    keepTitle="Save what you typed over the version on disk"
    onchoose={(_, keep) => {
      disk.choose(keep);
      begin();
    }}
  />
{/if}
<span class="row">
  <textarea
    name="folder-description"
    aria-label="Description"
    rows="4"
    bind:value={text}
    onchange={(event) => {
      text = event.currentTarget.value;
      begin();
    }}></textarea>
  <CopyButton value={shown.text} what="description" />
</span>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-1);
  }

  textarea {
    flex: 1;
    width: 100%;
    resize: vertical;
  }
</style>
