import { error, isHttpError, json, type RequestEvent } from '@sveltejs/kit';
import { readFile, rename, stat, unlink, writeFile } from 'node:fs/promises';
import { createHash, randomUUID } from 'node:crypto';
import { dirname, join } from 'node:path';
import { activeProject, findFlow, inside, object } from './project';

const version = (text: string) => createHash('sha256').update(text).digest('hex');
const max = 1024 * 1024;

export function requireOrigin(event: RequestEvent) {
  if (event.request.headers.get('origin') !== event.url.origin) error(403,'Request origin is not allowed');
}

export async function body(event: RequestEvent): Promise<unknown> {
  if (!event.request.headers.get('content-type')?.toLowerCase().startsWith('application/json')) error(415,'Expected JSON');
  const reader = event.request.body?.getReader();
  if (!reader) error(400,'Expected a request body');
  const chunks: Uint8Array[] = [];
  let length = 0;
  while (true) {
    const {value,done} = await reader.read();
    if (done) break;
    length += value.byteLength;
    if (length > max) { await reader.cancel(); error(413,'Request exceeded 1 MiB'); }
    chunks.push(value);
  }
  try { return JSON.parse(Buffer.concat(chunks).toString('utf8')); }
  catch { error(400,'Invalid JSON'); }
}

async function editorFile(event: RequestEvent, kind: 'prompt' | 'lab') {
  const project = await activeProject();
  const flow = findFlow(project,event.url.searchParams.get('flow'));
  if (kind === 'lab' && !flow.lab) error(404,'Flow has no lab');
  const base = kind === 'prompt' ? project.description.prompts : project.description.labs;
  const root = project.description.project_root;
  return { root, base, name: flow.slug+'.md' };
}

export async function readEditor(event: RequestEvent, kind: 'prompt' | 'lab') {
  const {root,base,name}=await editorFile(event,kind);
  try {
    const path=await inside(root,base,name);
    if ((await stat(path)).size > max) error(413,'Project text exceeded 1 MiB');
    const text = await readFile(path, 'utf8');
    return json({text, version: version(text)});
  } catch (failure) {
    if (isHttpError(failure)) throw failure;
    if (kind === 'prompt' && (failure as NodeJS.ErrnoException).code === 'ENOENT') {
      await inside(root,base,name,true).catch(() => error(404,'Project text is unavailable'));
      return json({text:'', version:version('')});
    }
    error(404,'Project text is unavailable');
  }
}

export async function writeEditor(event: RequestEvent, kind: 'prompt' | 'lab') {
  requireOrigin(event);
  const {root,base,name}=await editorFile(event,kind);
  const value=object(await body(event));
  if (!value || Object.keys(value).length !== 1 || typeof value.text !== 'string') error(400,'Expected the edited text');
  const path=await inside(root,base,name,true).catch(() => error(409,'Project file cannot be edited'));
  const previous = event.request.headers.get('x-editor-version');
  if (previous) {
    const current = await readFile(path, 'utf8').catch(failure => {
      if (failure.code === 'ENOENT') return '';
      error(409, 'Cannot check the current file');
    });
    if (previous !== version(current)) {
      error(409, 'File changed on disk. Copy your edits and reload before saving.');
    }
  }
  const temp=join(dirname(path),'.workbench-'+randomUUID()+'.tmp');
  try {
    await writeFile(temp,value.text,{flag:'wx'});
    if (await inside(root,base,name,true) !== path) error(409,'Project file moved before saving');
    await rename(temp,path);
  } catch { error(409,'Could not save the selected project file'); }
  finally { await unlink(temp).catch(() => {}); }
  return json({ok:true, version:version(value.text)});
}
