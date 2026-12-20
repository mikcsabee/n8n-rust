<script lang="ts">
  import { onMount } from "svelte";
  import { codeToHtml } from "shiki";
  import type { LabJobRow, LabTest } from "$lib/types/flows";
  import type { CatalogFlow, Job } from "$lib/types/workbench";
  import { runJob } from "$lib/project-client";
  import { n8nHostAllowed } from "$lib/stores/n8n";
  import ScoreTable from "./ScoreTable.svelte";
  import SpinCube from "./SpinCube.svelte";

  let {
    flow,
    capability,
    labTest
  }: {
    flow: string;
    capability?: CatalogFlow["actions"];
    labTest: LabTest;
  } = $props();

  let globals: string = $state("");
  let vars: string = $state("");
  let activeTab: "title" | "lab" | "performance" = $state("title");
  let labLoading = $state(false);
  let performanceLoading = $state(false);
  let labResult = $state<Job>();
  let performanceResult = $state<Job>();
  let labErrorText = $state("");
  let performanceErrorText = $state("");

  const labRows = $derived((labResult?.result?.results as LabJobRow[] | undefined) ?? []);
  function errorText(errorValue: unknown) {
    if (errorValue && typeof errorValue === 'object' && 'message' in errorValue) {
      return ['node' in errorValue ? errorValue.node : undefined, errorValue.message].filter(Boolean).join(' ? ');
    }
    return displayValue(errorValue);
  }

  function displayValue(value: unknown) {
    if (value === undefined) return '—';
    return typeof value === 'string' ? value : JSON.stringify(value);
  }

  onMount(async () => {
    if (labTest && labTest.globals) {
      globals = await codeToHtml(labTest.globals, {
        lang: "javascript",
        theme: "github-dark"
      });
    }
    if (labTest && labTest.vars) {
      vars = await codeToHtml(labTest.vars, {
        lang: "javascript",
        theme: "everforest-dark"
      });
    }
  });

  async function run(tab: "lab" | "performance") {
    const lab = tab === "lab";
    const cached = lab ? labResult : performanceResult;
    if ((activeTab !== tab && cached) || (lab ? labLoading : performanceLoading)) {
      activeTab = tab;
      return;
    }
    const hosted = $n8nHostAllowed;
    activeTab = tab;
    if (lab) {
      labResult = undefined;
      labLoading = true;
    } else {
      performanceResult = undefined;
      performanceLoading = true;
    }
    try {
      const result = await runJob({
        flow,
        action: lab ? 'lab' : 'perf', input: { kind: 'test', title: labTest.title }, hosted, confirmLive: hosted
      });
      if (lab) labResult = result;
      else performanceResult = result;
    } catch (failure) {
      if (lab) labErrorText = String(failure);
      else performanceErrorText = String(failure);
    } finally {
      if (lab) labLoading = false;
      else performanceLoading = false;
    }
  }

  function getClasses(tab: string): string {
    if (tab === activeTab) {
      return "inline-block py-2 px-4 text-black-500 border-b-2 border-black-500 font-semibold focus:outline-none cursor-pointer";
    }

    return "inline-block py-2 px-4 text-black-500 hover:text-black-800 border-b-2 border-transparent hover:border-black-500 focus:outline-none cursor-pointer";
  }
</script>

