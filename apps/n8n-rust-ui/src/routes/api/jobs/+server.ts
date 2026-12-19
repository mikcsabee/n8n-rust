import { json, type RequestHandler } from '@sveltejs/kit';
import { body, requireOrigin } from '$lib/server/files';
import { submit } from '$lib/server/jobs';

export const POST:RequestHandler = async event => {
  requireOrigin(event);
  return json(await submit(event.locals.session,await body(event)),{status:202});
};