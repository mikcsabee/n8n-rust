<script lang="ts">
  import { Cpu, Eye, Info, TestTube } from "lucide-svelte";
  import type { LabJobRow, LabTest } from "$lib/types/flows";

  let { rows, labTest }: { rows: LabJobRow[]; labTest: LabTest } = $props();
  const expectations = $derived(labTest.expectations ?? []);
  let showCodes = $state(false);

  const outputs = $derived(rows.map(row => {
    const outcome = row.run.outcomes?.rust ?? row.run.outcomes?.n8n;
    return `${JSON.stringify(row.model ?? "Workflow")} = ${JSON.stringify(outcome?.output, null, 2) ?? "undefined"}`;
  }).join("\n"));

  function score(check: LabJobRow["checks"][number] | undefined) {
    if (check?.status !== "pass" && check?.status !== "fail") return undefined;
    return check.score ?? Number(check.status === "pass");
  }

  function total(row: LabJobRow) {
    if (!expectations.length) return undefined;
    const scores = expectations.map((expectation, index) =>
      score(row.checks[index]?.field === expectation.field ? row.checks[index] : undefined)
    );
    if (scores.some(value => value === undefined)) return undefined;
    return Math.round(scores.reduce<number>((sum, value) => sum + (value ?? 0), 0) * 100 / scores.length);
  }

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

<div class="score-table">
  {#if showCodes}
    <pre class="workflow-output">{outputs}</pre>
  {/if}
  <table class="w-full table-auto text-left">
    <caption class="sr-only">Results for {labTest.title}</caption>
    <thead>
      <tr>
      <th class="px-3">
          <button class="cursor-pointer px-3" onclick={() => (showCodes = !showCodes)}
            aria-label="Toggle workflow output" aria-expanded={showCodes}>
            <Eye size={22} />
          </button>
        </th>
        {#each rows as row}
          <th scope="col" class="bg-blue-500 px-4 py-2 text-white">
            <div class="flex items-center gap-2 whitespace-nowrap">
              <Cpu size={22} />
              {row.model ?? "Workflow"}
            </div>
          </th>
        {/each}
      </tr>
    </thead>
    <tbody>
      {#each expectations as expectation, index}
        <tr>
          <th scope="row" class="bg-blue-100 px-3 py-2 font-bold">
            <div class="flex items-center gap-2">
              <TestTube size={22} class="shrink-0" />
              <div>
                <div class="field">{expectation.field}</div>
                <div class="expectation">{expectation.expectation}</div>
              </div>
              <span title={expectation.expectation}><Info class="h-4 w-4 text-gray-400" /></span>
            </div>
          </th>
          {#each rows as row}
            {@const check = row.checks[index]?.field === expectation.field ? row.checks[index] : undefined}
            {@const value = score(check)}
            {#if value !== undefined}
              <td class="px-4 py-2" style:background-color={getCellColor(value)}>
                <div class="flex items-center gap-1">
                  <span>{Math.round(value * 100) / 100}</span>
                  <span aria-label={check?.status === "pass" ? "Pass" : "Fail"}>{check?.status === "pass" ? "\u2705" : "\u274c"}</span>
                  <span title={`${expectation.check} check. ${check?.status === "pass" ? "Pass" : "Fail"}`}>
                    <Info class="h-4 w-4 text-gray-400" />
                  </span>
                </div>
              </td>
            {:else}
              <td class="px-4 py-2 text-gray-600" title={check?.reason}>
                {check?.status === "incomplete" ? "Incomplete" : "N/A"}
              </td>
            {/if}
          {/each}
        </tr>
      {/each}
      <tr>
        <th scope="row" class="bg-blue-100 px-3 py-2 font-bold">{"\uD83C\uDFAF Score (0\u2013100)"}</th>
        {#each rows as row}
          {@const value = total(row)}
          {#if value !== undefined}
            <td class="px-4 py-2 font-semibold" style:background-color={getCellColor(value / 100)}>{value}</td>
          {:else}
            <td class="px-4 py-2 text-gray-600">N/A</td>
          {/if}
        {/each}
      </tr>
    </tbody>
  </table>
</div>

<style>
  .score-table {
    flex: none;
    overflow-x: auto;
  }
  .workflow-output {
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