<ul class="flex">
  <li class="mr-1">
    <button onclick={() => activeTab = "title"} class={getClasses("title")}>
      {labTest.title}
    </button>
  </li>
  {#if labTest.validTest}
    <li class="mr-1">
      <button title={capability?.lab.reason ?? "Run lab"} disabled={!($n8nHostAllowed ? capability?.hosted.enabled : capability?.lab.enabled)} onclick={() => run("lab")} class={getClasses("lab")}>
        {#if labLoading}🏃‍➡️{:else if activeTab === "lab"}🔄{:else}🧪{/if}
      </button>
    </li>
    <li class="mr-1">
      <button title={capability?.perf.reason ?? "Measure performance"} disabled={!($n8nHostAllowed ? capability?.hosted.enabled : capability?.perf.enabled)} onclick={() => run("performance")} class={getClasses("performance")}>
        {#if performanceLoading}🏃‍➡️{:else if activeTab === "performance"}🔄{:else}⏱️{/if}
      </button>
    </li>
  {/if}
</ul>
{#if activeTab === "lab"}
  {#if labLoading}
    <div class="spin-cube flex justify-center">
      <SpinCube />
    </div>
  {:else if labResult}
    {#if !labRows.length && labResult.result?.error}
      <p class="lab-error" role="alert">{errorText(labResult.result.error)}</p>
    {/if}
    {#each labRows as row}
      {@const outcome = row.run.outcomes?.rust ?? row.run.outcomes?.n8n}
      {@const runError = outcome?.error ?? row.run.error}
      {#if runError}
        <p class="lab-error" role="alert">{row.model ? row.model + ": " : ""}{errorText(runError)}</p>
      {/if}
    {/each}
    {#if labRows.length}
      <ScoreTable rows={labRows} {labTest} />
    {/if}
  {:else if labErrorText.length > 0}
    <pre>{labErrorText}</pre>
  {/if}
{:else if activeTab === "performance"}
  {#if performanceLoading}
    <div class="spin-cube flex justify-center">
      <SpinCube />
    </div>
  {:else if performanceResult}
    <pre>{JSON.stringify(performanceResult.result?.executionMs ?? performanceResult.result, null, 2)}</pre>
  {:else if performanceErrorText.length > 0}
    <pre>{performanceErrorText}</pre>
  {/if}
{:else}
  {#if globals}
    <div class="lab-code globals">
      <!-- eslint-disable-next-line svelte/no-at-html-tags -->
      {@html globals}
    </div>
  {/if}

  {#if vars}
    <div class="lab-code">
      <!-- eslint-disable-next-line svelte/no-at-html-tags -->
      {@html vars}
    </div>
  {/if}

  {#if labTest.expectations && labTest.expectations.length > 0}
    <div class="expectations">
      {#each labTest.expectations as row (row.field + ":" + row.check)}
        <div class="expectation-row">
          <span class="field">{row.field}</span>
          <span class="expectation">{row.expectation}</span>
          <span class="check">{row.check}</span>
        </div>
      {/each}
    </div>
  {:else if labTest.prompt}
    <!-- Legacy judge prompt, kept until the migration deletes prompt support -->
    <pre class="prompt">{labTest.prompt}</pre>
  {:else if labTest.type === "test"}
    <p class="no-expectations">
      ⚠️ No expectations — this test has neither an expectations table nor a legacy prompt, so
      running it will fail.
    </p>
  {/if}
{/if}

<style>
  .lab-error {
    padding: 6px 12px;
    color: #b91c1c;
  }
  ul {
    list-style-type: none;
    margin: 1rem 1rem 0;
  }
  .lab-code {
    flex: none;
    border-radius: 8px;
    overflow: hidden;
  }
  .lab-code :global(.shiki) {
    padding: 5px 12px;
    overflow-x: auto;
  }
  .globals {
    margin-bottom: 40px;
  }
  .prompt {
    white-space: pre-wrap;
    word-break: break-word;
    overflow-wrap: break-word;
    padding: 5px 12px;
  }
  .expectations {
    padding: 5px 12px;
    margin-bottom: 40px;
  }
  .expectation-row {
    display: flex;
    gap: 12px;
    padding: 2px 0;
    font-size: 0.9em;
  }
  .expectation-row .field {
    font-weight: 600;
    min-width: 120px;
  }
  .expectation-row .check {
    color: gray;
    font-style: italic;
  }
  .no-expectations {
    padding: 5px 12px;
    color: #b45309;
  }
  .spin-cube {
    margin: 4rem;
  }
</style>
