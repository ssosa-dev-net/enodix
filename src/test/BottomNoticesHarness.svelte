<script lang="ts">
  // The bottom notices as the window puts them up all at once (#98): a job
  // still running, the vault card and the restore bar's offer, in the one
  // column (`BottomNotices.test.ts`).
  import BottomNotices from "../lib/BottomNotices.svelte";
  import JobNotice from "../lib/JobNotice.svelte";
  import RestoreBar from "../lib/RestoreBar.svelte";
  import VaultNotice from "../lib/VaultNotice.svelte";
</script>

<BottomNotices>
  <JobNotice role="status" data-job-still-running="run-1">
    <span>"Backup" is still running. Find it in Jobs.</span>
    <button type="button" class="compact" data-job-notice="show"
      >Show in Jobs</button
    >
    <button
      type="button"
      class="compact dismiss"
      data-job-notice="dismiss"
      aria-label="Dismiss">x</button
    >
  </JobNotice>
  <VaultNotice unlocks={0} onlocked={() => {}} />
  <RestoreBar
    offer={{ tabs: 3, panes: 2, names: ["r1", "r2", "r3"] }}
    closed={0}
    reconnectable={0}
    onrestore={() => {}}
    ondismiss={() => {}}
    onconnectall={() => {}}
  />
</BottomNotices>
