export const actionLabels = {
  compiled: 'Run compiled', hosted: 'Run hosted', replay: 'Replay', compare: 'Compare',
  lab: 'Run lab', perf: 'Measure performance', compile: 'Compile project', sync: 'Sync project',
} as const;
export type Action = keyof typeof actionLabels;
export type Input =
  | { kind: 'json'; value: Record<string, unknown> }
  | { kind: 'scenario'; id: string }
  | { kind: 'test'; title: string };
export type JobRequest = { flow: string; action: Action; input?: Input; trace?: boolean; hosted?: boolean; confirmLive?: boolean };
export type Capability = { enabled: boolean; reason?: string };
export type CatalogFlow = {
  slug: string; label: string; scenarios: string[]; lab: boolean; actions: Record<Action, Capability>;
};
export type Catalog = { schema: 1; protocol: 1; flows: CatalogFlow[] };
export type LabCase = { title: string; inputs: Record<string, unknown>; valid: boolean };
export type Job = {
  id: string; flow: string; action: Action; status: 'running' | 'finished'; exitCode: number | null;
  phases: Record<string, string>; result?: Record<string, unknown>;
};
