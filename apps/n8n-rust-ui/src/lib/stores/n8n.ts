import { writable } from "svelte/store";
import { browser } from "$app/environment";

const STORAGE_KEY = "n8nHostAllowed";

// Read initial value from localStorage if in browser
const initialValue = browser ? localStorage.getItem(STORAGE_KEY) === "true" : false;

// Create the writable store with the initial value
export const n8nHostAllowed = writable<boolean>(initialValue);

// Subscribe to changes and save to localStorage
if (browser) {
  n8nHostAllowed.subscribe((value) => {
    localStorage.setItem(STORAGE_KEY, String(value));
  });
}
