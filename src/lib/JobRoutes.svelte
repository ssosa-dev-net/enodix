<script lang="ts">
  // The jump hosts of a planned job (#125): the ways that are logged in to
  // already, over which its hosts run, and the others, with "Log in now":
  // nobody answers a login while a job runs, so hosts are left out behind one
  // that asks or that needs a touch of a security key. One with a stored
  // login may ask for a code on top, which nothing tells beforehand. The
  // login opens the connection the job then uses; the tab plans again once
  // it is there.
  import type { JumpLogin } from "./jumpLogin.svelte";
  import { jumpText, type JobRoute } from "./jumps.svelte";
  import { visible } from "./visible";

  interface Props {
    /** The kept plan whose ways these are. */
    plan: number;
    routes: JobRoute[];
    login: JumpLogin;
    /** Planning or starting: no login starts now. */
    disabled: boolean;
  }

  let { plan, routes, login, disabled }: Props = $props();

  const last = (route: JobRoute) => route.jumpHosts.at(-1) ?? "";
  const through = (route: JobRoute) =>
    route.jumpHosts.length > 1
      ? ` (through ${visible(route.jumpHosts.slice(0, -1).join(", "))})`
      : "";
  const sentence = (text: string) =>
    `${text.charAt(0).toUpperCase()}${text.slice(1)}.`;
  /** What the login under way says: first what it waits for. */
  const said = $derived(
    login.waitsFor !== null ? sentence(login.waitsFor) : login.notice,
  );
  const hosts = (count: number) => (count === 1 ? "1 host" : `${count} hosts`);

  /** The ways worth a line: those the user can do something about, or
   * should know of. */
  const shown = $derived(
    routes
      .map((route, index) => ({ route, index }))
      .filter(
        ({ route }) =>
          route.open !== null || route.skipped > 0 || route.canLogIn,
      ),
  );
</script>

{#each shown as { route, index } (route.jumpHosts.join("\n"))}
  <div
    class="route"
    data-job-route={last(route)}
    data-route-open={route.open ? "" : undefined}
  >
    {#if route.open}
      <p>
        Connected to {visible(jumpText(route.open))}: {hosts(route.hosts)} of this
        job {route.hosts === 1 ? "goes" : "go"} over that connection.
      </p>
    {:else}
      <p>
        {#if route.skipped > 0}
          {hosts(route.skipped)}
          {route.skipped === 1 ? "is" : "are"} left out: the login to the jump host
          <strong>{visible(last(route))}</strong>{through(route)} asks something or
          needs a touch of a security key, and nobody answers while a job runs.
          {#if !route.canLogIn}
            Logins to jump hosts are not shared now (Preferences).
          {/if}
        {:else}
          {hosts(route.hosts)}
          {route.hosts === 1 ? "goes" : "go"} through the jump host
          <strong>{visible(last(route))}</strong>{through(route)}: the job logs
          in to it with its stored login. If it asks for a code as well, log in
          now.
        {/if}
      </p>
      {#if route.canLogIn}
        <button
          type="button"
          data-job-jump-login={last(route)}
          disabled={disabled || login.name !== null}
          onclick={() => void login.logIn(plan, index, last(route))}
          >Log in to {visible(last(route))} now</button
        >
      {/if}
    {/if}
  </div>
{/each}
{#if login.name !== null}
  <div class="route" role="status" data-job-jump-logging-in={login.name}>
    <p>
      Logging in to {visible(login.name)}…{said ? ` ${visible(said)}` : ""}
    </p>
    <button type="button" data-job-jump-cancel onclick={() => login.giveUp()}
      >Cancel</button
    >
  </div>
{/if}
{#if login.failure}
  <p class="failure" role="alert" data-job-jump-failure>
    {visible(login.failure)}
  </p>
{/if}

<style>
  .route {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  p {
    margin: 0;
    flex: 1 1 16rem;
    font-size: var(--text-sm);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  .failure {
    flex: none;
    color: var(--danger);
  }
</style>
