<script lang="ts">
  import { Workflow, RefreshCcw } from "lucide-svelte";
  import { page } from "$app/state";
  import { configStore, configItems } from "../stores/config";
  import { n8nHostAllowed } from "../stores/n8n";
  import { syncFlows } from "$lib/project-client";
  import { onMount } from "svelte";
  import { resolve } from "$app/paths";

  onMount(() => {
    configStore.load();
  });

  function getAriaClass(path: string): "page" | undefined {
    return page.params.slug === path ? "page" : undefined;
  }

  async function sync(): Promise<void> {
    const flow = $configItems.find(item => item.actions.sync.enabled);
    if (flow) await syncFlows(flow.slug);
  }

</script>

<header class="w-full bg-white shadow">
  <nav class="mx-auto flex w-full max-w-7xl items-center px-4 py-4 pr-32 sm:px-6 lg:px-8">
    <!-- Left: Logo -->
    <div class="flex flex-1 justify-start">
      <a href={resolve("/workbench")} class="p-1.5">
        <span class="sr-only">Workbench</span>
        <Workflow />
      </a>
    </div>

    <div class="justify-center gap-x-12 lg:flex">
      {#each $configItems as item (item.slug)}
        <a
          href={resolve(`/${item.slug}/prompts`)}
          class="text-sm font-semibold text-gray-900"
          aria-current={getAriaClass(item.slug)}>{item.label}</a
        >
      {/each}
    </div>

    <!-- Right: n8n Icon -->
    <div class="flex flex-1 justify-end items-center gap-3">
      <img
        src="/n8n.svg"
        alt="n8n"
        class="h-8 w-auto transition-all"
        class:grayscale={!$n8nHostAllowed}
        class:opacity-50={!$n8nHostAllowed}
      />
      <label class="relative inline-flex items-center cursor-pointer">
        <input aria-label="Use n8n for lab runs" type="checkbox" bind:checked={$n8nHostAllowed} class="sr-only peer" />
        <div
          class="w-11 h-6 bg-gray-200 peer-focus:outline-none peer-focus:ring-4 peer-focus:ring-blue-300 rounded-full peer peer-checked:after:translate-x-full rtl:peer-checked:after:-translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:start-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-5 after:w-5 after:transition-all peer-checked:bg-blue-600"
        ></div>
      </label>

      {#if $n8nHostAllowed}
        <div class="spacer"></div>
      {:else}
        <div></div>
      {/if}
    </div>

    <!-- sync button -->
    {#if $n8nHostAllowed && $configItems.some(flow => flow.actions.sync.enabled)}
      <button
        type="button"
        class="px-3 py-1.5 text-sm font-semibold text-blue-900 cursor-pointer sync-button"
        title="Sync and rebuild workflows from n8n" on:click={sync}
      >
        <RefreshCcw />
      </button>
    {/if}
  </nav>
</header>

<style>
  a[aria-current="page"] {
    color: var(--color-theme-1);
  }
  .sync-button {
    position: absolute;
    right: 1rem;
  }
  .spacer {
    width: 50px;
  }
  @media (min-width: 1400px) {
    .spacer {
      width: 0;
    }
  }
</style>
