// Runs in a fresh process against a disposable package installation.
const assert = require('node:assert/strict');
const { PackageDirectoryLoader } = require('n8n-core');
const { OpenRouterApi } = require('@n8n/n8n-nodes-langchain/dist/credentials/OpenRouterApi.credentials.js');
const { aliases } = require('../../../crates/n8n-rust-compiler/node-aliases.json');
const { tested } = require('../../../crates/n8n-rust-compiler/compatibility.json');
const path = require('node:path');

async function verify() {
  const loader = new PackageDirectoryLoader(process.argv[2] || path.resolve(__dirname, '../../../packages/n8n-nodes-rust'));
  await loader.loadAll();
  const actual = {};
  const defaults = {};
  function check(name, description, version) {
    const key = name + '@' + version;
    const expected = tested[key];
    assert.ok(expected, key);
    defaults[key] = {};
    for (const prop of Object.keys(expected)) {
      defaults[key][prop] = description.properties.find(p => p.name === prop)?.default;
    }
  }
  for (const node of loader.types.nodes) {
    const key = loader.packageName + '.' + node.name;
    actual[key] = 'n8n-nodes-base.' + node.name;
    check(actual[key], node, node.version);
  }
  for (const [file, version] of [['Set',3.4],['If',2.3],['ManualTrigger',1]]) {
    const Node = require('n8n-nodes-base/dist/nodes/'+file+'/'+file+'.node.js')[file];
    const node = new Node();
    const description = (node.nodeVersions?.[version] ?? node).description;
    check('n8n-nodes-base.'+description.name,description,version);
  }
  assert.deepEqual(actual, aliases);
  assert.deepEqual(defaults, tested);
  assert.equal(new OpenRouterApi().name,'openRouterApi');
  console.log('Verified four package names, openRouterApi and seven reference default sets');
}
verify().catch(error => { console.error(error); process.exitCode = 1; });
