<script lang="ts">
  import { Save } from 'lucide-svelte';
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { unified } from 'unified';
  import remarkParse from 'remark-parse';
  import remarkRehype from 'remark-rehype';
  import rehypeStringify from 'rehype-stringify';
  import type { LabTest } from '$lib/types/flows';
  import { request } from '$lib/project-client';
  import { showToast } from '$lib/stores/toast';
  import { n8nHostAllowed } from '$lib/stores/n8n';
  import { configItems } from '$lib/stores/config';
  import Header from './Header.svelte';
  import MenuIcons from './MenuIcons.svelte';
  import LabTestView from './LabTestView.svelte';

  let { slug, kind }: { slug: string; kind: 'lab' | 'prompt' } = $props();
  const url = $derived('/api/' + kind + '?flow=' + encodeURIComponent(slug));
  const filename = $derived(slug + '.md');
  const processor = unified().use(remarkParse).use(remarkRehype).use(rehypeStringify);
  let content = $state('');
  let saved = $state('');
  let version = $state('');
  let saving = $state(false);
  let tests = $state<LabTest[]>([]);
  let message = $state('');
  let loading = false;

  async function parse() {
    if (kind !== 'lab') return;
    tests = [];
    tests = (await request('/api/lab/parsed?flow=' + encodeURIComponent(slug))).sections ?? [];
  }

  async function refresh() {
    if (loading || saving || content !== saved) return;
    loading = true;
    try {
      const initialVersion = version;
      const file = await request(url);
      if (saving || version !== initialVersion || content !== saved || version === file.version) return;
      content = saved = file.text;
      version = file.version;
      message = '';
      await parse();
    } catch (failure) {
      message = String(failure);
    } finally {
      loading = false;
    }
  }

  onMount(() => { void refresh(); });
  async function save() {
    if (!version || saving) return;
    saving = true;
    message = '';
    try {
      const result = await request(url, { text: content }, version);
      version = result.version;
      saved = content;
      showToast({ message: 'Saved ' + filename, type: 'success' });
      await parse();
    } catch (failure) {
      message = String(failure);
    } finally {
      saving = false;
    }
  }
</script>

<svelte:window onfocus={refresh} />
<svelte:head><title>{slug} | {kind}</title></svelte:head>
<Header />
<main>
  <div class="flex w-full">
    <div class="editor flex w-1/2 flex-col p-4">
      <textarea bind:value={content} aria-label={filename} disabled={!version || saving}
        class="w-full flex-1 resize-none rounded-lg border border-gray-300 p-4 text-sm focus:ring-2 focus:ring-blue-500 focus:outline-none"
      ></textarea>
    </div>
    <div class="viewer flex w-1/2 flex-col p-4">
      {#if message}<p role="alert" class="mt-12 text-red-700">{message}</p>{/if}
      {#if kind === 'prompt'}
        <div class="markdown">{@html String(processor.processSync(content))}</div>
      {:else if content !== saved}
        <p>Save the lab to refresh tests.</p>
      {:else}
        {#key $n8nHostAllowed}
          {#each tests as labTest (labTest)}
            <LabTestView flow={slug} capability={$configItems.find(flow => flow.slug === slug)?.actions} {labTest} />
          {/each}
        {/key}
      {/if}
    </div>
  </div>
</main>
<MenuIcons n8nGraphUrl={'/api/n8n-workflow?flow=' + encodeURIComponent(slug)}
  prompts={() => goto('/' + slug + '/prompts')} lab={() => goto('/' + slug + '/lab')} current={kind} hasLab={$configItems.some(flow => flow.slug === slug && flow.lab)} />
<button onclick={save} disabled={!version || saving} title={'Save ' + filename}
  class="absolute top-[70px] left-[5px] cursor-pointer rounded-lg bg-blue-600 p-3 text-white shadow hover:bg-blue-700 disabled:opacity-50">
  <Save />
</button>

<style>
  main {
    flex: 1;
    display: flex;
    flex-direction: column;
    padding-top: 0;
    width: 100%;
    margin: 0 auto;
    box-sizing: border-box;
  }

  .editor {
    height: 90vh;
  }

  .viewer {
    height: 88vh;
    max-height: 88vh;
    overflow-y: scroll;
  }

  .editor textarea {
    padding-top: 40px;
    font-family: "IBM Plex Mono", ui-monospace, "Cascadia Code", "Courier New", monospace;
    font-size: 0.85rem;
    line-height: 1.45;
  }

  .markdown :global(h1) {
    font-size: xx-large;
  }

  .markdown :global(h2) {
    font-size: x-large;
  }

  .markdown :global(h3) {
    font-size: large;
  }

  .markdown :global(pre) {
    margin-bottom: 40px;
  }

  .markdown :global(hr) {
    margin: 2rem;
  }

  .markdown :global(blockquote) {
    background-color: rgb(249, 249, 249);
    border-left-color: rgb(204, 204, 204);
    border-left-style: solid;
    border-left-width: 10px;
    padding: 16px 10px;
  }

  .markdown :global(ol) {
    list-style-type: decimal;
    margin: 1em;
  }

  .markdown :global(ul) {
    list-style-type: disc;
    margin: 1em;
  }
</style>
