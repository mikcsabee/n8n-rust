import test from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {mkdtemp, writeFile, rm} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';

test('unrecognized HTTP nodes and decision overrides cannot reach another listener',async t=>{
  const dir=await mkdtemp(join(tmpdir(),'denied endpoints '));
  t.after(()=>rm(dir,{recursive:true,force:true}));
  let hits=0;
  const server=createServer((req,res)=>{hits++;res.end('{}')});
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  t.after(()=>server.close());
  const baseUrl='http://127.0.0.1:'+server.address().port;
  const source=join(dir,'workflow.json');
  for(const [type,version] of [['httpRequest',4.3],['openRouterDecision',1]]){
    const nodes=[
      {name:'Start',type:'n8n-nodes-base.manualTrigger',typeVersion:1,parameters:{}},
      {name:'Inputs',type:'n8n-nodes-base.set',typeVersion:3.4,parameters:{mode:'raw',jsonOutput:'{}'}},
      {name:'Blocked',type:'n8n-nodes-base.'+type,typeVersion:version,parameters:{url:baseUrl,model:'fake',questions:{},state:{},options:{baseUrl}}}
    ];
    const next=node=>({main:[[{node,type:'main',index:0}]]});
    await writeFile(source,JSON.stringify({name:'Boundary',nodes,connections:{Start:next('Inputs'),Inputs:next('Blocked')},settings:{executionOrder:'v1'}}));
    const child=spawn(process.execPath,[fileURLToPath(new URL('../dist/record.js',import.meta.url))],{cwd:dir,timeout:45000});
    let error='';
    child.stderr.on('data',chunk=>{error+=chunk});
    child.stdin.end(JSON.stringify({source,prompts:dir,scenario:{inputs:{},responses:[]}}));
    const [exit]=await once(child,'close');
    assert.equal(exit,1,error);
    assert.match(error,type==='httpRequest'?/Unsupported reference node/:/endpoint denied/);
    assert.equal(hits,0);
  }
});