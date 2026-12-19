export interface FlowConfigItem {
  label: string;
  slug: string;
  n8nId: string;
  webhookId: string;
}

export interface FlowConfig {
  items: FlowConfigItem[];
  supportedModels: string[];
  supportedImageModels: string[];
}

interface ExpectationQuestion {
  key: string;
  field: string;
  expectation: string;
  check: string;
  question: {
    type: string;
    instructions: string;
    criteria: { true: string; false: string };
  };
}

export interface ExpectationResult extends ExpectationQuestion {
  score: number;
  pass: boolean;
}

export interface LabTest {
  type: "global" | "test" | "unknown";
  title: string;
  validTest: boolean;
  vars: string | null;
  globals: string | null;
  prompt: string | null;
  expectations: ExpectationQuestion[] | null;
}

export type LabResult = {
  execution_model: string;
  flow_result: unknown;
  score: number;
  expectations: ExpectationResult[];
}[];

export type PerformanceResult = Record<string, number>;
