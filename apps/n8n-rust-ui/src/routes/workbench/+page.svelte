<script lang="ts">
  import { onMount } from 'svelte';
  import { io } from 'socket.io-client';
  import { actionLabels, type Action, type Catalog, type Input, type Job, type LabCase } from '$lib/types/workbench';
  import type { PageProps } from './$types';

  let { data }:PageProps = $props();
  let catalog = $state<Catalog>();
  let selected = $state('');
  let action = $state<Action>('compiled');
  let kind = $state<Input['kind']>('json');
  let input = $state('{}');
  let choice = $state('');
  let labs = $state<LabCase[]>([]);
  let trace = $state(false);
  let live = $state(false);
  let job = $state<Job>();
  let error = $state('');
  let loading = $state(false);
  let submitting = $state(false);
  let poll: ReturnType<typeof setTimeout>;
  const flow = $derived(catalog?.flows.find(item => item.slug === selected));
  const liveAction = $derived(action === 'hosted' || action === 'compare' || action === 'sync');
  const needsInput = $derived(action !== 'compile' && action !== 'sync');

  async function response<T>(url:string,options?:RequestInit):Promise<T> {
    const result = await fetch(url,options);
    if (!result.ok) {
      const problem = await result.json().catch(() => undefined);
      throw new Error(problem?.message ?? `Request failed (${result.status})`);
    }
    return result.json();
  }

  async function loadCatalog() {
    loading=true;
    error='';
    try {
      catalog = await response<Catalog>('/api/config');
      selected = catalog.flows.some(flow => flow.slug === selected) ? selected
        : catalog.flows.find(flow => flow.slug === data.flow)?.slug ?? catalog.flows[0]?.slug ?? '';
    } catch (failure) { error = String(failure instanceof Error ? failure.message : failure); }
    finally { loading=false; }
  }

  $effect(() => {
    const selectedFlow=flow;
    labs=[];
    if (!selectedFlow?.lab) return;
    const controller=new AbortController();
    response<{tests:LabCase[]}>(`/api/lab/parsed?flow=${encodeURIComponent(selectedFlow.slug)}`,{signal:controller.signal})
      .then(reply => {if (!controller.signal.aborted) labs=reply.tests;})
      .catch(() => {});
    return () => controller.abort();
  });

  function selectAction(value:Action) {
    action=value;
    live=false;
    choice='';
    kind = value === 'replay' ? 'scenario' : value === 'lab' ? 'test' : 'json';
  }

  async function check(id:string) {
    try {
      const update = await response<Job>(`/api/jobs/${encodeURIComponent(id)}`);
      if (job?.id !== id) return;
      job = update;
      if (job.status === 'running') poll=setTimeout(() => void check(id),800);
      else if (job.action==='compile' || job.action==='sync') void loadCatalog();
    } catch (failure) { error = failure instanceof Error ? failure.message : 'Polling failed'; }
  }

  async function start(event:SubmitEvent) {
    event.preventDefault();
    if (!flow?.actions[action].enabled || submitting || job?.status==='running') return;
    submitting=true;
    error='';
    try {
      let source:Input|undefined;
      if (needsInput) {
        if (kind==='json') {
          const value:unknown = JSON.parse(input);
          if (!value || Array.isArray(value) || typeof value !== 'object') throw new Error('Enter a JSON object');
          source={kind:'json',value:value as Record<string,unknown>};
        } else if (kind==='scenario' && choice) source={kind:'scenario',id:choice};
        else if (kind==='test' && choice) source={kind:'test',title:choice};
        else throw new Error('Choose an input source');
      }
      clearTimeout(poll);
      job = await response<Job>(action==='sync' ? '/api/n8n-sync' : '/api/jobs',{
        method:'POST', headers:{'content-type':'application/json'},
        body: JSON.stringify(action==='sync'
          ? {flow:flow.slug,confirmLive:live}
          : {flow:flow.slug,action,input:source,trace,confirmLive:live}),
      });
      live=false;
      void check(job.id);
    } catch (failure) { error = failure instanceof Error ? failure.message : String(failure); }
    finally { submitting=false; }
  }

  const pretty = (value:unknown):string => JSON.stringify(value,null,2) ?? '';
  const asMap = (value:unknown) => value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string,unknown> : undefined;
  const outcome = $derived(asMap(job?.result?.outcomes));
  const changes = $derived(Array.isArray(job?.result?.differences) ? job.result.differences : []);

  onMount(() => {
    void loadCatalog();
    const socket = io({ transports: ['websocket', 'polling'] });
    socket.on('job',(update:Job) => {
      if (update.id === job?.id && update.status === 'finished') {
        job=update;
        clearTimeout(poll);
        if (update.action === 'sync' || update.action === 'compile') void loadCatalog();
      }
    });
    return () => { clearTimeout(poll); socket.close(); };
  });
