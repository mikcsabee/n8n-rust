<script lang="ts">
  import { page } from '$app/state';
  import ProjectEditor from '$lib/components/ProjectEditor.svelte';
</script>
{#key page.params.slug}
  <ProjectEditor slug={page.params.slug ?? ''} kind="prompt" />
{/key}
