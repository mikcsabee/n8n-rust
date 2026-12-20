export interface FlowConfigItem {
  label: string;
  slug: string;
}

export interface FlowConfig {
  items: FlowConfigItem[];
  supportedModels: string[];
  supportedImageModels: string[];
}

interface LabExpectation {
  field: string;
  expectation: string;
  check: string;
}

export interface LabTest {
  type: "global" | "test" | "unknown";
  title: string;
  validTest: boolean;
  vars: string | null;
  globals: string | null;
  prompt: string | null;
  expectations: LabExpectation[] | null;
}

export type PerformanceResult = Record<string, number>;

export type LabExecution = {
  error?: string | {node?: string; message?: string};
  output?: unknown;
};

export type LabJobRow = {
  model?: string | null;
  run: LabExecution & {outcomes?: {rust?: LabExecution; n8n?: LabExecution}; warnings?: string[]};
  checks: {field: string; expected: unknown; actual?: unknown; score?: number; status: string; reason?: string}[];
};
