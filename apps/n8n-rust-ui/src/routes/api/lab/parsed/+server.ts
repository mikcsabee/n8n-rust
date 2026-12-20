import { error, json, type RequestHandler } from '@sveltejs/kit';
import { command } from '../../../../../scripts/command.mjs';
import { activeProject, findFlow, invocation, object, redact } from '$lib/server/project';


export const GET:RequestHandler = async ({url}) => {
  const project = await activeProject();
  const flow = findFlow(project,url.searchParams.get('flow'));
  if (!flow.lab) error(404,'Flow has no lab');
  const reply = await command(invocation(project,['lab','parse',`--flow=${flow.slug}`],undefined,false,false,15000))
    .catch(() => error(503,'Could not start the lab parser')) as {code:number; value:Record<string,unknown>};
  if (reply.code !== 0 || !Array.isArray(reply.value.tests)) {
    const message = redact(reply.value.error, project);
    error(422, typeof message === 'string' ? message : 'The lab could not be parsed');
  }
  const tests = reply.value.tests.flatMap(item => {
    const test=object(item);
    return test && typeof test.title==='string' && object(test.inputs)
      ? [{title:test.title,inputs:test.inputs,valid:test.valid===true}]
      : [];
  });
  return json(redact({flow:flow.slug,tests,sections:reply.value.sections ?? []},project));
};