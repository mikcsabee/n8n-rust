// The only server contacted here is a fresh local child with its own database.
import {spawn, spawnSync} from 'node:child_process';
import {createHash, randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {mkdtemp, mkdir, readFile, writeFile, rm, cp} from 'node:fs/promises';
import {createServer} from 'node:net';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';

const workspace = fileURLToPath(new URL('../../../', import.meta.url));
const json = async file => JSON.parse(await readFile(file, 'utf8'));
const host = resolve(process.argv[2] ?? join(workspace, 'tmp_output/host-2447'));
const cli = join(host, 'node_modules/n8n/bin/n8n');
const version = (await json(join(host, 'node_modules/n8n/package.json'))).version;
assert.equal(version,'2.44.7');
const {aliases} = await json(join(workspace,'crates/n8n-rust-compiler/node-aliases.json'));
const temp = await mkdtemp(join(tmpdir(), 'stage3-host-'));
const reserve = async () => {
  const server = createServer();
  server.listen(0, '127.0.0.1');
  await once(server,'listening');
  const port = server.address().port;
  server.close();
  await once(server,'close');
  return port;
};
let child;
let log = '';
try {
  const nodes = join(temp,'.n8n','nodes');
  await mkdir(nodes,{recursive:true});
  await cp(join(host,'packed'),nodes,{recursive:true});
  const port = await reserve();
  const url = 'http://127.0.0.1:'+port;
  const env = {
    PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, HOME:temp, USERPROFILE:temp, TEMP:temp, TMP:temp,
    N8N_USER_FOLDER:temp, N8N_ENCRYPTION_KEY:randomBytes(32).toString('hex'),
    N8N_HOST:'127.0.0.1', N8N_LISTEN_ADDRESS:'127.0.0.1', N8N_PORT:String(port),
    N8N_RUNNERS_BROKER_PORT:String(await reserve()), N8N_RUNNERS_BROKER_LISTEN_ADDRESS:'127.0.0.1',
    N8N_DIAGNOSTICS_ENABLED:'false', N8N_VERSION_NOTIFICATIONS_ENABLED:'false',
    N8N_TEMPLATES_ENABLED:'false', N8N_PERSONALIZATION_ENABLED:'false',
    N8N_COMMUNITY_PACKAGES_ENABLED:'true', N8N_SECURE_COOKIE:'false', N8N_LOG_LEVEL:'warn'
  };
  child = spawn(process.execPath,['--require',join(import.meta.dirname,'host-guard.cjs'),cli,'start'],{
    cwd:temp,env,windowsHide:true,stdio:['ignore','pipe','pipe']
  });
  for (const stream of [child.stdout,child.stderr]) stream.on('data',chunk=>{log=(log+chunk).slice(-3000)});
  let ready=false;
  for(let i=0;i<180;i++){
    if(child.exitCode!==null) break;
    try {
      const response=await fetch(url+'/healthz/readiness',{redirect:'error',signal:AbortSignal.timeout(1500)});
      if(response.ok){ready=true;break;}
    }catch{}
    await delay(500);
  }
  if(!ready) throw new Error('Host did not become ready');
  let cookie='';
  async function request(route,body){
    const res=await fetch(url+route,{method:body?'POST':'GET',redirect:'error',
      headers:{'content-type':'application/json',cookie,origin:url},body:body?JSON.stringify(body):undefined,
      signal:AbortSignal.timeout(25000)});
    if(!res.ok) throw new Error(route+' returned '+res.status+' '+(await res.text()).slice(0,300));
    if(res.headers.has('set-cookie'))cookie=res.headers.getSetCookie().map(c=>c.split(';')[0]).join('; ');
    const data=await res.json();
    return data.data??data;
  }
  await request('/rest/owner/setup',{email:'stage3@example.invalid',firstName:'Synthetic',lastName:'Owner',password:'Ax7!'+randomBytes(16).toString('hex')});
  const catalog=await request('/types/nodes.json');
  const credentials=await request('/types/credentials.json');
  assert.ok(credentials.some(c=>c.name==='openRouterApi'));
  const saved = new Map();
  const verified=new Set();
  const exportsDir=join(host,'exports');
  await mkdir(exportsDir,{recursive:true});
  for(const slug of ['parcel','routing','survey']){
    const flow=await json(join(workspace,'examples/flows',slug+'.n8n.json'));
    for(const node of flow.nodes){
      const name=Object.keys(aliases).find(key=>aliases[key]===node.type);
      if(!name)continue;
      const description=catalog.find(d=>d.name===name);
      assert.ok(description,'Missing '+name);
      node.type=description.name;
      node.typeVersion=description.version;
      assert.equal(node.typeVersion,1);
    }
    const created=await request('/rest/workflows',flow);
    saved.set(created.id,slug);
    const response = await fetch(url+'/rest/workflows/'+encodeURIComponent(created.id),{
      headers:{cookie,origin:url},redirect:'error',signal:AbortSignal.timeout(25000)
    });
    assert.ok(response.ok,'Could not retrieve saved workflow '+slug);
    const raw = Buffer.from(await response.arrayBuffer());
    await writeFile(join(exportsDir,slug+'.response.json'),raw);
    const exported=JSON.parse(raw.toString('utf8')).data;
    assert.ok(exported?.nodes?.length);
    for(const node of exported.nodes){
      if(!Object.hasOwn(aliases,node.type))continue;
      verified.add(node.type+'@'+node.typeVersion);
    }
  }
  const stopped=once(child,'close');
  child.kill();
  await stopped;
  child=undefined;
  const exportRun=spawnSync(process.execPath,[
    '--require',join(import.meta.dirname,'host-guard.cjs'),cli,'export:workflow',
    '--all','--separate','--pretty','--output='+exportsDir
  ],{cwd:temp,env,windowsHide:true,encoding:'utf8',timeout:45000});
  if(exportRun.error)throw exportRun.error;
  assert.equal(exportRun.status,0,exportRun.stdout+' '+exportRun.stderr);
  const compiledExports=join(exportsDir,'workflows');
  await mkdir(compiledExports,{recursive:true});
  const fromCli=new Set();
  for(const [id,slug] of saved){
    const file=join(exportsDir,id+'.json');
    const flow=await json(file);
    for(const node of flow.nodes){
      if(Object.hasOwn(aliases,node.type))fromCli.add(node.type+'@'+node.typeVersion);
    }
    await cp(file,join(compiledExports,slug+'.n8n.json'));
  }
  await cp(join(workspace,'examples/flows/parcel.md'),join(compiledExports,'parcel.md'));
  const rust=process.argv[3];
  if(rust){
    const checked=spawnSync(resolve(rust),['compile','--discover',compiledExports,'--lint-only','--strict','--json'],{
      cwd:temp,windowsHide:true,encoding:'utf8',timeout:30000
    });
    if(checked.error)throw checked.error;
    assert.equal(checked.status,0,checked.stdout+' '+checked.stderr);
    const {dependencies}=JSON.parse(checked.stdout);
    for(const slug of saved.values()){
      const raw=await readFile(join(compiledExports,slug+'.n8n.json'));
      assert.equal(dependencies['workflows/'+slug+'.n8n.json'],createHash('sha256').update(raw).digest('hex'));
    }
  }
  assert.deepEqual([...fromCli].sort(),[...verified].sort());
  assert.deepEqual([...verified].sort(),Object.keys(aliases).map(k=>k+'@1').sort());
  console.log(JSON.stringify({version,credential:'openRouterApi',exported:[...verified].sort()}));
} catch(error) {
  console.error(log);
  throw error;
} finally {
  if(child && child.exitCode===null){
    const closed=once(child,'close');
    child.kill();
    await closed;
  }
  await rm(temp,{recursive:true,force:true,maxRetries:5,retryDelay:500});
}
