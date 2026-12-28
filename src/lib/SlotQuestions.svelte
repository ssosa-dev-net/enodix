<script lang="ts">
  // What is asked over a session's terminal before something is sent: a
  // paste to several sessions, whether a snippet may run on this computer, and
  // the values a snippet's variables lack.
  import type { TabPasteQuestion } from "./groupPaste";
  import PasteConfirm from "./PasteConfirm.svelte";
  import SnippetRunsHere from "./SnippetRunsHere.svelte";
  import SnippetVariables from "./SnippetVariables.svelte";
  import type { Environment, LocalSnippetQuestion } from "./workspace";

  interface Props {
    /** The paste pasted in this tab, if one waits. */
    paste: TabPasteQuestion | null;
    /** The snippet sent from this tab whose variables lack a value;
     * `group`: it goes to the multi-send group. */
    asking: {
      name: string;
      names: string[];
      group: boolean;
      /** Asked is whether it may run on this computer. */
      here?: LocalSnippetQuestion;
    } | null;
    /** The session's name, such as its host's. */
    name: string;
    environment: Environment | null;
    /** What the multi-send group is called. */
    groupName: string;
    onsend: (answers: Record<string, string>) => void;
    /** The user lets the snippet run on this computer. */
    onrunhere: () => void;
    oncancel: () => void;
  }

  let {
    paste,
    asking,
    name,
    environment,
    groupName,
    onsend,
    onrunhere,
    oncancel,
  }: Props = $props();
</script>

{#if paste}
  {@const question = paste}
  <PasteConfirm
    text={question.text}
    lineCount={question.lineCount}
    target={name}
    environment={question.environment}
    lineDelayMs={0}
    members={question.members}
    scope={question.scope}
    controls={question.controls}
    controlLines={question.controlLines}
    controlLineCount={question.controlLineCount}
    markerRemoved={question.markerRemoved}
    guarded={question.guarded}
    onsend={() => question.answer(true)}
    oncancel={() => question.answer(false)}
  />
{/if}
{#if asking?.here}
  <SnippetRunsHere
    question={asking.here}
    target={name}
    onrun={onrunhere}
    {oncancel}
  />
{:else if asking}
  <SnippetVariables
    snippet={asking.name}
    target={asking.group ? groupName : name}
    {environment}
    names={asking.names}
    {onsend}
    {oncancel}
  />
{/if}
