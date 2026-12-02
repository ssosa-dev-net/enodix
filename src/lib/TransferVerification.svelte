<script lang="ts">
  // What the check of an upload on the device said (#166): verified (the
  // device's checksum is the file's), not verified with the reason (the
  // upload stands), or failed with both checksums. Nothing when no check
  // was asked for (a download, or the host's `verify_uploads` off).
  import type { ChecksumMismatch, Verification } from "./files";

  interface Props {
    /** Of an upload that went through. */
    verification?: Verification | null;
    /** Of an upload whose checksum on the device differs. */
    mismatch?: ChecksumMismatch | null;
  }

  let { verification = null, mismatch = null }: Props = $props();
</script>

{#if mismatch}
  <div class="check failed" data-transfer-verification="failed">
    <p>
      Not verified: the {mismatch.algorithm} checksum on the device is not the file's.
    </p>
    <dl>
      <dt>File</dt>
      <dd data-transfer-checksum="sent"><code>{mismatch.sent}</code></dd>
      <dt>Device</dt>
      <dd data-transfer-checksum="device"><code>{mismatch.device}</code></dd>
    </dl>
  </div>
{:else if verification?.kind === "verified"}
  <p class="check verified" data-transfer-verification="verified">
    Verified on the device: its {verification.algorithm} checksum is the file's (<code
      data-transfer-checksum="device">{verification.hash}</code
    >).
  </p>
{:else if verification?.kind === "notVerified"}
  <p class="check unverified" data-transfer-verification="not-verified">
    Not verified on the device: <span data-transfer-reason
      >{verification.reason}</span
    >.
  </p>
{/if}

<style>
  .check {
    margin: 0;
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }

  .check p {
    margin: 0;
  }

  .verified {
    color: var(--ok);
  }

  .unverified {
    color: var(--muted);
  }

  .failed {
    color: var(--danger);
    display: grid;
    gap: var(--space-0-5);
  }

  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-0-5) var(--space-2);
    margin: 0;
  }

  dd {
    margin: 0;
  }

  code {
    font-family: var(--font-mono);
  }
</style>
