import { error } from '@sveltejs/kit';
import { lstat, readFile, realpath, stat } from 'node:fs/promises';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { parse } from 'smol-toml';
import { command } from '../../../scripts/command.mjs';
import { projectFile } from '../../../scripts/location.mjs';
import type { Action, Capability, Catalog } from '$lib/types/workbench';

type Dict = Record<string, unknown>;
type DescribedFlow = { slug: string; label: string; compile: boolean; lab: boolean; conformance: boolean; sync: boolean; webhook: boolean };
type Description = {
  schema: 1; protocol: 1; project_root: string; workflows: string; prompts: string; labs: string; output: string;
  flows: DescribedFlow[]; actions: string[];
};
export type ActiveProject = {
  file: string; exe: string; description: Description;
  hosted: { host: string; apiKey: string }; public: Catalog;
  privateIds: string[];
  providerKey: string;
};

let launchFile: Promise<string> | undefined;
const slugPattern = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;
const casePattern = slugPattern;
const environment = [
  'PATH', 'SystemRoot', 'WINDIR', 'USERPROFILE', 'HOME', 'CARGO_HOME', 'RUSTUP_HOME',
  'TEMP', 'TMP', 'TMPDIR', 'PATHEXT', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS',
  // Visual Studio installer discovery uses ProgramData.
  'ProgramData', 'ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432', 'LOCALAPPDATA', 'APPDATA',
  'LIB', 'LIBPATH', 'INCLUDE', 'VCINSTALLDIR', 'VCToolsInstallDir', 'WindowsSdkDir', 'WindowsSDKVersion',
];
export const object = (value: unknown): Dict | undefined =>
  value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Dict : undefined;

function limitedEnv(management: boolean, recorder: boolean): NodeJS.ProcessEnv {
  const values: NodeJS.ProcessEnv = {};
  for (const key of environment) if (process.env[key] !== undefined) values[key] = process.env[key];
  if (management && process.env.N8N_API_KEY) values.N8N_API_KEY = process.env.N8N_API_KEY;
  if (recorder && process.env.N8N_RUST_RECORDER) values.N8N_RUST_RECORDER = resolve(process.env.N8N_RUST_RECORDER);
  return values;
}

export function invocation(
  project: Pick<ActiveProject, 'file' | 'exe'>,
  args: string[], stdin?: string, management = false, recorder = false, timeout = 300_000,
) {
  const env = limitedEnv(management, recorder);
  if ((args[0] === 'lab' && args[1] === 'run' || args[0] === 'perf') && process.env.OPENROUTER_API_KEY) {
    env.OPENROUTER_API_KEY = process.env.OPENROUTER_API_KEY;
  }
  return {
    exe: project.exe, args: ['--project', project.file, '--json', ...args], cwd: dirname(project.file),
    stdin, env, timeout,
  };
}

function validDescription(value: Dict): value is Description & Dict {
  return value.schema === 1 && value.protocol === 1
    && ['project_root', 'workflows', 'prompts', 'labs', 'output'].every(key => typeof value[key] === 'string' && isAbsolute(value[key] as string))
    && Array.isArray(value.actions) && value.actions.every(action => typeof action === 'string')
    && Array.isArray(value.flows) && value.flows.every(flow => {
      const row = object(flow);
      return row && typeof row.slug === 'string' && slugPattern.test(row.slug) && typeof row.label === 'string'
        && ['compile','lab','conformance','sync','webhook'].every(name => typeof row[name] === 'boolean');
    });
}

const enabled = (condition: boolean, reason: string): Capability => condition ? { enabled: true } : { enabled: false, reason };

