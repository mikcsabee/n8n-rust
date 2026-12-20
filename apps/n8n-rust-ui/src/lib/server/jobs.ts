import { randomUUID } from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { resolve } from 'node:path';
import { error } from '@sveltejs/kit';
import { actionLabels, type Action, type Job } from '$lib/types/workbench';
import { activeProject, findFlow, invocation, object, redact } from './project';

const jobs = new Map<string, { owner: string; created: number; job: Job }>();
const lifetime = 60 * 60 * 1000;
const phaseNames = ['download', 'compile', 'recording', 'build', 'replay', 'execution'] as const;
const selectedPhases: Record<Action, string[]> = {
  compiled:['build','execution'], hosted:['execution'], compare:['build','execution'],
  replay:['build','replay'], lab:['build','execution'], perf:['build','execution'],
  compile:['compile','recording'], sync:['download','compile','recording','build','replay'],
};
declare global {
  var n8nRustJobEvent: ((session: string, job: Job) => void) | undefined;
}

function prune() {
  const cutoff = Date.now() - lifetime;
  for (const [id, entry] of jobs) if (entry.created < cutoff && entry.job.status === 'finished') jobs.delete(id);
}

export function jobFor(owner: string, id: string): Job {
  prune();
  const entry = jobs.get(id);
  if (!entry || entry.owner !== owner) error(404, 'Unknown job');
  return entry.job;
}

export async function submit(owner: string, payload: unknown): Promise<Job> {
  const body = object(payload);
  if (!body || Object.keys(body).some(key => !['action','flow','input','trace','hosted','confirmLive'].includes(key))
    || typeof body.action !== 'string' || !Object.hasOwn(actionLabels,body.action) || typeof body.flow !== 'string'
    || (body.hosted !== undefined && (typeof body.hosted !== 'boolean' || (body.action !== 'lab' && body.action !== 'perf')))
    || (body.trace !== undefined && typeof body.trace !== 'boolean')
    || (body.confirmLive !== undefined && typeof body.confirmLive !== 'boolean')) error(400, 'Invalid job request');
  const action = body.action as Action;
  const project = await activeProject();
  const flow = findFlow(project,body.flow);
  const capability = flow.actions[body.hosted ? "hosted" : action];
  if (!capability.enabled) error(409,capability.reason ?? 'Action unavailable');
  const live = body.hosted === true || action === 'hosted' || action === 'compare' || action === 'sync';
  if (live && body.confirmLive !== true) error(400,'Confirm the hosted action before starting it');

  const source = object(body.input);
  const flowArg = `--flow=${flow.slug}`;
  let args:string[];
  let stdin:string | undefined;
  if (action === 'compile' || action === 'sync') {
    if (body.input !== undefined) error(400,'This action takes no input source');
    args = action === 'compile' ? ['compile','--strict'] : ['sync','--verify'];
  } else {
    if (!source || Object.keys(source).length !== 2) error(400,'Select exactly one input source');
    let inputArg:string[];
    if (source.kind === 'json' && object(source.value)) {
      stdin = JSON.stringify(source.value);
      inputArg = ['--input','-'];
    } else if (source.kind === 'scenario' && typeof source.id === 'string' && flow.scenarios.includes(source.id)) {
      inputArg = [`--scenario=${source.id}`];
    } else if (source.kind === 'test' && typeof source.title === 'string' && source.title.length > 0 && source.title.length <= 512 && flow.lab) {
      inputArg = [`--test=${source.title}`];
    } else {
      error(400,'Invalid input source for this flow');
    }

    switch(action) {
      case 'compiled':
      case 'hosted':
        args = ['run',`--engine=${action === 'compiled' ? 'rust' : 'n8n'}`,flowArg,...inputArg];
        break;
      case 'compare':
        args = ['compare',flowArg,...inputArg];
        break;
      case 'replay':
        if (source.kind !== 'scenario') error(400,'Replay requires a recorded scenario');
        args = ['replay',flowArg,...inputArg];
        break;
      case 'lab':
        if (source.kind !== 'test') error(400,'Lab execution requires a lab test');
        args = ['lab','run',flowArg,...inputArg];
        break;
      case 'perf':
        args = ['perf',flowArg,...inputArg];
        break;
    }
    if (body.hosted) args.push('--engine=n8n');
    if (body.trace && (action === 'compiled' || action === 'hosted' || action === 'compare' || action === 'replay')) args.push('--trace');
  }

  prune();
  const running = [...jobs.values()].filter(entry => entry.job.status === 'running');
  if (running.length >= 16 || running.filter(entry => entry.owner === owner).length >= 4) error(429,'Too many jobs are running');
  if (jobs.size >= 256) {
    const oldestFinished = [...jobs].find(([,entry]) => entry.job.status === 'finished');
    if (oldestFinished) jobs.delete(oldestFinished[0]);
  }
  const id = randomUUID();
  const stages = body.hosted ? ['execution'] : selectedPhases[action];
  const phases = Object.fromEntries(phaseNames.map(phase => [phase, stages.includes(phase) ? 'pending' : 'skipped']));
  phases[stages[0]] = 'running';
  const job: Job = { id, flow:flow.slug, action, status:'running', exitCode:null, phases };
  jobs.set(id,{owner,created:Date.now(),job});
  const update = (code:number|null, value:Record<string,unknown>) => {
    if (job.status === 'finished') return;
    job.status = 'finished';
    job.exitCode = code;
    job.result = redact(value,project) as Record<string,unknown>;
    phaseResult(job);
    globalThis.n8nRustJobEvent?.(owner,job);
  };
  try {
    const worker = new Worker(process.env.N8N_RUST_WORKER ?? resolve('scripts/job.worker.mjs'), {
      workerData: invocation(project,args,stdin,action === 'sync' || (live && body.trace === true),action === 'compile' || action === 'sync'),
      env: {},
    });
    worker.once('message', data => update(typeof data.code === 'number' ? data.code : null, object(data.value) ?? {ok:false,error:'Invalid worker response'}));
    worker.once('error', () => update(null,{ok:false,error:'Worker could not run the CLI'}));
    worker.once('exit', () => update(null,{ok:false,error:'Worker exited before completing the job'}));
  } catch {
    update(null,{ok:false,error:'Cannot start the job worker'});
  }
  return job;
}

