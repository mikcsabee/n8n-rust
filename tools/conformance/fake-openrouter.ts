/**
 * Fake OpenRouter for the conformance harness.
 *
 * An http server bound to 127.0.0.1:0 that serves the three endpoints the
 * flows call — POST /api/v1/chat/completions, POST /api/alpha/decisions and
 * POST /api/v1/images — from a scripted queue, one response per request in
 * arrival order. Every request it sees is recorded as `{ path, body }`
 * (headers and transport details dropped); the recordings are what the
 * replay compares, after normalization.
 *
 * The same file is used on both sides: record.ts points n8n's credential
 * `url` / `options.baseUrl` / image host at it, and the replay test sets
 * `env.openRouter.baseUrl` to it. Both sides then hit identical paths,
 * because the compiled runtime derives its URLs from the same base
 * (`${base}/v1` chat, `${base}/alpha/decisions`, `${base}/v1/images`).
 */
import http from "node:http";

/** One scripted reply: an optional expected path, a status code and a JSON body. */
export interface ScriptedResponse {
  /** When set and the request path differs, the server replies 500. */
  path?: string;
  status?: number;
  body?: unknown;
}

/** A scenario's scripted queue, consumed in request order. */
export type ResponseQueue = ScriptedResponse[];

/** A request the fake server saw, in arrival order. */
export interface RecordedRequest {
  path: string;
  body: unknown;
}

export interface FakeOpenRouter {
  /** The base URL the flows should be pointed at (`http://127.0.0.1:PORT/api`). */
  baseUrl: string;
  /** The chat-completions base (`.../api/v1`), for n8n's credential `url`. */
  chatBaseUrl: string;
  /** Every request seen so far, in order. */
  requests: RecordedRequest[];
  close(): Promise<void>;
}

/**
 * Starts the fake server with a scripted queue. Responses are consumed in
 * request order; a scripted `path` that doesn't match the actual request,
 * or a request the scenario didn't script, replies 500 — a scenario bug
 * must fail loudly, and identically on the record and replay sides.
 */
export function startFakeOpenRouter(responses: ResponseQueue): Promise<FakeOpenRouter> {
  const requests: RecordedRequest[] = [];
  let index = 0;

  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      const raw = Buffer.concat(chunks).toString("utf-8");
      let body: unknown;
      try {
        body = raw ? JSON.parse(raw) : undefined;
      } catch {
        body = raw;
      }
      const path = req.url ?? "/";
      requests.push({ path, body });

      const scripted = responses[index++];
      let status = scripted?.status ?? 200;
      let payload: unknown = scripted?.body ?? {};
      if (scripted === undefined) {
        status = 500;
        payload = { error: "script exhausted" };
      } else if (scripted.path !== undefined && scripted.path !== path) {
        status = 500;
        payload = { error: `script path mismatch: expected ${scripted.path}, got ${path}` };
      }

      res.writeHead(status, { "Content-Type": "application/json" });
      res.end(JSON.stringify(payload ?? {}));
    });
  });

  return new Promise((resolveServer, rejectServer) => {
    server.on("error", rejectServer);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (address === null || typeof address === "string") {
        rejectServer(new Error("expected a TCP port"));
        return;
      }
      resolveServer({
        baseUrl: `http://127.0.0.1:${address.port}/api`,
        chatBaseUrl: `http://127.0.0.1:${address.port}/api/v1`,
        requests,
        close: () =>
          new Promise<void>((resolveClose) => {
            server.close(() => resolveClose());
            server.closeAllConnections?.();
          }),
      });
    });
  });
}

/**
 * Normalizes a chat-completions request body for recording/replay
 * comparison: drops the SDK's transport noise, keeps the fields
 * that reflect behaviour — model, messages, tools, and the presence or
 * absence of sampling options — and sorts object keys so deep-equal
 * comparisons are order-insensitive.
 */
export function normalizeChatRequest(body: unknown): unknown {
  if (typeof body !== "object" || body === null) return body;
  const record = body as Record<string, unknown>;
  const keep: Record<string, unknown> = {};
  for (const key of ["model", "messages", "tools", "tool_choice", "temperature", "max_tokens"]) {
    if (key in record) keep[key] = record[key];
  }
  return sortKeys(keep);
}

/** Recursively sorts object keys, so JSON key order never breaks a diff. */
export function sortKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (typeof value === "object" && value !== null) {
    const sorted: Record<string, unknown> = Object.create(null);
    for (const key of Object.keys(value as Record<string, unknown>).sort()) {
      sorted[key] = sortKeys((value as Record<string, unknown>)[key]);
    }
    return sorted;
  }
  return value;
}
