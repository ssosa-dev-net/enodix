<script lang="ts">
  // The steps of a snippet, written here (#162): each step's line, what it
  // waits for, its condition and the values it keeps, and the answers,
  // stops and timeout of the whole. What the core finds wrong is shown
  // beside the field (`problems`, from `steps_check`).
  import Button from "./Button.svelte";
  import { fieldKey, type StepField, type StepProblem } from "./steps";
  import { blankStep, move, newKey, type DraftSteps } from "./stepsDraft";

  interface Props {
    draft: DraftSteps;
    problems: StepProblem[];
  }

  let { draft = $bindable(), problems }: Props = $props();

  /** What the core said about a field, as a list of messages. */
  function about(field: StepField): string[] {
    const key = fieldKey(field);
    return problems
      .filter((problem) => fieldKey(problem.field) === key)
      .map((problem) => problem.message);
  }
</script>

{#snippet issues(field: StepField)}
  {#each about(field) as message, shown (shown)}
    <p class="problem" role="alert" data-step-problem={fieldKey(field)}>
      {message}
    </p>
  {/each}
{/snippet}

<div class="steps" data-steps-editor>
  {#each about({ kind: "steps" }) as message, shown (shown)}
    <p class="problem" role="alert" data-step-problem="steps">{message}</p>
  {/each}

  <ol class="list">
    {#each draft.steps as step, at (step.key)}
      <li class="step" data-step={at}>
        <div class="head">
          <span class="number">Step {at + 1}</span>
          <span class="tools">
            <Button
              size="compact"
              data-step-up
              disabled={at === 0}
              title="Move this step up"
              onclick={() => move(draft.steps, at, at - 1)}>Up</Button
            >
            <Button
              size="compact"
              data-step-down
              disabled={at === draft.steps.length - 1}
              title="Move this step down"
              onclick={() => move(draft.steps, at, at + 1)}>Down</Button
            >
            <Button
              size="compact"
              variant="danger"
              data-step-remove
              title="Remove this step"
              onclick={() => draft.steps.splice(at, 1)}>Remove</Button
            >
          </span>
        </div>
        <div class="grid">
          <label for="step-sendkind-{step.key}">Send</label>
          <div class="field">
            <div class="row">
              <select
                id="step-sendkind-{step.key}"
                data-step-field="sendKind"
                bind:value={step.sendKind}
              >
                <option value="line">A line</option>
                <option value="enter">Just Enter</option>
                <option value="nothing">Nothing, only wait</option>
              </select>
              {#if step.sendKind === "line"}
                <input
                  id="step-send-{step.key}"
                  class="mono grow"
                  data-step-field="send"
                  aria-label="The line to send"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="The line to send"
                  bind:value={step.send}
                />
              {/if}
            </div>
            {@render issues({ kind: "send", step: at })}
          </div>

          <label for="step-wait-{step.key}">Then wait for</label>
          <div class="field">
            <div class="row">
              <select
                id="step-wait-{step.key}"
                data-step-field="wait"
                bind:value={step.wait}
              >
                <option value="prompt">The prompt</option>
                <option value="for">A pattern</option>
                <option value="nothing">Nothing</option>
              </select>
              {#if step.wait === "for"}
                <input
                  class="mono grow"
                  data-step-field="waitPattern"
                  aria-label="Pattern to wait for"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="Text, or /regular expression/"
                  bind:value={step.waitPattern}
                />
              {/if}
            </div>
            {@render issues({ kind: "wait", step: at })}
          </div>

          <label for="step-condition-{step.key}">Run</label>
          <div class="field">
            <div class="row">
              <select
                id="step-condition-{step.key}"
                data-step-field="condition"
                bind:value={step.condition}
              >
                <option value="">Always</option>
                <option value="if">If the last output showed</option>
                <option value="unless">Unless the last output showed</option>
              </select>
              {#if step.condition !== ""}
                <input
                  class="mono grow"
                  data-step-field="conditionPattern"
                  aria-label="Pattern of the condition"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="Text, or /regular expression/"
                  bind:value={step.conditionPattern}
                />
              {/if}
            </div>
            {@render issues({ kind: "condition", step: at })}
          </div>

          <label for="step-timeout-{step.key}">Timeout</label>
          <div class="field">
            <input
              id="step-timeout-{step.key}"
              class="short"
              data-step-field="timeout"
              inputmode="numeric"
              autocomplete="off"
              placeholder="Snippet's"
              bind:value={step.timeout}
            />
            <span class="unit">seconds</span>
            {@render issues({ kind: "timeout", step: at })}
          </div>

          <span class="label">Keeps</span>
          <div class="field">
            {#each step.capture as capture, index (capture.key)}
              <div class="row">
                <input
                  class="mono name"
                  data-step-field="captureName"
                  aria-label="Name of the value kept"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="name"
                  bind:value={capture.name}
                />
                <input
                  class="mono grow"
                  data-step-field="capturePattern"
                  aria-label="Pattern the value is kept with"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="/Version (\S+)/"
                  bind:value={capture.pattern}
                />
                <Button
                  size="compact"
                  data-step-capture-remove
                  title="Stop keeping this value"
                  onclick={() => step.capture.splice(index, 1)}>Remove</Button
                >
              </div>
              {@render issues({ kind: "captureName", step: at, index })}
              {@render issues({ kind: "capture", step: at, index })}
            {/each}
            <div>
              <Button
                size="compact"
                data-step-capture-add
                title="Keep a value from this step's output, for {'{{name}}'} in later steps"
                onclick={() =>
                  step.capture.push({ key: newKey(), name: "", pattern: "" })}
                >Keep a value</Button
              >
            </div>
          </div>
        </div>
      </li>
    {/each}
  </ol>
  <div>
    <Button
      size="compact"
      data-step-add
      onclick={() => draft.steps.push(blankStep())}>Add step</Button
    >
  </div>

  <h3>Answers</h3>
  <p class="note">
    A question the device may ask while a step waits, and the line that answers
    it. Never write a password here: use a variable such as <code
      >{"{{password}}"}</code
    > and you are asked for it, hidden as you type, when the steps run.
  </p>
  {#each draft.answers as answer, index (answer.key)}
    <div class="row answer" data-answer={index}>
      <div class="field grow">
        <input
          class="mono"
          data-answer-field="when"
          aria-label="Question {index + 1}"
          autocomplete="off"
          spellcheck="false"
          placeholder="Question: text, or /regular expression/"
          bind:value={answer.when}
        />
        {@render issues({ kind: "answerWhen", index })}
      </div>
      <div class="field grow">
        <input
          class="mono"
          data-answer-field="send"
          aria-label="Answer {index + 1}"
          autocomplete="off"
          spellcheck="false"
          placeholder="Answer (empty: just Enter)"
          bind:value={answer.send}
        />
        {@render issues({ kind: "answerSend", index })}
      </div>
      <Button
        size="compact"
        data-answer-remove
        onclick={() => draft.answers.splice(index, 1)}>Remove</Button
      >
    </div>
  {/each}
  <div>
    <Button
      size="compact"
      data-answer-add
      onclick={() => draft.answers.push({ key: newKey(), when: "", send: "" })}
      >Add answer</Button
    >
  </div>

  <h3>Stop at</h3>
  <p class="note">The run stops whenever one of these shows.</p>
  {#each draft.stops as stop, index (stop.key)}
    <div class="row" data-stop={index}>
      <div class="field grow">
        <input
          class="mono"
          data-stop-field
          aria-label="Stop pattern {index + 1}"
          autocomplete="off"
          spellcheck="false"
          placeholder="Text, or /regular expression/"
          bind:value={stop.pattern}
        />
        {@render issues({ kind: "stop", index })}
      </div>
      <Button
        size="compact"
        data-stop-remove
        onclick={() => draft.stops.splice(index, 1)}>Remove</Button
      >
    </div>
  {/each}
  <div>
    <Button
      size="compact"
      data-stop-add
      onclick={() => draft.stops.push({ key: newKey(), pattern: "" })}
      >Add stop pattern</Button
    >
  </div>

  <h3>Timeout</h3>
  <div class="field">
    <div class="row">
      <label for="steps-timeout">Each wait may take</label>
      <input
        id="steps-timeout"
        class="short"
        data-steps-timeout
        inputmode="numeric"
        autocomplete="off"
        bind:value={draft.timeout}
      />
      <span class="unit">seconds, unless its step says</span>
    </div>
    {@render issues({ kind: "snippetTimeout" })}
  </div>
</div>

<style>
  .steps {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }

  .step {
    padding: var(--space-2) var(--space-3);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-1-5);
  }

  .number {
    font-weight: var(--weight-semibold);
  }

  .tools {
    display: flex;
    gap: var(--space-1);
  }

  .grid {
    display: grid;
    grid-template-columns: 8rem minmax(0, 1fr);
    gap: var(--space-1-5) var(--space-3);
    align-items: start;
  }

  label,
  .label {
    color: var(--muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    padding-top: var(--space-1);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }

  .row {
    display: flex;
    gap: var(--space-2);
    align-items: center;
  }

  .grow {
    flex: 1;
    min-width: 0;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .name {
    width: 10rem;
  }

  .short {
    width: 6rem;
  }

  .unit,
  .note {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .note {
    max-width: 70ch;
  }

  h3 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .problem {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
</style>
