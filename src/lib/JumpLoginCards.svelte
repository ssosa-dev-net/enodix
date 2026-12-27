<script lang="ts">
  // The questions of a job's "Log in now" (#125), over the job's tab: the
  // same cards a terminal shows.
  import HostKeyCheck from "./HostKeyCheck.svelte";
  import LoginQuestions from "./LoginQuestions.svelte";
  import type { JumpLogin } from "./jumpLogin.svelte";
  import type { WorkspaceRoot } from "./madeFor";

  /** `workspace`: the job's, by its root. */
  let { login, workspace }: { login: JumpLogin; workspace: WorkspaceRoot } =
    $props();
</script>

{#if login.hostKey}
  {#key login.hostKey.id}
    <HostKeyCheck
      question={login.hostKey}
      {workspace}
      ready={login.id !== null}
      ondecide={(decision) => login.decide(decision)}
    />
  {/key}
{/if}
{#if login.prompt}
  {#key login.prompt.id}
    <LoginQuestions
      prompt={login.prompt}
      ready={login.id !== null}
      onanswer={(answers) => login.answer(answers)}
      oncancel={() => login.giveUp()}
    />
  {/key}
{/if}
