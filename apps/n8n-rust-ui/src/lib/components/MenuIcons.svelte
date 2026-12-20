<script lang="ts">
  import { CircuitBoard, LetterText, FlaskConical } from "lucide-svelte";
  import { n8nHostAllowed } from "../stores/n8n";

  export let hasLab: boolean;
  export let current: string | undefined;
  export let n8nGraphUrl: string;

  export let prompts: () => void;
  export let lab: () => void;
</script>

{#if $n8nHostAllowed}
  <a
    title="View workflow nodes" href={n8nGraphUrl}
    target="_blank"
    rel="external"
    class="cursor-pointer rounded-lg bg-blue-600 px-3 py-3 font-semibold text-white shadow transition hover:bg-blue-700"
    style="position: absolute; top: 70px; right: 125px"
  >
    <CircuitBoard />
  </a>
{/if}

<button
  title="Prompts" onclick={prompts}
  class="cursor-pointer rounded-lg bg-blue-600 px-3 py-3 font-semibold text-white shadow transition hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50"
  style="position: absolute; top: 70px; right: 75px"
  disabled={current === "prompt"}
>
  <LetterText />
</button>

<button
  title="Lab" onclick={lab}
  class="cursor-pointer rounded-lg bg-blue-600 px-3 py-3 font-semibold text-white shadow transition hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50"
  style="position: absolute; top: 70px; right: 25px"
  disabled={!hasLab || current === "lab"}
>
  <FlaskConical />
</button>