export async function activeProject(): Promise<ActiveProject> {
  const file = await (launchFile ??= projectFile(process.env.N8N_RUST_PROJECT))
    .catch(() => error(503, 'Select an n8n-rust project at launch'));
  const exe = process.env.N8N_RUST_BIN ?? 'n8n-rust';
  const text = await readFile(file, 'utf8').catch(() => error(503, 'Cannot read the selected project'));
  let config: Dict;
  try { config = parse(text); }
  catch { error(422, 'Invalid project TOML'); }
  if (config.schema !== 1) error(422, 'Expected project schema 1');
  const reply = await command(invocation({ file, exe }, ['project', 'describe'], undefined, false, false, 15_000))
    .catch(() => error(503, 'Cannot read project metadata from the CLI')) as { code: number; value: Dict };
  if (reply.code !== 0 || !validDescription(reply.value)) error(422, 'Project or CLI protocol is incompatible');
  if (text !== await readFile(file, 'utf8').catch(() => '')) error(409, 'Project changed while loading. Reload and retry.');
  const description = reply.value;
  const n8n = object(config.n8n);
  const apiKey = process.env.N8N_API_KEY?.trim() || (typeof n8n?.api_key === 'string' ? n8n.api_key : '');
  const labExecution = object(config.lab_execution);
  const providerKey = process.env.OPENROUTER_API_KEY?.trim()
    || (typeof labExecution?.openrouter_api_key === 'string' ? labExecution.openrouter_api_key.trim() : '');
  const host = typeof n8n?.host === 'string' ? n8n.host : '';
  let pairs: string[] = [];
  let compiledFiles: Dict | undefined;
  try {
    const path = await inside(description.project_root, description.output, 'manifest.json');
    if ((await stat(path)).size <= 8 * 1024 * 1024) {
      const manifest = object(JSON.parse(await readFile(path, 'utf8')));
      if (manifest?.schema === 1) {
        pairs = Object.keys(object(manifest.pairs) ?? {});
        compiledFiles = object(manifest.files);
      }
    }
  } catch { /* Compile is available when the generation is absent. */ }

  const rawFlows = Array.isArray(config.flows) ? config.flows : [];
  const allowed = new Set(description.actions);
  const flows = description.flows.map(flow => {
    const row = rawFlows.map(object).find(row => row?.slug === flow.slug);
    const scenarios = pairs.flatMap(pair => {
      const [slug, id, extra] = pair.split('/');
      return slug === flow.slug && casePattern.test(id ?? '') && extra === undefined ? [id] : [];
    }).sort();
    const hasGeneration = !!compiledFiles?.['mod.rs'] && !!compiledFiles?.['contracts.json'];
    const compiled = flow.compile && hasGeneration && allowed.has('run');
    const remote = flow.webhook && !!host && typeof row?.webhook_response === 'string'
      && (hasGeneration || typeof row?.input_contract === 'string') && allowed.has('run');
    const rustReason = flow.compile ? 'Compile the project first' : 'Flow is excluded from compilation';
    const hostedReason = 'Configure a host, webhook, response shape and input contract';
    const actions: Record<Action, Capability> = {
      compiled: enabled(compiled, rustReason), hosted: enabled(remote, hostedReason),
      replay: enabled(compiled && allowed.has('replay') && flow.conformance && scenarios.length > 0, 'No compiled recording is available'),
      compare: enabled(compiled && remote && allowed.has('compare'), 'Requires compiled and hosted execution'),
      lab: enabled(compiled && flow.lab, 'Requires a compiled flow with a lab'),
      perf: enabled(compiled, rustReason),
      compile: enabled(allowed.has('compile'), 'CLI compilation unavailable'),
      sync: enabled(description.flows.some(row => row.sync) && !!host && !!apiKey && allowed.has('sync'), 'Configure management access and sync mappings'),
    };
    return { slug:flow.slug, label:flow.label, lab:flow.lab, scenarios, actions };
  });
  const privateIds = rawFlows.flatMap(value => {
    const row = object(value);
    return [row?.webhook, row?.sync_id].filter((id): id is string => typeof id === 'string');
  });
  return { file, exe, description, hosted: {host, apiKey}, privateIds, providerKey, public: { schema:1, protocol:1, flows } };
}

export function findFlow(project: ActiveProject, slug: string | null) {
  const flow = project.public.flows.find(flow => flow.slug === slug);
  if (!flow) error(404, 'Unknown project flow');
  return flow;
}

const within = (base: string, file: string) => {
  const rel = relative(base, file);
  return rel === '' || (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep));
};

/** Resolve a catalog-owned file and recheck all existing path ancestry. */
export async function inside(root: string, base: string, name: string, create = false) {
  if (!name || name.includes('/') || name.includes('\\') || name.includes(':') || ['.', '..'].includes(name)) throw new Error('Invalid project file');
  const parent = await realpath(base);
  if (!within(await realpath(root), parent)) throw new Error('Path escaped the project');
  const path = join(parent, name);
  try {
    if (!(await lstat(path)).isFile()) throw new Error('Expected a regular project file');
    const actual = await realpath(path);
    if (!within(parent, actual) || relative(path, actual) !== '') throw new Error('Linked project file');
    return actual;
  } catch (failure) {
    if (create && (failure as NodeJS.ErrnoException).code === 'ENOENT') return path;
    throw failure;
  }
}

export function redact(value: unknown, project: ActiveProject): unknown {
  const paths = [project.file, project.description.project_root, project.exe].filter(isAbsolute);
  const privateValues = [...paths, ...paths.map(value => value.replaceAll('\\', '/')), project.hosted.apiKey, project.hosted.host, project.providerKey, ...project.privateIds]
    .filter(Boolean).sort((a,b) => b.length-a.length);
  const privateKeys = new Set(['apikey','xn8napikey','n8napikey','authorization','credentials','configpath','localpath','responsequeue','responses','webhook','projectroot']);
  function visit(item: unknown, context: string[], depth: number): unknown {
    if (depth > 40) return '[nested value omitted]';
    if (typeof item === 'string') {
      let text = item.slice(0, 16384);
      if (!context.includes('differences') || context.at(-1) !== 'path') {
        text = text.replace(/(?:file:\/\/\/|(?:\\\\\?\\)?[A-Za-z]:[\\/]|\\\\)[^\r\n"',;]+/g, '[local path]');
        text = text.replace(/(?:^|\s)\/(?:[^\s/"']+\/)+[^\s"']*/g, match => match.startsWith(' ') ? ' [local path]' : '[local path]');
      }
      for (const secret of privateValues) text = text.replaceAll(secret, '[redacted]');
      return text;
    }
    if (Array.isArray(item)) return item.slice(0,1024).map(value => visit(value,context,depth+1));
    const map = object(item);
    if (!map) return item;
    return Object.fromEntries(Object.entries(map).slice(0,1024)
      .filter(([key]) => !privateKeys.has(key.toLowerCase().replace(/[-_]/g,'')))
      .map(([key,value]) => [key,visit(value,[...context,key],depth+1)]));
  }
  return visit(value,[],0);
}
