<script lang="ts">
  import '../app.css';
  import 'spinkit/spinkit.min.css';
  import ToastList from '$lib/components/ToastList.svelte';
  import { toasts } from '$lib/stores/toast';
  let { children } = $props();
</script>

{@render children()}
<ToastList toasts={$toasts} />
