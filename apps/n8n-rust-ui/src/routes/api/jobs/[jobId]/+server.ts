import { json, type RequestHandler } from '@sveltejs/kit';
import { jobFor } from '$lib/server/jobs';

export const GET:RequestHandler = ({locals,params}) => json(jobFor(locals.session,params.jobId!));