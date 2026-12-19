import { json, type RequestHandler } from '@sveltejs/kit';
import { activeProject } from '$lib/server/project';

export const GET:RequestHandler = async () => json((await activeProject()).public);
