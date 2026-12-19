<script lang="ts">
  let { slug, kind }:{slug:string;kind:'lab'|'prompt'}=$props();
  let text=$state('');
  let loaded=$state(false);
  let saving=$state(false);
  let notice=$state('');
  let failed=$state(false);
  let tests=$state<{title:string;valid:boolean}[]>([]);
  const path=$derived(`/api/${kind}?flow=${encodeURIComponent(slug)}`);

  async function load(signal?:AbortSignal) {
    loaded=false;
    notice='';
    tests=[];
    try {
      const response=await fetch(path,{signal});
      if (!response.ok) throw new Error('Project text could not be loaded');
      const result=await response.json();
      if (signal?.aborted) return;
      text=result.text;
      loaded=true;
      if (kind==='lab') await parseLab(signal);
    } catch (error) {
      if (!signal?.aborted) {failed=true;notice=error instanceof Error ? error.message : 'Project file unavailable';}
    }
  }

  async function parseLab(signal?:AbortSignal) {
    const response=await fetch(`/api/lab/parsed?flow=${encodeURIComponent(slug)}`,{signal});
    if (response.ok && !signal?.aborted) tests=(await response.json()).tests;
    else if (!signal?.aborted) {failed=true;notice='The saved lab could not be parsed';}
  }

  $effect(() => {
    if (!slug) return;
    const controller=new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  });

  async function save(event:SubmitEvent) {
    event.preventDefault();
    saving=true;
    failed=false;
    notice='';
    try {
      const response=await fetch(path,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({text})});
      if (!response.ok) throw new Error('Project text could not be saved');
      notice=kind==='prompt' ? 'Saved. Compile to refresh embedded prompts.' : 'Lab saved.';
      if (kind==='lab') await parseLab();
    } catch (error) {failed=true;notice=error instanceof Error ? error.message : 'Save failed';}
    finally {saving=false;}
  }
</script>

<main class="shell">
  <section class="card editor">
    <div class="heading"><h1>{kind === 'lab' ? 'Lab' : 'Prompt'} · {slug}</h1><a href={`/?flow=${encodeURIComponent(slug)}`}>Back to workbench</a></div>
    {#if notice}<p class="notice" class:error={failed} role="status">{notice}</p>{/if}
    {#if loaded}
      <form onsubmit={save}>
        <label for="editor-text">Markdown</label>
        <textarea id="editor-text" rows="18" bind:value={text} spellcheck="false"></textarea>
        <button class="primary" type="submit" disabled={saving}>{saving ? 'Saving…' : 'Save'}</button>
      </form>
    {/if}
    {#if tests.length}
      <h2>Parsed tests</h2>
      <ul>{#each tests as test}<li>{test.title}{test.valid ? '' : ' · No expectation'}</li>{/each}</ul>
    {/if}
  </section>
</main>
