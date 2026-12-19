<script lang="ts">
  import { page } from '$app/state';
  import TextEditor from '$lib/components/TextEditor.svelte';
</script>
<TextEditor slug={page.params.slug ?? ''} kind="prompt" />