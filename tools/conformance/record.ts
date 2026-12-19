/** One synthetic workflow per process. Inputs arrive as a JSON request on stdin. */
import { resolveInputs, type InputContract } from './contract.js';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtemp, readFile, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Socket } from 'node:net';
import type { INode, IRun, WorkflowParameters } from 'n8n-workflow';
import { startFakeOpenRouter, normalizeChatRequest, sortKeys } from './fake-openrouter.js';
import type { Scenario, Recording } from './types.js';

interface Request {
  source: string;
  inputContract?: InputContract;
  aliases?: Record<string,string>;
  credentialId?: string;
  prompts: string;
  scenario: Scenario;
  terminal?: string;
  allItems?: boolean;
  expectedFailureNode?: string;
}

// The recorder accepts only the tested synthetic subset. In particular the
// runner must never dynamically require a package selected by a workflow.
const supported = new Set([
  'n8n-nodes-base.manualTrigger@1', 'n8n-nodes-base.set@3.4', 'n8n-nodes-base.if@2.3',
]);

function restrictConnections(base: string) {
  const port = Number(new URL(base).port);
  const connect = Socket.prototype.connect;
  Socket.prototype.connect = function(this: Socket, ...args: unknown[]) {
    const first = Array.isArray(args[0]) ? args[0][0] : args[0];
    const { host, port: target } = first ?? {};
    if (host !== '127.0.0.1' || Number(target) !== port) {
      throw new Error('Recorder refused an external connection');
    }
    return Reflect.apply(connect, this, args);
  } as typeof connect;
}

