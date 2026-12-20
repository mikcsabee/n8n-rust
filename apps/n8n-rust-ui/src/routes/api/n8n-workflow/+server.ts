import { error, isHttpError, json, type RequestHandler } from '@sveltejs/kit';
import { readFile, stat } from 'node:fs/promises';
import { activeProject, findFlow, inside, object, redact } from '$lib/server/project';


export const GET:RequestHandler = async ({url}) => {
  const project=await activeProject();
  const flow=findFlow(project,url.searchParams.get('flow'));
  try {
    const path=await inside(project.description.project_root,project.description.workflows,flow.slug+'.n8n.json');
    if ((await stat(path)).size > 8 * 1024 * 1024) error(413,'Workflow exceeded 8 MiB');
    const workflow=object(JSON.parse(await readFile(path,'utf8')));
    if (!workflow || !Array.isArray(workflow.nodes)) error(404,'Workflow unavailable');
    const nodes=workflow.nodes.flatMap(value=>{
      const node=object(value);
      return node && typeof node.name==='string' && typeof node.type==='string' && typeof node.typeVersion==='number'
        ? [{name:node.name,type:node.type,version:node.typeVersion}] : [];
    });
    return json(redact({flow:flow.slug,label:flow.label,nodes},project));
  } catch (failure) {
    if (isHttpError(failure)) throw failure;
    error(404,'Workflow unavailable');
  }
};