function phaseResult(job:Job) {
  const result = job.result ?? {};
  const success = result.ok === true;
  const jobOutcomes = object(result.outcomes);
  switch(job.action) {
    case 'lab': {
      const runs = Array.isArray(result.results)
        ? result.results.map(entry => object(object(entry)?.run)).filter(run => run !== undefined)
        : [];
      if (job.phases.build !== 'skipped') {
        job.phases.build = runs.some(run => object(object(run.outcomes)?.rust)?.buildMs !== undefined)
          ? 'complete' : 'unavailable';
      }
      job.phases.execution = runs.length > 0 && runs.every(run => run.ok === true) ? 'complete' : 'failed';
      break;
    }
    case 'sync': {
      job.phases.download = result.downloadComplete === true || result.compile !== undefined || success ? 'complete' : 'failed';
      job.phases.compile = result.compile === undefined ? 'skipped' : object(result.compile)?.ok === true ? 'complete' : 'failed';
      job.phases.recording = job.phases.compile === 'complete' ? 'complete' : 'skipped';
      job.phases.build = result.build ? (object(result.build)?.ok === true ? 'complete' : 'failed') : 'skipped';
      job.phases.replay = Array.isArray(result.replay) && result.replay.length ? (success ? 'complete' : 'failed') : 'skipped';
      break;
    }
    case 'compile':
      job.phases.compile = success ? 'complete' : 'failed';
      job.phases.recording = typeof result.caseCount === 'number' && result.caseCount > 0 ? (success ? 'complete' : 'failed') : 'skipped';
      break;
    case 'replay':
      job.phases.build = result.build ? 'complete' : 'failed';
      job.phases.replay = result.build && success ? 'complete' : result.build ? 'failed' : 'skipped';
      break;
    default:
      if (job.phases.build !== 'skipped') job.phases.build = object(jobOutcomes?.rust)?.buildMs !== undefined || success ? 'complete' : 'unavailable';
      job.phases.execution = success || result.status === 'difference' ? 'complete' : 'failed';
  }
}
