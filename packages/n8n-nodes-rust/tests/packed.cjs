// Exercise the exact tarball from a clean directory, with no project node_modules on its path.
const {execFileSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'packed nodes '));
const npm = (cwd,...args) => execFileSync(process.execPath,[process.env.npm_execpath,...args],{cwd,encoding:'utf8'});
try {
  const [pkg] = JSON.parse(npm(root,'pack','--ignore-scripts','--json','--pack-destination',scratch));
  for (const {path: name} of pkg.files) {
    if (!/^(README\.md|package\.json|dist\/[\w.]+\.(js|d\.ts))$/.test(name)) throw new Error('Unexpected artifact '+name);
  }
  fs.writeFileSync(path.join(scratch,'package.json'),'{"private":true}');
  npm(scratch,'install','--ignore-scripts','--offline','--no-fund','--no-audit',path.join(scratch,pkg.filename));
  if (process.env.TEST_N8N_LOADER) {
    execFileSync(process.execPath,[path.resolve(root,'../../tools/conformance/tests/loader.cjs'),path.join(scratch,'node_modules/n8n-nodes-rust')],{
      cwd:scratch,stdio:'inherit',env:{...process.env,N8N_USER_FOLDER:scratch}
    });
  }
  const tests = path.join(scratch,'nodes.test.cjs');
  fs.copyFileSync(path.join(__dirname,'nodes.test.cjs'), tests);
  execFileSync(process.execPath,['--test',tests],{cwd:scratch,stdio:'inherit',
    env:{...process.env,TEST_NODE_PACKAGE:path.join(scratch,'node_modules/n8n-nodes-rust')}});
} finally {
  fs.rmSync(scratch,{recursive:true,force:true});
}
