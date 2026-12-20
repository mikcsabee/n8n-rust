import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { cp, mkdir, mkdtemp, readFile, rename, rm, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { io } from 'socket.io-client';
import { catalog as syntheticCatalog, labCases } from './fixtures.ts';

const ui = fileURLToPath(new URL('../', import.meta.url));
const root = resolve(ui, '../..');
const bin = resolve(process.env.N8N_RUST_BIN ?? join(root,'target','debug',process.platform === 'win32' ? 'n8n-rust.exe' : 'n8n-rust'));
const recorder = resolve(process.env.N8N_RUST_RECORDER ?? join(root,'tools','conformance','dist','record.js'));

test('packaged workbench uses the selected CLI, isolates sessions and preserves partial results', {timeout:300_000}, async () => {
  const temp = await mkdtemp(join(tmpdir(),'n8n-rust-workbench-'));
  const app = join(temp,'install');
  const sibling = join(temp,'sibling');
  const config = join(sibling,'n8n-rust.toml');
  const clients = [];
  let child;
  let closed;
  let requests = 0;
  let downloads = 0;
  let downloadFails = false;
  let timeout = false;
  const parcel = JSON.parse(await readFile(join(root,'examples','flows','parcel.n8n.json'),'utf8'));
  const hosted = createServer(async (req,res) => {
    if (req.url === '/api/v1/workflows/synthetic-sync-id') {
      downloads++;
      assert.equal(req.method,'GET');
      assert.equal(req.headers['x-n8n-api-key'],'synthetic-management-key');
      if (downloadFails) res.writeHead(503).end();
      else res.writeHead(200,{'content-type':'application/json'}).end(JSON.stringify({...parcel,id:'synthetic-sync-id'}));
      return;
    }
    requests++;
    assert.equal(req.url,'/webhook/synthetic-webhook-id');
    assert.equal(req.headers['x-n8n-api-key'],undefined);
    let content='';
    for await (const chunk of req) content+=chunk;
    assert.equal(JSON.parse(content).text,'false');
    if (timeout) return;
    res.setHeader('content-type','application/json');
    res.end(JSON.stringify({text:'false',instruction:'Check whether the parcel arrived.',output:true,
      credentials:{token:'synthetic-management-key'},diagnostic:join(sibling,'private-file.txt')}));
  });
  try {
    await mkdir(app,{recursive:true});
    const lock=JSON.parse(await readFile(join(ui,'package-lock.json'),'utf8'));
    for (const [path,meta] of Object.entries(lock.packages)) {
      if (!path || meta.dev || (meta.os && !meta.os.includes(process.platform))) continue;
      await mkdir(dirname(join(app,path)),{recursive:true});
      await cp(join(ui,path),join(app,path),{recursive:true});
    }
    for (const path of ['build','scripts','package.json']) {
      await cp(join(ui,path),join(app,path),{recursive:true});
    }
    await mkdir(join(sibling,'backend','src'),{recursive:true});
    await mkdir(join(sibling,'examples'),{recursive:true});
    await cp(join(root,'examples','flows'),join(sibling,'examples','flows'),{recursive:true});
    await cp(join(root,'examples','conformance','cases'),join(sibling,'examples','conformance','cases'),{recursive:true});

    hosted.listen(0,'127.0.0.1');
    await once(hosted,'listening');
    const host='http://127.0.0.1:'+hosted.address().port;
    const source=(await readFile(join(root,'n8n-rust.example.toml'),'utf8'))
      .replace('output = "examples/generated"','output = "backend/src/generated"')
      .replace('label = "Parcel check"','label = "Parcel check"\nwebhook = "synthetic-webhook-id"\nwebhook_response = "object"\nsync_id = "synthetic-sync-id"')
      + '\n[n8n]\nhost = "'+host+'"\ntimeout_ms = 300\n';
    await writeFile(config,source);
    const description=JSON.parse(execFileSync(bin,['--project',config,'--json','project','describe'],{cwd:ui,encoding:'utf8'}));
    assert.equal(description.output.replace(/^\\\\\?\\/,''),join(sibling,'backend','src','generated'));

    child=spawn(process.execPath,[join(app,'scripts','launch.mjs'),'--project',config,'--bin',bin,'--port','0'],{
      cwd:app, env:{...process.env,ORIGIN:'',OPENROUTER_API_KEY:undefined,N8N_RUST_RECORDER:recorder,N8N_API_KEY:'synthetic-management-key'},stdio:['ignore','pipe','pipe'],
    });
    closed=once(child,'close');
    let stderr='';
    child.stderr.setEncoding('utf8').on('data',chunk => {stderr+=chunk;});
    const stream=createInterface({input:child.stdout});
    const [ready]=await Promise.race([
      once(stream,'line',{signal:AbortSignal.timeout(45_000)}),
      closed.then(([code]) => {throw new Error('Launcher exited '+code+' '+stderr);}),
    ]);
    assert.match(ready,/^Workbench ready at http:\/\/127\.0\.0\.1:\d+$/);
    const base=ready.split(' ').at(-1);
    const request=(path,{cookie,body,origin=base}={}) => fetch(base+path,{
      method:body===undefined?'GET':'POST',
      headers:{accept:'application/json',...(cookie?{cookie}:{}),...(body===undefined?{}:{origin,'content-type':'application/json'})},
      body:body===undefined?undefined:JSON.stringify(body),
    });

    assert.equal((await request('/')).status,200);
    const a=await request('/api/config');
    assert.equal(a.status,200,await a.clone().text());
    const b=await request('/api/config');
    const cookieA=a.headers.get('set-cookie').split(';')[0];
    const cookieB=b.headers.get('set-cookie').split(';')[0];
    const catalog=await a.json();
    assert.deepEqual({
      schema:catalog.schema,protocol:catalog.protocol,
      flows:catalog.flows.map(({slug,label,lab}) => ({slug,label,lab})),
    },syntheticCatalog);
    for (const secret of [config,sibling,host,'synthetic-webhook-id','synthetic-sync-id','synthetic-management-key']) {
      assert.ok(!JSON.stringify(catalog).includes(secret));
    }
    assert.equal(catalog.flows.find(flow => flow.slug==='parcel').actions.compiled.enabled,false);
    assert.equal((await request('/api/prompt?flow=../outside',{cookie:cookieA})).status,404);
    assert.equal((await request('/api/n8n-workflow?flow=parcel',{cookie:cookieA})).status,200);

    async function connect(cookie,events) {
      const client=io(base,{transports:['websocket'],extraHeaders:{Cookie:cookie,Origin:base},reconnection:false});
      clients.push(client);
      client.on('job',job => events.push(job));
      await once(client,'connect',{signal:AbortSignal.timeout(5000)});
    }
    const eventsA=[];
    const eventsB=[];
    await Promise.all([connect(cookieA,eventsA),connect(cookieB,eventsB)]);

    async function submit(action,more={}) {
      const response=await request('/api/jobs',{cookie:cookieA,body:{flow:'parcel',action,...more}});
      assert.equal(response.status,202,await response.clone().text());
      return (await response.json()).id;
    }
    async function finish(id) {
      const deadline=Date.now()+240_000;
      do {
        const response=await request('/api/jobs/'+id,{cookie:cookieA});
        assert.equal(response.status,200);
        const job=await response.json();
        if (job.status==='finished') return job;
        await new Promise(resolve => setTimeout(resolve,200));
      } while (Date.now()<deadline);
      throw new Error('Job did not finish');
    }

    const labInput={kind:'test',title:labCases[0].title};
    const generated=await finish(await submit('compile'));
    assert.equal(generated.exitCode,0,JSON.stringify(generated));
    const unbuiltLab=await finish(await submit('lab',{input:labInput}));
    assert.equal(unbuiltLab.exitCode,1,JSON.stringify(unbuiltLab));
    assert.match(unbuiltLab.result.results[0].run.error,/No current Rust runner/);
    assert.equal(unbuiltLab.phases.build,'skipped');

    const syncJobId=await submit('sync',{confirmLive:true});
    assert.equal((await request('/api/jobs/'+syncJobId,{cookie:cookieB})).status,404);
    const successfulSync=await finish(syncJobId);
    assert.equal(successfulSync.exitCode,0,JSON.stringify(successfulSync));
    assert.equal(successfulSync.phases.compile,'complete');
    assert.equal(successfulSync.phases.recording,'complete');
    assert.equal(successfulSync.phases.build,'complete');
    assert.equal(successfulSync.result.build.reused,false);
    assert.ok((await stat(join(description.output,'contracts.json'))).isFile());
    const lab=await request('/api/lab/parsed?flow=parcel',{cookie:cookieA});
    assert.equal(lab.status,200,await lab.clone().text());
    assert.deepEqual((await lab.json()).tests,labCases);
    const pairs=Object.keys(JSON.parse(await readFile(join(description.output,'manifest.json'),'utf8')).pairs);
    assert.equal(pairs.length,7);
    for (const id of pairs) {
      assert.ok((await stat(join(description.output,'conformance','scenarios',id+'.scenario.json'))).isFile());
      assert.ok((await stat(join(description.output,'conformance','recordings',id+'.recording.json'))).isFile());
    }

    const input={kind:'json',value:{text:'false'}};
    assert.equal((await request('/api/jobs',{cookie:cookieA,body:{flow:'parcel',action:'hosted',input}})).status,400);
    assert.equal((await request('/api/jobs',{cookie:cookieA,body:{flow:'parcel',action:'compiled',input,argv:[]}})).status,400);
    assert.equal((await request('/api/jobs',{cookie:cookieA,body:{flow:'parcel',action:'compiled',input},origin:'http://example.invalid'})).status,403);
    const replay=await finish(await submit('replay',{input:{kind:'scenario',id:'override'},trace:true}));
    assert.equal(replay.exitCode,0,JSON.stringify(replay));
    assert.equal(replay.phases.replay,'complete');

    const compiled=await finish(await submit('compiled',{input,trace:true}));
    assert.equal(compiled.exitCode,0,JSON.stringify(compiled));
    const labRun=await finish(await submit('lab',{input:labInput}));
    assert.equal(labRun.exitCode,0,JSON.stringify(labRun));
    assert.equal(labRun.phases.build,'skipped');
    assert.equal(labRun.result.results[0].run.outcomes.rust.reused,true);
    const labTiming=await finish(await submit('perf',{input:labInput}));
    assert.equal(labTiming.exitCode,0,JSON.stringify(labTiming));
    assert.ok(labTiming.result.runs.every(run => run.outcomes.rust.reused));
    const performance=await finish(await submit('perf',{input}));
    assert.equal(performance.exitCode,0,JSON.stringify(performance));
    assert.equal(requests,0);
    const hostedRun=await finish(await submit('hosted',{input,confirmLive:true}));
    assert.equal(hostedRun.exitCode,0,JSON.stringify(hostedRun));
    assert.equal(requests,1);
    const comparison=await finish(await submit('compare',{input,confirmLive:true,trace:true}));
    assert.notEqual(comparison.exitCode,0);
    assert.equal(comparison.result.status,'difference',JSON.stringify(comparison));
    assert.ok(comparison.result.differences.length);
    assert.ok(comparison.result.outcomes.rust);
    assert.ok(comparison.result.outcomes.n8n);
    assert.equal(requests,2);
    assert.doesNotMatch(JSON.stringify(comparison),/synthetic-management-key|private-file\.txt|synthetic-webhook-id/);

    timeout=true;
    const timedOut=await finish(await submit('compare',{input,confirmLive:true}));
    assert.notEqual(timedOut.exitCode,0);
    assert.ok(timedOut.result.outcomes.rust);
    assert.match(JSON.stringify(timedOut.result.outcomes.n8n),/timed out/);
    assert.equal(requests,3);
    assert.ok(eventsA.some(job => job.id===syncJobId && job.status==='finished'));
    assert.deepEqual(eventsB,[]);

    const beforeSync=await readFile(join(description.output,'manifest.json'));
    downloadFails=true;
    const sync=await request('/api/n8n-sync',{cookie:cookieA,body:{flow:'parcel',confirmLive:true}});
    assert.equal(sync.status,202,await sync.clone().text());
    const failedSync=await finish((await sync.json()).id);
    assert.notEqual(failedSync.exitCode,0);
    assert.equal(failedSync.phases.download,'failed');
    assert.equal(failedSync.phases.compile,'skipped');
    assert.equal(downloads,2);
    assert.deepEqual(await readFile(join(description.output,'manifest.json')),beforeSync);

    const prompt=await (await request('/api/prompt?flow=parcel',{cookie:cookieA})).json();
    assert.match(prompt.text,/Check whether the parcel arrived/);
    const saved=await request('/api/prompt?flow=parcel',{cookie:cookieA,body:{text:prompt.text+'\nUpdated locally.\n'}});
    assert.equal(saved.status,200,await saved.clone().text());
    assert.match(await readFile(join(sibling,'examples','flows','parcel.md'),'utf8'),/Updated locally/);
    const editedPromptLab=await finish(await submit('lab',{input:labInput}));
    assert.equal(editedPromptLab.exitCode,0,JSON.stringify(editedPromptLab));
    assert.equal(editedPromptLab.result.results[0].run.outcomes.rust.reused,true);

    const exportFile=join(sibling,'examples','flows','parcel.n8n.json');
    const movedExport=exportFile+'.saved';
    await rename(exportFile,movedExport);
    try {
      await writeFile(config,source.replace(host,'http://127.0.0.1:1'));
      const snapshotLab=await finish(await submit('lab',{input:labInput}));
      assert.equal(snapshotLab.exitCode,0,JSON.stringify(snapshotLab));
      const result=snapshotLab.result.results[0].run.outcomes.rust;
      assert.equal(result.reused,true);
      assert.equal(result.revision,labRun.result.results[0].run.outcomes.rust.revision);
      assert.equal(requests,3);
      assert.equal(downloads,2);
    } finally {
      await rename(movedExport,exportFile);
    }

    await writeFile(config,source.replace('Parcel check','Reloaded project'));
    assert.ok((await (await request('/api/config',{cookie:cookieA})).json()).flows.some(flow => flow.label==='Reloaded project'));
    const manifest=await readFile(join(description.output,'manifest.json'));
    await writeFile(config,source.replace('schema = 1','schema = 2'));
    assert.equal((await request('/api/config',{cookie:cookieA})).status,422);
    assert.equal((await request('/api/jobs',{cookie:cookieA,body:{action:'compile',flow:'parcel'}})).status,422);
    for (const [fixture,status] of [['valid',200],['duplicate',422],['escape',422],['sync',422]]) {
      const fixtureText=(await readFile(join(root,'examples','project-fixtures',fixture+'.toml'),'utf8'))
        .replaceAll('"flows','"examples/flows').replace('"cases"','"examples/conformance/cases"');
      await writeFile(config,fixtureText);
      assert.equal((await request('/api/config',{cookie:cookieA})).status,status,fixture);
    }
    assert.deepEqual(await readFile(join(description.output,'manifest.json')),manifest);
  } finally {
    for (const socket of clients) socket.close();
    if (child) { child.kill(); await closed; }
    hosted.closeAllConnections();
    hosted.close();
    await rm(temp,{recursive:true,force:true,maxRetries:4});
  }
});