</script>

<svelte:head><title>{flow ? flow.label + ' | n8n-rust' : 'n8n-rust workbench'}</title></svelte:head>

<div class="workbench">
<header class="topbar">
  <div class="shell header">
    <strong>n8n-rust <span>workbench</span></strong>
    <button class="secondary" onclick={loadCatalog} disabled={loading}>{loading ? 'Loading…' : 'Reload project'}</button>
  </div>
</header>

<main class="shell">
  {#if error}<p class="notice error" role="alert">{error}</p>{/if}
  {#if flow}
    <div class="workspace">
      <aside class="card catalog">
        <h2>Workflows</h2>
        {#each catalog?.flows ?? [] as entry (entry.slug)}
          <button class:current={entry.slug===selected} aria-pressed={entry.slug===selected} onclick={() => {selected=entry.slug;choice='';live=false;}}>
            <strong>{entry.label}</strong><small>{entry.slug}</small>
          </button>
        {/each}
      </aside>

      <section class="card execution">
        <div class="heading">
          <h1>{flow.label}</h1>
          <nav aria-label="Workflow files">
            <a href={`/${flow.slug}/prompts`}>Prompt</a>
            {#if flow.lab}<a href={`/${flow.slug}/lab`}>Lab</a>{/if}
            <a href={`/api/n8n-workflow?flow=${encodeURIComponent(flow.slug)}`}>Nodes</a>
          </nav>
        </div>

        <form onsubmit={start}>
          <fieldset>
            <legend>Action</legend>
            <div class="actions">
              {#each Object.entries(actionLabels) as [id,label]}
                {@const value = id as Action}
                <button type="button" class:current={action===value} aria-pressed={action===value}
                  disabled={!flow.actions[value].enabled} title={flow.actions[value].reason}
                  onclick={() => selectAction(value)}>{label}</button>
              {/each}
            </div>
            {#if !flow.actions[action].enabled}<p class="muted">{flow.actions[action].reason}</p>{/if}
            <details class="availability">
              <summary>Action availability</summary>
              <ul>
                {#each Object.entries(actionLabels) as [id,label]}
                  {@const cap=flow.actions[id as Action]}
                  {#if !cap.enabled}<li>{label} · {cap.reason}</li>{/if}
                {/each}
              </ul>
            </details>
          </fieldset>

          {#if needsInput}
            <fieldset>
              <legend>Input</legend>
              {#if action !== 'replay' && action !== 'lab'}
                <label for="source">Input source</label>
                <select id="source" bind:value={kind} onchange={() => choice=''}>
                  <option value="json">Edit JSON</option>
                  <option value="scenario" disabled={!flow.scenarios.length}>Recorded scenario</option>
                  <option value="test" disabled={!labs.length}>Lab test</option>
                </select>
              {/if}
              {#if kind==='json'}
                <label for="input">Input JSON</label>
                <textarea id="input" rows="8" bind:value={input} spellcheck="false"></textarea>
              {:else}
                <label for="choice">{kind==='scenario' ? 'Recorded scenario' : 'Lab test'}</label>
                <select id="choice" bind:value={choice} required>
                  <option value="">Choose one</option>
                  {#each (kind==='scenario' ? flow.scenarios : labs.map(test=>test.title)) as value}
                    <option {value}>{value}</option>
                  {/each}
                </select>
              {/if}
            </fieldset>
          {/if}

          {#if ['compiled','hosted','replay','compare'].includes(action)}
            <label class="inline"><input type="checkbox" bind:checked={trace} /> Include trace</label>
          {/if}
          {#if liveAction}
            <div class="notice">
              <label class="inline"><input type="checkbox" bind:checked={live} required />
                {action==='sync' ? 'Sync with the configured n8n instance and verify the updated workflows.' : 'Send a live request to the configured n8n host. The workflow may have side effects or incur costs.'}
              </label>
            </div>
          {/if}
          <button class="primary" type="submit"
            disabled={submitting || job?.status==='running' || !flow.actions[action].enabled || liveAction && !live}>
            {job?.status==='running' ? 'Running…' : actionLabels[action]}
          </button>
        </form>
      </section>

      {#if job}
        <section class="card results" aria-live="polite">
          <div class="heading"><h2>{actionLabels[job.action]} result</h2><span class="badge">{job.result?.status ?? job.status}</span></div>
          <dl class="phases">
            {#each Object.entries(job.phases) as [name,status]}
              <div><dt>{name}</dt><dd>{status}</dd></div>
            {/each}
          </dl>
          {#if job.result?.error}<p class="notice error">{typeof job.result.error==='string' ? job.result.error : pretty(job.result.error)}</p>{/if}
          {#if outcome}
            <div class="outcomes">
              {#each Object.entries(outcome) as [engine, value]}
                {@const result = asMap(value)}
                {@const traceResult = asMap(result?.trace)}
                <article class="outcome">
                  <div class="heading"><h3>{engine === 'rust' ? 'Rust' : 'Hosted n8n'}</h3><span class="badge">{result?.status}</span></div>
                  <p class="muted">
                    {#if result?.buildMs !== undefined}Build {String(result.buildMs)} ms · {/if}
                    {#if result?.executionMs !== undefined}Execution {String(result.executionMs)} ms{/if}
                  </p>
                  <pre>{pretty(result?.output ?? result?.error ?? result?.scriptError)}</pre>
                  {#if traceResult?.available}
                    <details><summary>Inspect trace</summary><pre>{pretty(traceResult.events ?? traceResult.nodes)}</pre></details>
                  {:else}<p class="muted">{traceResult?.reason ?? 'No trace available'}</p>{/if}
                </article>
              {/each}
            </div>
          {:else if job.result}
            <details open><summary>Structured result</summary><pre>{pretty(job.result)}</pre></details>
          {/if}
          {#if Array.isArray(job.result?.warnings) && job.result.warnings.length}
            <ul class="notice">{#each job.result.warnings as warning}<li>{String(warning)}</li>{/each}</ul>
          {/if}
          {#if job.result?.firstDifferingNode}
            <h3>First differing node</h3>
            <pre>{pretty(job.result.firstDifferingNode)}</pre>
          {/if}
          {#if changes.length}
            <h3>Changed fields</h3>
            <ul class="diffs">
              {#each changes as change}
                {@const {path, ...values} = change}
                <li><code>{path || '/'}</code><pre>{pretty(values)}</pre></li>
              {/each}
            </ul>
          {/if}
          {#if Array.isArray(job.result?.ignoredFields) && job.result.ignoredFields.length}
            <p class="muted">Ignored fields {job.result.ignoredFields.join(', ')}</p>
          {/if}
        </section>
      {/if}
    </div>
  {:else if !error && !loading}
    <p class="notice">No workflows are available in the active project.</p>
  {/if}
</main>
</div>
