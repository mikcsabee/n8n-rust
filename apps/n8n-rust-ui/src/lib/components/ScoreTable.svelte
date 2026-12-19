<script lang="ts">
  import { Cpu, Eye, Info, TestTube } from "lucide-svelte";
  import { codeToHtml } from "shiki";
  import { onMount } from "svelte";
  import type { LabResult, ExpectationResult, LabTest } from "$lib/types/flows";
  import { config } from "$lib/stores/config";

  let {
    labResult,
    labTest
  }: {
    labResult: LabResult;
    labTest: LabTest;
  } = $props();

  const executionModels = $derived($config?.supportedModels ?? []);
  const expectations = $derived(labTest.expectations ?? []);

  // A model's expectation results, keyed by row key
  function getResult(executionModel: string): Map<string, ExpectationResult> {
    const rows =
      labResult.find((row) => row.execution_model === executionModel)?.expectations ?? [];
    return new Map(rows.map((row) => [row.key, row]));
  }

  let code: string = $state("");
  let showCodes: boolean = $state(false);

  onMount(async () => {
    let str = "";

    for (const row of labResult) {
      str += `"${row.execution_model}" = ${JSON.stringify(row.flow_result, null, 2)}\n`;
    }

    code = await codeToHtml(str, {
      lang: "javascript",
      theme: "github-light"
    });
  });

  // Reuse the old red→yellow→green gradient, mapped from the 0–1 probability
  // (score × 100), so the color scale survives the redesign unchanged
  function getCellColor(score: number): string {
    const n = score * 100;
    let red: number, green: number, blue: number;

    // Colors in RGB
    const redColor = { r: 248, g: 50, b: 18 }; // #f83212
    const yellowColor = { r: 254, g: 222, b: 0 }; // #fede00
    const greenColor = { r: 10, g: 112, b: 41 }; // #0a7029

    if (n <= 50) {
      // Interpolate between Red (#f83212) and Yellow (#fede00)
      red = Math.round(redColor.r + (yellowColor.r - redColor.r) * (n / 50));
      green = Math.round(redColor.g + (yellowColor.g - redColor.g) * (n / 50));
      blue = Math.round(redColor.b + (yellowColor.b - redColor.b) * (n / 50));
    } else {
      // Interpolate between Yellow (#fede00) and Green (#0a7029)
      red = Math.round(yellowColor.r + (greenColor.r - yellowColor.r) * ((n - 50) / 50));
      green = Math.round(yellowColor.g + (greenColor.g - yellowColor.g) * ((n - 50) / 50));
      blue = Math.round(yellowColor.b + (greenColor.b - yellowColor.b) * ((n - 50) / 50));
    }

    // Convert the RGB values to a hex color string
    const hexColor = `#${red.toString(16).padStart(2, "0")}${green.toString(16).padStart(2, "0")}${blue.toString(16).padStart(2, "0")}`;

    return hexColor;
  }
</script>

{#if showCodes}
  <!-- eslint-disable-next-line svelte/no-at-html-tags -->
  {@html code}
{/if}

<table class="w-full table-auto text-left">
  <thead>
    <tr>
      <th class="px-4 py-2">
        <div class="group relative flex items-center space-x-2">
          <button
            class="cursor-pointer px-3"
            onclick={() => (showCodes = !showCodes)}
            aria-label="Toggle code view"
          >
            <Eye />
          </button>
        </div>
      </th>
      {#each executionModels as model (model)}
        <th class="bg-blue-500 px-4 py-2 text-white">
          <div class="group relative flex items-center space-x-2">
            <Cpu />
            &nbsp;
            {model}
          </div>
        </th>
      {/each}
    </tr>
  </thead>
  <tbody>
    {#each expectations as expectation (expectation.key)}
      <tr>
        <td class="bg-blue-100 px-4 py-2 font-bold">
          <div class="group relative flex items-center space-x-2">
            <TestTube />
            <div>
              <div class="field">{expectation.field}</div>
              <div class="expectation">{expectation.expectation}</div>
            </div>
            <Info class="h-4 w-4 cursor-pointer text-gray-400 hover:text-gray-600" />
            <div
              class="absolute bottom-full mb-1 hidden min-w-[200px]
              rounded bg-gray-800 px-3 py-2 text-xs text-white shadow
              group-hover:block"
            >
              {expectation.question.instructions}
            </div>
          </div>
        </td>
        {#each executionModels as model (model)}
          {@const cell = getResult(model).get(expectation.key)}
          {#if cell}
            <td class="relative px-4 py-2" style={`background-color: ${getCellColor(cell.score)}`}>
              <div class="group relative flex items-center space-x-2">
                <span>{cell.score}</span>
                {#if cell.pass}✅{:else}❌{/if}
                <Info class="h-4 w-4 cursor-pointer text-gray-400 hover:text-gray-600" />
                <div
                  class="absolute bottom-full mb-1 hidden min-w-[200px]
                  rounded bg-gray-800 px-3 py-2 text-xs text-white shadow
                  group-hover:block"
                >
                  {cell.question.instructions}
                  <br /><br />
                  {cell.field} | {cell.expectation} ({cell.check})
                  <br />
                  score: {cell.score} — {cell.pass ? "PASS" : "FAIL"}
                </div>
              </div>
            </td>
          {:else}
            <td class="px-4 py-2 text-gray-400">N/A</td>
          {/if}
        {/each}
      </tr>
    {/each}
    <tr>
      <td class="bg-blue-100 px-4 py-2 font-bold">
        <div class="group relative flex items-center space-x-2">🎯 Score (0–100)</div>
      </td>
      {#each executionModels as model (model)}
        {@const result = labResult.find((row) => row.execution_model === model)}
        {#if result}
          <td
            class="relative px-4 py-2 font-semibold"
            style={`background-color: ${getCellColor(result.score / 100)}`}
          >
            {result.score}
          </td>
        {:else}
          <td class="px-4 py-2 text-gray-400">N/A</td>
        {/if}
      {/each}
    </tr>
  </tbody>
</table>

<style>
  :global(.shiki.github-light) {
    white-space: pre-wrap;
    word-break: break-word;
    overflow-wrap: break-word;
    margin-bottom: 0;
  }
  .field {
    font-size: 0.95em;
  }
  .expectation {
    font-weight: 400;
    font-size: 0.8em;
    color: #555;
  }
</style>
