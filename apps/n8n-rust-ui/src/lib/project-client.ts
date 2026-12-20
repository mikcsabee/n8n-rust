import { showToast } from './stores/toast';
import type { Job, JobRequest } from './types/workbench';

export async function request(url: string, data?: unknown, version?: string) {
  const response = await fetch(url, data === undefined ? {} : {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      ...(version ? { 'x-editor-version': version } : {})
    },
    body: JSON.stringify(data)
  });
  const result = await response.json();
  if (!response.ok) throw new Error(result.message || response.statusText);
  return result;
}

export async function runJob(payload: JobRequest): Promise<Job> {
  let job: Job = await request('/api/jobs', payload);
  while (job.status === 'running') {
    await new Promise(resolve => setTimeout(resolve, 750));
    job = await request('/api/jobs/' + job.id);
  }
  return job;
}

export async function syncFlows(flow: string) {
  const dismiss = showToast({ message: 'Syncing workflows…', duration: null });
  try {
    const job = await runJob({ action: 'sync', flow, confirmLive: true });
    if (job.exitCode !== 0) {
      const result = job.result;
      const build = result?.build as {error?: string} | undefined;
      const compile = result?.compile as {
        results?: {flow: string; diagnostics?: {severity: string; message: string}[]}[];
      } | undefined;
      const diagnostics = compile?.results?.flatMap(row => (row.diagnostics ?? [])
        .filter(item => item.severity === 'error')
        .map(item => row.flow + ': ' + item.message));
      const reason = [result?.error, build?.error, ...(diagnostics?.slice(0, 3) ?? [])]
        .filter(Boolean).join('\n');
      throw new Error(reason || 'Sync verification failed during replay.');
    }
    showToast({ message: 'Workflows synced, compiled and verified.', type: 'success' });
  } catch (failure) {
    showToast({ message: String(failure), type: 'error' });
  } finally {
    dismiss();
  }
}
