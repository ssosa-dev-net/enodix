<script lang="ts">
  import Link from "@lucide/svelte/icons/link";
  import Lock from "@lucide/svelte/icons/lock";
  import LockOpen from "@lucide/svelte/icons/lock-open";
  import KeyRound from "@lucide/svelte/icons/key-round";
  import { tick } from "svelte";
  import GroupStatus from "./GroupStatus.svelte";
  import ServerStatusItem from "./ServerStatusItem.svelte";
  import { groupView } from "./groupState.svelte";
  import { followFtp, ftp, ftpListening, stopFtp } from "./ftp.svelte";
  import { followSftp, sftp, stopSftp } from "./sftp.svelte";
  import { followTftp, listening, stopTftp, tftp } from "./tftp.svelte";
  import {
    askToCloseJumps,
    followSharedJumps,
    jumpText,
    sharedJumps,
  } from "./jumps.svelte";
  import type { LayoutEdit } from "./layout";
  import type { VaultStatus } from "./vault";

  interface Props {
    /** The vault's state; null until known. */
    vault: VaultStatus | null;
    /** The active session's name and terminal size, whether what is typed
     * goes out (it is connected), and whether to the whole multi-send
     * group; null: none shown. */
    session: {
      name: string;
      cols: number;
      rows: number;
      connected: boolean;
      member: boolean;
    } | null;
    /** This window's layout, for the multi-send group (#117): the item
     * shows while the group has members, in every window. */
    layout?: { groupSize: number; groupRevision: number } | null;
    onedit?: (edit: LayoutEdit) => void;
    /** Locks the unlocked vault (#96); without it the item only shows. */
    onlock?: () => void;
    /** Asks for the master password of the locked vault (#96). */
    onunlock?: () => void;
    /** Opens the TFTP panel (#137); without it the server's item only
     * shows (with its Stop button). */
    ontftp?: () => void;
    /** Opens the SFTP panel (#137), as `ontftp` does the TFTP one. */
    onsftp?: () => void;
    /** Opens the FTP panel (#137). */
    onftp?: () => void;
  }

  let {
    vault,
    session,
    layout = null,
    onedit,
    onlock,
    onunlock,
    ontftp,
    onsftp,
    onftp,
  }: Props = $props();

  const VAULT_TEXT: Record<VaultStatus, string> = {
    off: "Vault off",
    locked: "Vault locked",
    unlocked: "Vault unlocked",
    missing: "Vault file missing",
  };

  const VAULT_TITLE: Record<VaultStatus, string> = {
    off: "The vault is off (Preferences turns it on)",
    locked: "The vault is locked",
    unlocked: "Credentials are kept in the vault, unlocked",
    missing:
      "The vault was on, but its file is gone: saved logins wait until it is back or the vault is turned off",
  };

  /** Where what is typed goes, in words. */
  const typing = $derived.by(() => {
    if (!session?.connected || !inTerminal) return null;
    if (!session.member || (layout?.groupSize ?? 1) < 2)
      return `Typing goes to ${session.name}`;
    const { overview } = groupView;
    // Not left out: production may be among them.
    if (!overview)
      return `Typing goes to ${layout?.groupSize} sessions, production not known yet`;
    // One that is connecting or closed gets nothing.
    const reached = overview.members.filter(({ link }) => link === "connected");
    const production = reached.filter((member) => member.production).length;
    return `Typing goes to ${reached.length === 1 ? "1 session" : `${reached.length} sessions`}${production > 0 ? `, ${production} production` : ""}`;
  });

  /** Whether a terminal has the keyboard: with the cursor in a field or a
   * list, nothing typed goes to a session. */
  let inTerminal = $state(false);
  $effect(() => {
    const look = () => {
      inTerminal = !!document.activeElement?.closest(".xterm");
    };
    // The focus is nowhere between leaving one element and reaching another.
    const later = () => void tick().then(look);
    look();
    window.addEventListener("focusin", look);
    window.addEventListener("focusout", later);
    return () => {
      window.removeEventListener("focusin", look);
      window.removeEventListener("focusout", later);
    };
  });

  $effect(() => void followSharedJumps());
</script>

<footer class="status-line" data-status-line>
  {#if vault}
    <span class="item" data-status-vault={vault} title={VAULT_TITLE[vault]}>
      {#if vault === "unlocked"}
        <LockOpen size={12} aria-hidden="true" />
      {:else if vault === "locked"}
        <Lock size={12} aria-hidden="true" />
      {:else}
        <KeyRound size={12} aria-hidden="true" />
      {/if}
      {VAULT_TEXT[vault]}
    </span>
    {#if vault === "unlocked" && onlock}
      <button
        type="button"
        class="action"
        data-vault-lock
        title="Lock the vault: stored logins wait for the master password; open sessions stay connected"
        onclick={onlock}>Lock</button
      >
    {:else if vault === "locked" && onunlock}
      <button
        type="button"
        class="action"
        data-vault-unlock
        title="Type the master password to unlock the vault"
        onclick={onunlock}>Unlock</button
      >
    {/if}
  {/if}
  {#if layout && onedit}
    <GroupStatus
      groupSize={layout.groupSize}
      groupRevision={layout.groupRevision}
      {onedit}
    />
  {/if}
  {#if sharedJumps.list.length > 0}
    <button
      type="button"
      class="item shared"
      data-status-shared-jumps={sharedJumps.list.length}
      title={`Logged in and shared by tabs, jobs and tunnels: ${sharedJumps.list.map(jumpText).join("; ")}. Click to close.`}
      onclick={() => void askToCloseJumps().catch(() => {})}
    >
      <Link size={12} aria-hidden="true" />
      {sharedJumps.list.length === 1
        ? "1 shared connection"
        : `${sharedJumps.list.length} shared connections`}
    </button>
  {/if}
  <ServerStatusItem
    marker="tftp"
    name="TFTP"
    status={listening(tftp.status) ? tftp.status : null}
    follow={followTftp}
    onstop={stopTftp}
    onopen={ontftp}
  />
  <ServerStatusItem
    marker="sftp"
    name="SFTP"
    status={sftp.status !== null && sftp.status.ended === null
      ? sftp.status
      : null}
    follow={followSftp}
    onstop={stopSftp}
    onopen={onsftp}
  />
  <ServerStatusItem
    marker="ftp"
    name="FTP"
    status={ftpListening(ftp.status) ? ftp.status : null}
    follow={followFtp}
    onstop={stopFtp}
    onopen={onftp}
  />
  <span class="spacer"></span>
  {#if session}
    <span class="item name" data-status-session={session.name}
      >{typing ?? session.name}</span
    >
    <span
      class="item"
      data-status-size
      data-cols={session.cols}
      data-rows={session.rows}
      title="The active terminal's columns and rows"
      >{session.cols} × {session.rows}</span
    >
  {/if}
</footer>

<style>
  .status-line {
    box-sizing: border-box;
    height: 22px;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-3);
    overflow: hidden;
    background: var(--surface);
    border-top: 1px solid var(--border);
    color: var(--muted);
    font-size: var(--text-xs);
    white-space: nowrap;
  }

  .item {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .shared {
    height: 18px;
    padding: 0 var(--space-1);
    border: none;
    background: none;
    font: inherit;
    color: inherit;
    cursor: pointer;
  }

  .shared:hover {
    text-decoration: underline;
  }

  .action {
    height: 18px;
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }

  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .spacer {
    flex: 1;
  }
</style>
