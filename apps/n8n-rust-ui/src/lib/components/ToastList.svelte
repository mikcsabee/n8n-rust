<script lang="ts">
  import type { ToastMessage } from "$lib/stores/toast";
  import { fade, fly } from "svelte/transition";

  export let toasts: ToastMessage[] = [];
</script>

<div class="toast-container fixed right-4 bottom-4 z-50 space-y-2">
  {#each toasts as toast (toast.id)}
    <div
      class="w-sm rounded-md border bg-white p-4 text-sm shadow-lg type-{toast.type}"
      in:fly={{ y: 10, duration: 200 }}
      out:fade={{ duration: 150 }}
    >
      <p class="whitespace-pre-line">{toast.message}</p>
      {#if toast.actions}
        <div class="flex justify-end gap-2">
          {#each toast.actions as action (action.label)}
            <button
              class="cursor-pointer text-sm font-medium text-blue-600 hover:text-blue-800"
              on:click={action.handler}
            >
              {action.label}
            </button>
          {/each}
        </div>
      {/if}
    </div>
  {/each}
</div>

<style>
  :global(.type-success) {
    background-color: #b6e0cd;
  }
  :global(.type-error) {
    background-color: #e69199;
  }
</style>
