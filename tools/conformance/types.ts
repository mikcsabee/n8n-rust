/**
 * Scenario and recording shapes written by the recorder for Rust replay.
 */

/** A scenario input file: `scenarios/<flow>/<name>.scenario.json`. */
export interface Scenario {
  /** The Inputs overrides handed to the flow (merged over its defaults). */
  inputs: Record<string, unknown>;
  /**
   * The scripted fake-server queue, consumed in request order. `path`
   * (when set) is checked against the actual request path.
   */
  responses: { path?: string; status?: number; body?: unknown }[];
}

/** A generated recording: `recordings/<flow>/<name>.recording.json`. */
export interface Recording {
  /** sha256 of the flow's `.n8n.json` at record time; the replay fails on drift. */
  flowSha256: string;
  /** The fake-server requests in arrival order, normalized. */
  requests: { path: string; body?: unknown }[];
  /** Either the successful output, or the name of the failing node. */
  result: { output: unknown } | { error: { node: string } };
}
