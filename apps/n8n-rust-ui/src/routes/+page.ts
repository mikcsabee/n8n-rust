import { error, redirect } from '@sveltejs/kit';
import type { Catalog } from '$lib/types/workbench';
import type { PageLoad } from './$types';

export const load: PageLoad = async ({ url, fetch }) => {
  const response = await fetch('/api/config');
  if (!response.ok) error(response.status, (await response.json()).message);
  const catalog: Catalog = await response.json();
  const flow = catalog.flows.find(item => item.slug === url.searchParams.get('flow')) ?? catalog.flows[0];
  redirect(307, flow ? '/' + flow.slug + '/prompts' : '/workbench');
};
