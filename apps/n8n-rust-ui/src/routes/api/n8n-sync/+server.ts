import { error, json, type RequestHandler } from '@sveltejs/kit';
import { body, requireOrigin } from '$lib/server/files';
import { submit } from '$lib/server/jobs';
import { object } from '$lib/server/project';

export const POST:RequestHandler = async event => {
  requireOrigin(event);
  const input = object(await body(event));
  if (!input || Object.keys(input).some(key => !['flow','confirmLive'].includes(key))) error(400,'Invalid sync request');
  return json(await submit(event.locals.session,{...input,action:'sync'}),{status:202});
};
