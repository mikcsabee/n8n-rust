<script lang="ts">
  import '../app.css';
  let { children } = $props();
</script>

<svelte:head><title>n8n-rust workbench</title></svelte:head>
{@render children()}