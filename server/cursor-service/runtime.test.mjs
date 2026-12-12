import test from 'node:test';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {fileURLToPath} from 'node:url';
import fs from 'node:fs';

test('one standalone service process runs edited modules and exits on host EOF', async t => {
  const runtime = fileURLToPath(new URL('./runtime.bundle.mjs', import.meta.url));
  const child = spawn(process.execPath,[runtime],{stdio:['pipe','pipe','pipe']});
  const exited=once(child,'exit');
  t.after(()=>{ if(child.exitCode===null) child.kill(); });
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]();
  async function call(req) {
    child.stdin.write(JSON.stringify(req)+'\n');
    const next=await lines.next();
    assert.equal(next.done,false);
    return JSON.parse(next.value);
  }
  const source=fs.readFileSync(new URL('./service.mjs',import.meta.url),'utf8');
  const manifest=fs.readFileSync(new URL('./byok-package.json',import.meta.url),'utf8');
  const adapter=`
    export const providerCatalog = rows => ({inventory:rows});
    export function modelQuery({request,models}) {
      if (!request.path.endsWith('ListFamilies')) throw Error('unrecognized query');
      return [8,models.length,16,request.payload[1]??0];
    }
    export const defaultModelRequestFields = {GetDefaultModel:{revision:[5,1]}};
    export function encodeDefaultModelReply({request,original}) {
      return request.fields.revision?.[0]==='2' ? [...original,56,2] : original;
    }
    export function mergeCatalogReply({request,upstream,local}) {
      if(request.path.endsWith('GetModelDirectory') && request.payload[1]===2)
        return [...upstream,26,local.length,...local];
      return [...upstream,...local];
    }
  `;
  assert.deepEqual(await call({id:1,init:{'service.mjs':source,'byok-package.json':manifest,
    'cursor-adapter.mjs':"export * from './model-picker.mjs';",'model-picker.mjs':adapter}}),{id:1,result:JSON.parse(manifest)});
  assert.deepEqual(await call({id:5,event:{type:'exchange',message:{method:'select',id:'byok:x'},models:[{id:'byok:x'}]}}),{id:5,result:{select:'byok:x'}});
  assert.deepEqual(await call({id:2,event:{type:'start'}}),{id:2,result:{ok:true}});
  assert.deepEqual(await call({id:3,event:{type:'providerCatalog',models:[{id:'chosen'}]}}),{id:3,result:{inventory:[{id:'chosen'}]}});
  const model = async (operation,payload) => (await call({id:6,event:{type:'modelAdapter',operation,payload}})).result;
  assert.deepEqual(await model('model-query',{request:{path:'/editor.v3.ModelIndex/ListFamilies',payload:[8,3]},
    models:[{id:'gpt-5.4'},{id:'other'}]}),[8,2,16,3]);
  assert.deepEqual(await model('default-model-request-fields'),{GetDefaultModel:{revision:[5,1]}});
  for (const revision of ['2','1','2']) {
    assert.deepEqual(await model('default-model-reply',{request:{fields:{revision:[revision]}},original:[8,1]}),
      revision==='2' ? [8,1,56,2] : [8,1]);
  }
  const query={path:'/aiserver.v2.ModelService/GetModelDirectory',payload:[8,2]};
  assert.equal(await model('has-catalog-merge'),true);
  assert.deepEqual(await model('merge-catalog-reply',{request:query,upstream:[8,1],local:[16,2]}),[8,1,26,2,16,2]);
  assert.deepEqual(await model('merge-catalog-reply',{request:{...query,payload:[8,1]},upstream:[8,1],local:[16,2]}),[8,1,16,2]);
  assert.deepEqual(await call({id:4,event:{type:'stop'}}),{id:4,result:{ok:true}});
  child.stdin.end();
  assert.equal((await exited)[0],0);
});

test('service code sees JSON and its own modules without ambient host APIs', async () => {
  const {loadJsonModule}=await import('./isolate.mjs');
  const module=await loadJsonModule({'service.mjs':"export function capabilities(){return [typeof process,typeof require,typeof fetch,typeof Deno]}"},'service.mjs');
  try {assert.deepEqual(module.call('capabilities',[]),Array(4).fill('undefined'));}
  finally{module.dispose();}
});
