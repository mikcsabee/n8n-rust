import assert from 'node:assert/strict';
import test from 'node:test';
import {spawnSync} from 'node:child_process';
import {readFileSync, mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';

const examples=fileURLToPath(new URL('../../../examples/', import.meta.url));
const prompts=join(examples,'flows');
const recorder=fileURLToPath(new URL('../dist/record.js',import.meta.url));
const source=slug=>join(prompts,slug+'.n8n.json');
function run(slug,id,options={},success=true) {
 const file=join(examples,'conformance','cases',slug,id+'.case.json');
 const {expectedFailureNode,...scenario}=JSON.parse(readFileSync(file,'utf8'));
 const request={source:source(slug),prompts,scenario,expectedFailureNode,...options};
 const result=spawnSync(process.execPath,[recorder],{
  input:JSON.stringify(request),cwd:tmpdir(),encoding:'utf8',timeout:45000,
  env:{SystemRoot:process.env.SystemRoot,PATH:process.env.PATH,TEMP:tmpdir(),TMP:tmpdir()}
 });
 assert.ifError(result.error);
 assert.equal(result.status,success?0:1,result.stderr+' '+result.stdout);
 if(!success){assert.equal(result.stdout,''); return result.stderr;}
 const recording=JSON.parse(result.stdout);
 assert.equal(recording.flowSha256,createHash('sha256').update(readFileSync(request.source)).digest('hex'));
 assert.ok(!result.stdout.includes('local-fake'));
 return recording;
}

test('parcel defaults, override and package spelling',t=>{
 const normal=run('parcel','default',{terminal:'Check'});
 assert.equal(normal.result.output.output,true);
 assert.equal(normal.result.output.instruction,'Check whether the parcel arrived.');
 assert.deepEqual(normal.requests,[]);
 assert.equal(run('parcel','override',{allItems:true}).result.output[0].output,false);
 const dir=mkdtempSync(join(tmpdir(),'node alias '));
 t.after(()=>rmSync(dir,{recursive:true,force:true}));
 const file=join(dir,'alt.json');
 writeFileSync(file,readFileSync(source('parcel'),'utf8').replace(/n8n-nodes-base\.(booleanParse|mdprompt)/g,'n8n-nodes-rust.$1'));
 const alt=run('parcel','default',{source:file});
 assert.deepEqual(alt.result,normal.result);
 assert.notEqual(alt.flowSha256,normal.flowSha256);
});
test('callback and decision package names match legacy behavior',t=>{
 const dir=mkdtempSync(join(tmpdir(),'node alias '));
 t.after(()=>rmSync(dir,{recursive:true,force:true}));
 for(const [slug,id,node] of [['routing','express','callback'],['survey','success','openRouterDecision']]){
  const file=join(dir,slug+'.json');
  writeFileSync(file,readFileSync(source(slug),'utf8').replace('n8n-nodes-base.'+node,'n8n-nodes-rust.'+node));
  const baseline=run(slug,id);
  const packaged=run(slug,id,{source:file});
  assert.deepEqual(packaged.result,baseline.result);
  assert.deepEqual(packaged.requests,baseline.requests);
  assert.notEqual(packaged.flowSha256,baseline.flowSha256);
 }
});
test('input contract validates overrides before execution',()=>{
 const inputContract={defaults:{express:true},fields:[{name:'express',required:true,ty:'boolean'}]};
 assert.equal(run('routing','standard',{inputContract}).result.output['route-name'],'ground');
 assert.match(run('routing','standard',{inputContract,scenario:{inputs:{express:null},responses:[]}},false),/Expected boolean for express/);
});
test('both routes join after callback',()=>{
 for (const [id,route] of [['express','air'],['standard','ground']]){
  const recording=run('routing',id,{terminal:'Dispatch'});
  assert.equal(JSON.stringify(recording.result.output),JSON.stringify({'route-name':route,gen:'scheduled'}));
 }
});
test('local provider request and declared failure',()=>{
 const response=run('survey','success');
 assert.equal(response.result.output.stats.average,0.88);
 assert.equal(response.requests.length,1);
 assert.equal(response.requests[0].path,'/api/alpha/decisions');
 assert.equal(response.requests[0].body.model,'synthetic/survey');
 const failure=run('survey','failure');
 assert.deepEqual(failure.result,{error:{node:'Assess'}});
 assert.deepEqual(failure.requests,response.requests);
});
test('reject invalid scripts and false expectations',()=>{
 const bad=(scenario)=>run('survey','success',{scenario},false);
 assert.match(bad({inputs:{},responses:[]}),/count mismatch/);
 assert.match(bad({inputs:{},responses:[{path:'/wrong'}]}),/path mismatch/);
 assert.match(bad({inputs:{},responses:[{},{}]}),/count mismatch/);
 assert.match(run('parcel','default',{expectedFailureNode:'Check'},false),/Expected failure/);
});
