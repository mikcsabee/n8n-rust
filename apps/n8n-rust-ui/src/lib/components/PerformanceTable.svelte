<script lang="ts">
  import { Cpu, Hourglass } from "lucide-svelte";
  import type { PerformanceResult } from "$lib/types/flows";
  import { config } from "$lib/stores/config";

  let {
    performanceResult
  }: {
    performanceResult: PerformanceResult;
  } = $props();
</script>

<table class="w-full table-auto text-left">
  <thead>
    <tr>
      <th class="bg-blue-500 px-4 py-2 text-white">
        <div class="group relative flex items-center space-x-2">
          <Cpu />&nbsp;Model
        </div>
      </th>
      <th class="bg-blue-500 px-4 py-2 text-white">
        <div class="group relative flex items-center space-x-2">
          <Hourglass />&nbsp;Execution time (miliseconds)
        </div>
      </th>
    </tr>
  </thead>
  <tbody>
    {#each $config?.supportedModels ?? [] as model (model)}
      <tr>
        <td class="relative px-4 py-2">
          <div class="group relative flex items-center space-x-2">
            <span>{model}</span>
          </div>
        </td>
        <td class="relative px-4 py-2">
          <div class="group relative flex items-center space-x-2">
            <span>{performanceResult[model]}</span>
          </div>
        </td>
      </tr>
    {/each}
  </tbody>
</table>
