const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const root = process.env.TEST_NODE_PACKAGE || path.resolve(__dirname, '..');
const { BooleanParse, Callback, MDPrompt, OpenRouterDecision } = require(root);

function run(Node, params, json = {}, helpers = {}) {
  const instance = new Node();
  return instance.execute.call({
    getNode: () => ({ name: instance.description.name, type: instance.description.name }),
    getInputData: () => [{ json }],
    getNodeParameter: (key, _, fallback) => params[key] ?? fallback,
    getCredentials: async name => {
      assert.equal(name, 'openRouterApi');
      return { apiKey: 'fixture' };
    },
    helpers,
  }).then(data => data[0][0].json);
}

test('manifest loads four version 1 nodes', () => {
  const manifest = require(path.join(root, 'package.json'));
  assert.ok(manifest.keywords.includes('n8n-community-node-package'));
  const keys = manifest.n8n.nodes.map(file => {
    const [Node] = Object.values(require(path.join(root, file)));
    const {name, version} = new Node().description;
    return name + '@' + version;
  });
  assert.deepEqual(keys, ['booleanParse@1', 'callback@1', 'mdprompt@1', 'openRouterDecision@1']);
  assert.equal(new OpenRouterDecision().description.credentials[0].name, 'openRouterApi');
});

test('BooleanParse handles strings, fences, booleans and objects', async () => {
  for (const [text, expected] of [['true', true], ['```json\nfalse\n```', false], [true, true], [{output:false}, false]]) {
    assert.equal((await run(BooleanParse, {}, {text})).output, expected);
  }
  await assert.rejects(run(BooleanParse, {}, {text:'yes'}), /Invalid boolean/);
});

test('callback returns original item and calls a local receiver once', async () => {
  const item = { route: 'ground' };
  assert.equal(await run(Callback, {}, item), item);
  let count = 0;
  item.callback = data => { count++; assert.equal(data, item); };
  assert.equal(await run(Callback, {}, item), item);
  assert.equal(count, 1);
});

test('prompt sections, variables and root containment', async t => {
  const base = await fs.mkdtemp(path.join(os.tmpdir(), 'node-prompts-'));
  t.after(() => fs.rm(base, {recursive:true, force:true}));
  const root = path.join(base, 'allowed');
  await fs.mkdir(root);
  process.env.N8N_RUST_PROMPT_ROOT = root;
  const md = '# Text\n```prompt\nHi $name\n```\n# Data\n```json\n{"ready":true}\n```';
  await fs.writeFile(path.join(root,'demo.md'), md);
  await fs.writeFile(path.join(base,'other.md'), md);
  const loaded = await run(MDPrompt, {mode:'load',filePath:'demo.md'});
  assert.equal(loaded.Data.ready, true);
  assert.equal((await run(MDPrompt, {mode:'compile', prompt:loaded.Text, variables:{array:[{key:'name',value:'Ada'}]}})).compiledPrompt,'Hi Ada');
  await assert.rejects(run(MDPrompt,{mode:'compile',prompt:loaded.Text}),/Missing variable/);
  for(const filePath of ['../other.md', path.join(root,'demo.md')]){
    await assert.rejects(run(MDPrompt,{mode:'load',filePath}), /denied/);
  }
});

test('decision routing, stats and failure', async () => {
  const base = 'http://127.0.0.1:12345/api';
  process.env.N8N_RUST_OPENROUTER_BASE = base;
  const params = {model:'demo',state:{},questions:{}};
  let calls = 0;
  const helpers = {httpRequest: async req => {
    calls++;
    assert.equal(req.url,base+'/alpha/decisions');
    assert.equal(req.headers.Authorization,'Bearer fixture');
    assert.equal(req.disableFollowRedirect,true);
    if(calls===1) return {answers:{one:{type:'noul',noul:0.875}}};
    if(calls===2) return {answers:{}};
    throw new Error('test failure');
  }};
  await assert.rejects(run(OpenRouterDecision,{...params,options:{baseUrl:'https://example.invalid'}},{},helpers),/denied/);
  assert.equal(calls,0);
  assert.equal((await run(OpenRouterDecision,params,{},helpers)).stats.average,0.88);
  assert.equal((await run(OpenRouterDecision,params,{},helpers)).stats,undefined);
  await assert.rejects(run(OpenRouterDecision,params,{},helpers),{name:'NodeApiError'});
  assert.equal(calls,3);
});
