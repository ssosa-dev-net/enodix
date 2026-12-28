<script lang="ts">
  // The backup on login's question (#89): the host's backup on login is
  // the workspace's setting, and it sends its platform definition's
  // commands where the user does not see them. Nothing is sent until the
  // user answers here; the terminal stays usable meanwhile.
  import PlatformReview from "./PlatformReview.svelte";
  import { visible, visibleName } from "./visible";
  import type { LoginBackupDecision, LoginBackupQuestion } from "./session";

  interface Props {
    question: LoginBackupQuestion;
    ondecide: (decision: LoginBackupDecision) => void;
  }

  let { question, ondecide }: Props = $props();
</script>

<div
  class="login-backup-question"
  role="group"
  aria-label="Back up at login?"
  data-login-backup-question
>
  <p>
    The workspace asks to back up <strong>{visibleName(question.name)}</strong>
    at each login. The app would send, on a second channel you do not see:
    {#each question.commands as command, index (index)}
      {index > 0 ? ", " : ""}<code data-login-backup-command
        >{visible(command)}</code
      >
    {/each}{#if question.enableSecretOf}
      , and type the enable secret of <strong
        >{visibleName(question.enableSecretOf)}</strong
      >
      when the device asks for it{/if}.
  </p>
  {#if !question.platformApproved}
    <p class="unapproved" data-login-backup-unapproved>
      Its platform definition comes from the workspace and is not approved on
      this computer. Backing up approves it too.
    </p>
    <PlatformReview platform={question.platform} />
  {/if}
  <div class="actions">
    <button
      data-login-backup-decision="notNow"
      onclick={() => ondecide("notNow")}
    >
      Not now
    </button>
    <button
      data-login-backup-decision="always"
      onclick={() => ondecide("always")}
    >
      Back up this host at login
    </button>
  </div>
</div>

<style>
  .login-backup-question {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-2);
    background: var(--surface);
    border-top: 1px solid var(--border);
    font-size: var(--text-xs);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .unapproved {
    color: var(--warning);
  }

  code {
    font-family: var(--font-mono);
    white-space: pre-wrap;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }

  button {
    min-height: var(--control-height-small);
    padding: 0 var(--space-2);
    font-size: var(--text-xs);
  }
</style>
