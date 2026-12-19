import { writable } from "svelte/store";

export interface ToastMessage {
  id: number;
  message: string;
  type?: "info" | "warning" | "success" | "error";
  actions?: {
    label: string;
    handler: () => void;
  }[];
}

// Options for showing a toast, including the new duration property
interface ShowToastOptions extends Omit<ToastMessage, "id"> {
  /**
   * Duration in milliseconds after which the toast automatically dismisses.
   * - Default: 5000 (5 seconds).
   * - Set to `null` or `0` to make the toast persistent (no auto-dismiss).
   */
  duration?: number | null;
}

export const toasts = writable<ToastMessage[]>([]);

const DEFAULT_TOAST_DURATION = 5000; // 5 seconds
let nextId = 0;

export function showToast(options: ShowToastOptions) {
  const id = nextId++;
  const { duration: inputDuration, ...toastProps } = options;

  // Determine the actual duration for auto-dismissal
  // Default to DEFAULT_TOAST_DURATION if inputDuration is undefined
  let autoDismissDuration: number | null = DEFAULT_TOAST_DURATION;
  if (inputDuration !== undefined) {
    autoDismissDuration = inputDuration;
  }

  // Add the toast to the Svelte store
  // The toastProps (message, type, actions) are stored, not the duration itself
  toasts.update((currentToasts) => [...currentToasts, { id, ...toastProps }]);

  // Function to remove this specific toast from the store
  const dismiss = () => {
    toasts.update((currentToasts) => currentToasts.filter((t) => t.id !== id));
  };

  let timeoutId: ReturnType<typeof setTimeout> | undefined;

  // If autoDismissDuration is a positive number, set a timeout to dismiss the toast
  if (autoDismissDuration && autoDismissDuration > 0) {
    timeoutId = setTimeout(dismiss, autoDismissDuration);
  }

  // Return a function that allows manual dismissal
  // This manual dismiss also clears any pending auto-dismiss timeout
  return () => {
    if (timeoutId) {
      clearTimeout(timeoutId);
    }
    dismiss();
  };
}
