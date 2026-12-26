<script lang="ts">
  // The Network tools tab (#685): ping, traceroute, the subnet calculator
  // and the MAC vendor lookup, for one host of the workspace or for what the
  // user types. Each keeps what it shows while another one is in front. For a
  // host that sessions reach through a jump host or a proxy it says that a
  // ping goes another way, and starts none by itself.
  import { tick, untrack } from "svelte";
  import Calculator from "@lucide/svelte/icons/calculator";
  import EthernetPort from "@lucide/svelte/icons/ethernet-port";
  import Radar from "@lucide/svelte/icons/radar";
  import Route from "@lucide/svelte/icons/route";
  import { inventory, workspaceHere } from "./inventory.svelte";
  import { giveToView } from "./keys";
  import MacTool from "./MacTool.svelte";
  import {
    asked,
    hostTarget,
    type HostTarget,
    type Tool,
  } from "./probes.svelte";
  import ProbeTool from "./ProbeTool.svelte";
  import SubnetTool from "./SubnetTool.svelte";
  import { findHost } from "./workspace";

  interface Props {
    /** The workspace host it is about; null: none in particular. */
    host: string | null;
  }

  let { host }: Props = $props();
  /** The workspace it was opened in (#518). */
  const workspace = workspaceHere();

  const TOOLS = [
    { id: "ping", label: "Ping", icon: Radar },
    { id: "trace", label: "Traceroute", icon: Route },
    { id: "subnet", label: "Subnet calculator", icon: Calculator },
    { id: "mac", label: "MAC vendor", icon: EthernetPort },
  ] as const;

  const name = $derived(
    host === null
      ? null
      : ((inventory.workspace &&
          findHost(inventory.workspace.tree, host)?.name) ??
          host),
  );

  let root = $state<HTMLElement>();
  let tool = $state<Tool>("ping");
  let ping = $state<ProbeTool>();
  let trace = $state<ProbeTool>();
  let target = $state<HostTarget | null>(null);
  /** Why the host's address could not be read. */
  let unreadable = $state<string | null>(null);

  // The host as it is now: read again after every change of the workspace.
  $effect(() => {
    void inventory.workspace;
    void readHost();
  });

  let reads = 0;
  let newest: Promise<HostTarget | null> = Promise.resolve(null);
  /** The host as it is now. A read that another one overtook gives that
   * one's answer: a ping must never go by an older one. */
  function readHost(): Promise<HostTarget | null> {
    newest = readOnce();
    return newest;
  }
  async function readOnce(): Promise<HostTarget | null> {
    if (host === null) return null;
    const mine = ++reads;
    let read: HostTarget | null = null;
    let problem: string | null = null;
    try {
      read = await hostTarget(workspace, host);
    } catch (error) {
      problem = String(error);
    }
    if (mine !== reads) return newest;
    target = read;
    unreadable = problem;
    return read;
  }

  // Asked for from the host's menu or the palette, now or before this tab
  // was there.
  $effect(() => {
    const now = asked.now;
    if (now?.host === host) untrack(() => void follow(now));
  });

  let followed = 0;
  async function follow(now: NonNullable<typeof asked.now>) {
    if (now.count === followed) return;
    followed = now.count;
    tool = now.tool;
    await tick();
    giveToView(
      root?.querySelector<HTMLElement>(
        `[data-tool="${now.tool}"] :is(input, textarea)`,
      ),
    );
    if (host === null || (now.tool !== "ping" && now.tool !== "trace")) return;
    // As the host is now, not as it was when the tab opened.
    const read = await readHost();
    if (now.count !== followed || read?.warning !== null) return;
    await tick();
    (now.tool === "ping" ? ping : trace)?.startForHost();
  }
</script>

<div class="tools" data-view="tools" data-host={host ?? ""} bind:this={root}>
  <header>
    <h2>Network tools{name === null ? "" : ` for ${name}`}</h2>
    <div class="choice" role="group" aria-label="Tool">
      {#each TOOLS as { id, label, icon: Icon } (id)}
        <button
          type="button"
          data-tool-choice={id}
          aria-pressed={tool === id}
          onclick={() => (tool = id)}
        >
          <Icon size={14} aria-hidden="true" />
          {label}
        </button>
      {/each}
    </div>
  </header>
  {#if unreadable}
    <p class="error" role="alert">{unreadable}</p>
  {/if}
  <div data-tool="ping" hidden={tool !== "ping"}>
    <ProbeTool bind:this={ping} kind="ping" host={target} />
  </div>
  <div data-tool="trace" hidden={tool !== "trace"}>
    <ProbeTool bind:this={trace} kind="trace" host={target} />
  </div>
  <div data-tool="subnet" hidden={tool !== "subnet"}>
    <SubnetTool address={target?.address ?? ""} />
  </div>
  <div data-tool="mac" hidden={tool !== "mac"}><MacTool /></div>
</div>

<style>
  .tools {
    height: 100%;
    min-height: 0;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    /* Clear of the side view's fold handle, as the Files tab is. */
    padding: var(--space-3) var(--space-3) var(--space-3)
      calc(var(--space-3) + 10px);
    overflow: auto;
    background: var(--bg);
    font-size: var(--text-sm);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
    align-items: center;
  }

  h2 {
    margin: 0;
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    overflow-wrap: anywhere;
  }

  .choice {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }

  .choice button {
    display: inline-flex;
    gap: var(--space-1-5);
    align-items: center;
    min-height: var(--control-height);
    padding: 0 var(--space-3);
    font-size: var(--text-sm);
    color: var(--muted);
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius-md);
  }

  .choice button:hover {
    color: var(--text);
    background: var(--surface-raised);
  }

  .choice button[aria-pressed="true"] {
    color: var(--text);
    background: var(--selected);
    border-color: var(--control-border);
  }

  .choice button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .error {
    margin: 0;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
