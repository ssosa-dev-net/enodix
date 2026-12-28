<script lang="ts">
  import SessionBar from "./SessionBar.svelte";
  import { cardHold } from "./cardHold.svelte";
  import { sizeText } from "./files";
  import type { ModemProtocol, TransferQuestion } from "./modem";

  interface Props {
    /** The question; a new question needs a new component (`{#key}`). */
    question: TransferQuestion;
    /** YMODEM cannot skip a file: no ends the transfer. */
    protocol: ModemProtocol;
    /** The answer, naming the question it answers. */
    onanswer: (question: number, yes: boolean) => void;
  }

  let { question, protocol, onanswer }: Props = $props();
  // No answer for a moment after the question appears (#351): the second
  // click of a double-click on the question before lands nowhere.
  const hold = cardHold();

  const text = $derived.by(() => {
    if (question.kind === "moreFiles")
      return `The device has sent ${question.files} files (skipped ones counted), as many as this receive takes without asking. Take more?`;
    const what =
      question.size === null
        ? `${question.file} has no stated size, and nothing is left`
        : `${question.file} is ${sizeText(question.size)}, more than the ${sizeText(question.left)} left`;
    return `The device says ${what} of what this receive takes. Take it?`;
  });
</script>

<SessionBar
  role="alert"
  data-transfer-question={question.kind}
  data-card-held={hold.held || undefined}
  {@attach hold.guard}
>
  <span class="reason">{text}</span>
  <button
    data-transfer-answer="yes"
    disabled={hold.held}
    onclick={() => onanswer(question.id, true)}
    >{question.kind === "moreFiles" ? "Take more" : "Take it"}</button
  >
  <button
    data-transfer-answer="no"
    disabled={hold.held}
    onclick={() => onanswer(question.id, false)}
    >{question.kind === "moreFiles" || protocol === "ymodem"
      ? "Stop here"
      : "Skip it"}</button
  >
</SessionBar>
