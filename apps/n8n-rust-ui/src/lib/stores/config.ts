import { writable, derived } from "svelte/store";
import type { FlowConfig } from "$lib/types/flows";

interface ConfigStore {
  loading: boolean;
  error: string | null;
  data: FlowConfig | null;
}

function createConfigStore() {
  const { subscribe, set, update } = writable<ConfigStore>({
    loading: false,
    error: null,
    data: null
  });

  async function load() {
    update((state) => ({ ...state, loading: true, error: null }));

    try {
      const response = await fetch("/api/config");
      if (!response.ok) {
        throw new Error(`Failed to load config: ${response.statusText}`);
      }

      const data = await response.json();
      update((state) => ({ ...state, loading: false, data }));
    } catch (error) {
      const errorMessage = error instanceof Error ? error.message : "Unknown error";
      update((state) => ({ ...state, loading: false, error: errorMessage }));
    }
  }

  return {
    subscribe,
    load,
    reset: () => set({ loading: false, error: null, data: null })
  };
}

export const configStore = createConfigStore();

// Derived store for easy access to config data
export const config = derived(configStore, ($configStore) => $configStore.data);

// Derived store for items
export const configItems = derived(config, ($config) => $config?.items ?? []);

// Helper to get item by slug
export const getItemBySlug = (slug: string) =>
  derived(configItems, ($items) => $items.find((item) => item.slug === slug));
