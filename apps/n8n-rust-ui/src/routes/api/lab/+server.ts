import type { RequestHandler } from '@sveltejs/kit';
import { readEditor, writeEditor } from '$lib/server/files';

export const GET:RequestHandler = event => readEditor(event,'lab');
export const POST:RequestHandler = event => writeEditor(event,'lab');