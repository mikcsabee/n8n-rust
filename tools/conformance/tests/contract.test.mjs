import test from 'node:test';
import assert from 'node:assert/strict';
import {resolveInputs} from '../dist/contract.js';

test('validate the merged item without dropping explicit nulls', () => {
  const defaults = { express: true };
  const schema = { defaults, fields: [
    {name:'express',required:true,ty:'boolean'},
    {name:'extra',required:false,ty:'number'}
  ]};
  const resolve = values => resolveInputs(defaults,values,schema);
  assert.deepEqual(resolve({extra:null}),{express:true,extra:null});
  assert.deepEqual(resolve({express:false,extra:4}),{express:false,extra:4});
  assert.throws(()=>resolve({express:null}),/boolean/);
  assert.throws(()=>resolve({bad:true}),/Unknown input/);
  assert.throws(()=>resolve({extra:'4'}),/number/);
  assert.throws(()=>resolveInputs({}, {}, schema),/defaults differ/);
});