async function record(job: Request): Promise<Recording> {
  const raw = await readFile(job.source);
  const workflow = JSON.parse(raw.toString('utf8')) as WorkflowParameters;
  const { inputs, responses } = job.scenario;
  if (!inputs || typeof inputs !== 'object' || Array.isArray(inputs) || !Array.isArray(responses)) {
    throw new Error('Invalid scenario');
  }
  for (const reply of responses) {
    if (!reply || typeof reply !== 'object' ||
        (reply.status !== undefined && (!Number.isInteger(reply.status) || reply.status < 200 || reply.status > 599)) ||
        (reply.path !== undefined && typeof reply.path !== 'string')) throw new Error('Invalid script entry');
  }
  const entry = workflow.nodes.filter(n => n.name === 'Inputs');
  if (entry.length !== 1 || entry[0].type !== 'n8n-nodes-base.set' || entry[0].parameters.mode !== 'raw') {
    throw new Error('Expected raw Inputs');
  }
  const params = entry[0].parameters;
  const defaults = JSON.parse(String(params.jsonOutput));
  if (!defaults || typeof defaults !== 'object' || Array.isArray(defaults)) throw new Error('Expected object defaults');
  params.jsonOutput = JSON.stringify(resolveInputs(defaults, inputs, job.inputContract));
  const user = await mkdtemp(join(tmpdir(), 'n8n-record-'));
  const fake = await startFakeOpenRouter(responses);
  try {
    restrictConnections(fake.baseUrl);
    // Never expose the launching shell's tokens to workflow expressions.
    for (const name of Object.keys(process.env)) {
      if (!['SYSTEMROOT','PATH','TEMP','TMP'].includes(name.toUpperCase())) delete process.env[name];
    }
    process.env.N8N_BLOCK_ENV_ACCESS_IN_NODE = 'true';
    process.env.N8N_USER_FOLDER = user;
    process.env.N8N_ENCRYPTION_KEY = randomBytes(32).toString('hex');
    process.env.N8N_RUST_PROMPT_ROOT = await realpath(job.prompts);
    process.env.N8N_RUST_OPENROUTER_BASE = fake.baseUrl;
    process.env.NO_PROXY = '127.0.0.1';
    process.env.N8N_LOG_LEVEL = 'silent';
    const { Runner } = await import('n8n-runner');
    const { Credentials } = await import('n8n-core');
    const { MDPrompt, Callback, BooleanParse, OpenRouterDecision } = await import('n8n-nodes-rust');
    const aliases: Record<string, string> = job.aliases ?? JSON.parse(
      await readFile(new URL('../../../crates/n8n-rust-compiler/node-aliases.json', import.meta.url), 'utf8'),
    ).aliases;
    const classes: Record<string, new () => object> = Object.create(null);
    for (const Node of [MDPrompt, Callback, BooleanParse, OpenRouterDecision]) {
      const { name } = new Node().description;
      classes['n8n-nodes-base.'+name] = Node;
    }
    for (const [alias, legacy] of Object.entries(aliases)) {
      if (!alias.startsWith('n8n-nodes-rust.') || !classes[legacy]) throw new Error('Unsupported alias');
      classes[alias] = classes[legacy];
    }
    const credential = {id:job.credentialId ?? 'local',name:'Local fake'};
    for (const node of workflow.nodes as INode[]) {
      if (!(classes[node.type] && node.typeVersion === 1) && !supported.has(node.type+'@'+node.typeVersion)) {
        throw new Error('Unsupported reference node ' + node.name);
      }
      delete node.credentials;
      if (classes[node.type] === OpenRouterDecision) node.credentials = {openRouterApi:credential};
    }
    const runner = new Runner();
    let data: string;
    await runner.init({getCredentialData(id, type) {
      if (id !== credential.id || type !== 'openRouterApi') throw new Error('Unknown fixture credential');
      return {...credential,type,data};
    }}, classes);
    try {
      if (workflow.nodes.some(n => n.credentials)) {
        const credentials = new Credentials(credential,'openRouterApi');
        await credentials.setData({apiKey:'local-fake'});
        const encrypted = credentials.getDataToSave().data;
        if (!encrypted) throw new Error('Cannot prepare fake credential');
        data = encrypted;
      }
      const run = await runner.execute(workflow);
      if (run.error) throw run.error;
      const result = (run.data as IRun).data.resultData;
      const node = result.lastNodeExecuted;
      if (!node) throw new Error('Runner returned no terminal node');
      if (fake.requests.length !== responses.length) throw new Error('Script count mismatch');
      for (const [i, request] of fake.requests.entries()) {
        if (responses[i].path !== undefined && responses[i].path !== request.path) throw new Error('Script path mismatch');
      }
      const recording = {
        flowSha256:createHash('sha256').update(raw).digest('hex'),
        requests:fake.requests.map(({path,body})=>({path,body:path.endsWith('/chat/completions') ? normalizeChatRequest(body) : sortKeys(body)})),
      };
      if (!run.success) {
        if (!result.error || job.expectedFailureNode !== node) throw new Error('Unexpected error at '+node+': '+result.error?.message);
        return {...recording,result:{error:{node}}};
      }
      if (job.expectedFailureNode) throw new Error('Expected failure at '+job.expectedFailureNode);
      if (job.terminal && node !== job.terminal) throw new Error('Unexpected terminal '+node);
      const items = result.runData[node].at(-1)?.data?.main[0]?.map(i=>i.json);
      if (!items || (!job.allItems && items.length!==1)) throw new Error('Unexpected terminal item count');
      return {...recording,result:{output:job.allItems ? items : items[0]}};
    } finally { await runner.shutdown(); }
  } finally {
    await fake.close();
    await rm(user,{recursive:true,force:true});
  }
}

try {
  const chunks: Buffer[] = [];
  for await (const chunk of process.stdin) chunks.push(chunk);
  const request = JSON.parse(Buffer.concat(chunks).toString('utf8').replace(/^\uFEFF/, ''));
  const recording = await record(request);
  process.stdout.write(JSON.stringify(recording)+'\n');
} catch (error) {
  console.error(error instanceof Error ? error.message : 'Recording failed');
  process.exitCode = 1;
}
