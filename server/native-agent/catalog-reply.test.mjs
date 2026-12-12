import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import {loadCursorAdapter} from './adapter-runtime.mjs';
import {buildCatalog} from './catalog.mjs';
import {checkCatalogMerges,checkModelQueries,defaultModelSamples} from './install.mjs';

const modules = Object.fromEntries(['cursor-adapter.mjs', 'model-picker.mjs', 'structure.mjs'].map(name =>
  [name, fs.readFileSync(new URL('./adapter/' + name, import.meta.url), 'utf8')]));
const native = {
  __byokModelCatalog: () => [new Row()],
  __byokCreateModelDetails: () => new Row(),
};
class Row {
  static fromJson() { return new Row(); }
  toJson() { return {}; }
  toBinary() { return Uint8Array.of(8, 1); }
}
const models = [{cursorId:'byok:a', id:'a', displayName:'A'}, {cursorId:'byok:b', id:'b', displayName:'B'}];
const read = base64 => [...Buffer.from(base64, 'base64')];

test('old adapter preserves both catalog protobufs and configured model order', async t => {
  const adapter = await loadCursorAdapter(modules);
  t.after(() => adapter.dispose());
  const result = buildCatalog(native, models, adapter);
  assert.deepEqual(read(result.replies.available), [
    10,6,98,121,111,107,58,97, 10,6,98,121,111,107,58,98, 18,2,8,1, 18,2,8,1,
  ]);
  assert.deepEqual(read(result.replies.usable), [10,2,8,1, 10,2,8,1]);
});

test('working copy can nest local catalog replies from native rows or original bytes', async t => {
  const source = {...modules, 'cursor-adapter.mjs':modules['cursor-adapter.mjs'] + `
    export function encodeCatalogReply({method, pickerExport, entries, original}) {
      if (pickerExport !== 'buildNextPickerModels') return original;
      if (method === 'AvailableModels') return [250,7,original.length,...original];
      if (entries.some(row => Object.keys(row).sort().join() !== 'cursorId,message')) throw Error('extra metadata');
      return entries.flatMap(row => [34,row.message.length,...row.message]);
    }`};
  const adapter = await loadCursorAdapter(source);
  t.after(() => adapter.dispose());
  const base = buildCatalog(native, models);
  assert.deepEqual(buildCatalog(native, models, adapter).replies, base.replies);
  const result = buildCatalog({...native, __byokPickerExport:'buildNextPickerModels'}, models, adapter);
  const previous = read(base.replies.available);
  assert.deepEqual(read(result.replies.available), [250,7,previous.length,...previous]);
  assert.deepEqual(read(result.replies.usable), [34,2,8,1,34,2,8,1]);
});

test('malformed catalog payloads fail with the corresponding RPC name', async () => {
  for (const invalid of ['[10,4,1]', '[0]', '[11,20]', '[256]', '[]',
    '[8, ...Array(9).fill(255), 3]', '[138,128,128,128,16,0]', '[10,128,128,128,128,16]']) {
    const source = {...modules, 'cursor-adapter.mjs':modules['cursor-adapter.mjs'] +
      `\nexport function encodeCatalogReply({method,original}) {return method === 'GetUsableModels' ? ${invalid} : original;}`};
    const adapter = await loadCursorAdapter(source);
    try {assert.throws(() => buildCatalog(native, models, adapter), /encodeCatalogReply.*GetUsableModels/);}
    finally {adapter.dispose();}
  }
});

test('preflight checks a default response on the actual alias and preserves its request', async t => {
  const alias = '/editor.v2.Directory/ResolveDefaultModel';
  const builtin = '/aiserver.v1.AiService/GetDefaultModel';
  const sample = {method:'GetDefaultModel', request:{path:builtin, payload:[10,1,88], fields:{}}, original:[]};
  const adapter = await loadCursorAdapter({...modules,
    'cursor-adapter.mjs':modules['cursor-adapter.mjs']
      .replace('modelRpcAliases = {}', `modelRpcAliases = {'${alias}':'GetDefaultModel'}`)
      .replace('encodeDefaultModelReply({original}) {', `encodeDefaultModelReply({original,request}) {
        if (request.path === '${alias}') return request.payload.length ? request.payload : [0];`)
  });
  t.after(()=>adapter.dispose());
  assert.deepEqual(defaultModelSamples(adapter,[sample]).map(s=>[s.request.path,s.encoded]),
    [[builtin,[]],[alias,[10,1,88]]]);
  assert.throws(()=>defaultModelSamples(adapter,[{...sample,request:{path:builtin,payload:[],fields:{}}}]),
    /encodeDefaultModelReply.*ResolveDefaultModel/);
});

test('catalog preflight detects a broken alias with and without an upstream reply', async () => {
  const alias = '/aiserver.v2.ModelService/GetModelDirectory';
  const {replies} = buildCatalog(native, models);
  for (const condition of ['upstream.length','!upstream.length']) {
    const adapter = await loadCursorAdapter({...modules,
      'cursor-adapter.mjs':modules['cursor-adapter.mjs'].replace('modelRpcAliases = {}',
        `modelRpcAliases = {'${alias}':'AvailableModels'}`) + `
        export function mergeCatalogReply({request, local, upstream}) {
          if (request.path === '${alias}' && ${condition}) return [0];
          return [...upstream,...local];
        }`});
    try {
      assert.throws(()=>checkCatalogMerges(adapter,replies), /mergeCatalogReply.*GetModelDirectory/);
    } finally {
      adapter.dispose();
    }
  }
});

test('custom model methods require a valid handler on each path, including an empty catalog', async () => {
  const source = modules['cursor-adapter.mjs'] + `
    modelRpcAliases['/editor.v3.ModelIndex/ListFamilies'] = 'ModelQuery';
    modelRpcAliases['/editor.v3.ModelIndex/ListVariants'] = 'ModelQuery';`;
  for (const [definition,problem] of [
    ['',/Missing modelQuery.*ListFamilies/],
    ["export function modelQuery({request}) {return request.path.endsWith('Variants') ? [0] : [8,1]}",/modelQuery.*ListVariants/],
    ['export function modelQuery({models}) {return models.length ? [8,1] : [26,1]}',/modelQuery.*ListFamilies/],
    ['export function modelQuery({models}) {return [8,models.length]}',null],
  ]) {
    const adapter = await loadCursorAdapter({...modules,'cursor-adapter.mjs': source+'\n'+definition});
    try {
      if (problem) assert.throws(()=>checkModelQueries(adapter,models),problem);
      else assert.doesNotThrow(()=>checkModelQueries(adapter,models));
    } finally {adapter.dispose();}
  }
});
