import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import crypto from 'node:crypto';
import http from 'node:http';
import {once} from 'node:events';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import { createRequire } from 'node:module';
import { patchAgentHost, patchLocalRuntime } from './patch.mjs';
import { BundlePatch } from './bundle-patch.mjs';
import { install, check, verify, recheck } from './install.mjs';
import { catalogEntry } from './catalog.mjs';
import { BinaryReader } from './vendor.bundle.mjs';
import { loadCursorAdapter } from './adapter-runtime.mjs';
import { workbench, topologyWorkbench } from './workbench.fixture.mjs';
import { hostControl, localControl } from './control.fixture.mjs';
import {patchHostControl} from './control-patch.mjs';
import {exposeHostSearch} from './search-patch.mjs';
const require = createRequire(import.meta.url);

test('discovery checks only the configured model in declared data lists', () => {
  const {hasDiscoveredModel}=require('./route.cjs');
  const value={inventory:{entries:[{identity:{id:'chosen'}},{identity:{id:'other'}}]}};
  const lists=[{path:['inventory','entries'], id:['identity','id']}];
  assert.ok(hasDiscoveredModel(value,'chosen',lists));
  assert.equal(hasDiscoveredModel(value,'missing',lists),false);
  assert.ok(hasDiscoveredModel({allModelIds:['chosen']},'chosen'));
  Object.defineProperty(value,'trap',{get(){throw Error('unexpected accessor execution')}});
  assert.equal(hasDiscoveredModel(value,'chosen',[{path:['trap'],id:[]}]),false);
  assert.throws(()=>hasDiscoveredModel(value,'chosen',[{path:'inventory',id:[]}]),/modelDiscoveryLists/);
});
const {
  route
} = require('./route.cjs');
const searchModule = `71(module,exports,load){"use strict";function search(client,options){if((function(){return this})()!==undefined)throw Error('strict mode lost');return async(ctx,args,call)=>{const result=await client.runWebSearch({searchTerm:args.searchTerm,modelId:options.modelId,callSignature:undefined},{signal:ctx.signal});return {answer:result.answer,documents:result.documents.map(d=>d)}}}}`;
const controlChunk = `exports.id=900;exports.ids=[900];exports.modules={${hostControl},${searchModule}};`;
const host = `const modules={73(module,exports,load){class Adapter {constructor(client){this.client=client;this.mintLlmGatewayCredential=null;}run(t){return this.client.run(t);}}
class Router {async run(t){log('Selected Agent Host turn runtime');return 'official';}} globalThis.Router=Router;
function createRouter(network,privateInference){const create=()=>{const options={runtimeCapabilities:network.runtimeCapabilities,privateInference};return new Router(network.agentClient,options)};return create()};globalThis.createRouter=createRouter;
function unrelated(){class Router{}return new Router}
function nativeLazyImport(){return Promise.all([load.e(11),load.e(900)]).then(load.bind(load,72))}
}};
const cache={};function __webpack_require__(id){if(!cache[id]){const out={};modules[id]({},out,__webpack_require__);cache[id]=out;}return cache[id]}
__webpack_require__.d=(out,entries)=>{for(const [key,get]of Object.entries(entries))Object.defineProperty(out,key,{get})};
__webpack_require__.e=async id=>{globalThis.loadedChunks?.push(id);if(id===900)Object.assign(modules,globalThis.controlModules)};
__webpack_require__(73);globalThis.loadNativeControl=()=>__webpack_require__.e(900);`;
const hostControlLocation = {moduleId:72,searchModuleId:71,chunkIds:[11,900]};
function patchedHost(source, bridge) {
  const patch = new BundlePatch(source);
  patchAgentHost(patch, bridge, {...hostControlLocation, runtimeImport:'../../cursor-local-agent-runtime/dist/main.js'})(hostControlLocation.searchModuleId);
  return patch.apply();
}
function registerControl(sandbox) {
  const patch = new BundlePatch(`globalThis.controlModules={${hostControl},${searchModule}};`);
  patchHostControl(patch);
  exposeHostSearch(patch);
  vm.runInNewContext(patch.apply(), sandbox);
}
const inlineHost = host.replace('const modules={73', `const modules={${hostControl},${searchModule},73`);
const groupedFactories = '12(e,t,r){r.d(t,{LocalAgentClient:()=>FixtureClient,buildBottlerocketPickerModels:()=>picker,fetchLocalProviderModels:()=>refresh});}';
const splitFactories = '81(e,t,r){r.d(t,{LocalAgentClient:()=>FixtureClient});},63:(m,exports,load)=>{load.d(exports,{"buildBottlerocketPickerModels":()=>picker});},25:function(e,t,r){r.d(t,{fetchLocalProviderModels:()=>refresh});}';
const runtime = `(()=>{class Model{constructor(p){Object.assign(this,p)}static fromBinary(p){return p}static fromJson(p){return new Model(p)}toJson(){return {...this}}toBinary(){return new Uint8Array([1])}}${localControl};
function taskModels(o){const provider=o.localProvider;return {parentRequestedModelName:o.modelId,subagentModels:[],requireServerSideSubagent:false,getTaskToolConfig:id=>({id,provider})}}
function providerSearch(config){return async(ctx,args)=>({answer:await request({path:"/responses",input:args.searchTerm}),documents:[]})}
function tools(options){return {webSearch:providerSearch({modelId:options.modelId})}}
const picker=models=>models.map(m=>new Model(m));
const refresh=async endpoint=>({allModelIds:(await (await endpoint.fetchImpl(endpoint.baseUrl+'/models')).json()).data.map(m=>m.id)});
class FixtureClient extends Client {
  async run(turn) {
    super.run(turn);
    const endpoint=this.options.localProvider.endpoints[0];
    const result=await fetch(endpoint.baseUrl+'/chat/completions',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({model:turn.modelDetails.modelId})});
    return (await result.json()).choices[0].message.content;
  }
}
const modules={${groupedFactories},34(e,t,r){r.d(t,{Type:()=>Model});},97(e,t,r){const unrelated={fetchLocalProviderModels:()=>null};{const r={d(){}};r.d(t,{LocalAgentClient:()=>null});}}};
function __webpack_require__(id){const out={};modules[id]({},out,__webpack_require__);return out}
__webpack_require__.d=(out,entries)=>{for(const [key,get] of Object.entries(entries))Object.defineProperty(out,key,{get})};
const __webpack_exports__={};(()=>{const p=__webpack_require__(34);function decode(input){return p.Type.fromBinary(input.defaultModel)}})();
const __webpack_export_target__=exports;Object.assign(__webpack_export_target__,__webpack_exports__);})();`;
function temp(t) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'byok-native-'));
  t.after(() => fs.rmSync(directory, {
    recursive: true,
    force: true
  }));
  return directory;
}
function model(id, parameters = []) {
  return {
    modelId: id,
    parameters,
    clone() {
      return model(this.modelId, this.parameters.map(p => ({
        ...p
      })));
    }
  };
}
test('routing uses the real model family, preserves parameters and leaves official models alone', async t => {
  const directory = temp(t),
    config = path.join(directory, 'connection.json');
  fs.writeFileSync(config, JSON.stringify({
    enabled: true,
    baseUrl: 'http://127.0.0.1:1/__byok-native__',
    apiKey: 'test-key'
  }));
  const savedFetch = globalThis.fetch;
  let fetches = 0,
    options, contextWindowTokens = 500000, refreshes = 0;
  let serviceTiers = ['priority','ultrafast'];
  t.after(() => {
    globalThis.fetch = savedFetch;
  });
  globalThis.fetch = async (url, init) => {
    fetches++;
    assert.match(url, /byok%3Aaccount-a/);
    assert.equal(init.headers.Authorization, 'Bearer test-key');
    assert.deepEqual(JSON.parse(init.body),{method:'select',id:'byok:account-a'});
    return Response.json({model:{id:'byok:account-a',
      modelId: 'gpt-5.4', contextWindowTokens, reasoningEfforts:['low','high'], supportsFast:true, serviceTiers
    }});
  };
  const native = {
    __byokRefreshModels: async endpoint => { refreshes++; assert.match(endpoint.baseUrl,/byok%3Aaccount-a\/v1$/); return {allModelIds:['gpt-5.4']}; },
    __byokCreateModelDetails: model,
    __byokLocalAgentClient: () => class {
      constructor(value) {
        options = value;
      }
    }
  };
  const turn = {
    ctx: {
      signal: new AbortController().signal
    },
    modelDetails: model('byok:account-a'),
    runOptions: {
      requestedModel: model('byok:account-a', [{
        id: 'context',
        value: '200000'
      }, {
        id: 'reasoning',
        value: 'high'
      }])
    }
  };
  const officialSearch=async()=>({answer:'native',documents:[]});
  const routed = await route(turn, () => native, () => 2, id=>{assert.equal(id,'gpt-5.4');return officialSearch;}, config);
  assert.equal(refreshes, 1, 'refresh the native metadata cache at every Run');
  assert.equal(routed.details.modelId, 'gpt-5.4');
  assert.equal(routed.options.requestedModel.modelId, 'gpt-5.4');
  assert.deepEqual(routed.options.requestedModel.parameters, [{id:'reasoning',value:'high'},{id:'context',value:'500000'}]);
  assert.equal(turn.runOptions.requestedModel.parameters[0].value, '200000');
  assert.equal(turn.modelDetails.modelId, 'byok:account-a');
  assert.equal(turn.runOptions.requestedModel.modelId, 'byok:account-a');
  assert.match(options.localProvider.endpoints[0].baseUrl, /byok%3Aaccount-a\/v1$/);
  assert.equal(options.privacyMode, 2);
  assert.equal(options.localProvider.__byokWebSearch, officialSearch);
  assert.equal(options.customHeaders['x-byok-reasoning-effort'],'high');
  assert.equal(await route({
    ...turn,
    runOptions: {
      requestedModel: model('gpt-5.4')
    }
  }, () => {
    throw Error('should not load native');
  }, () => 2, undefined, config), undefined);
  assert.equal(fetches, 1);
  for (const value of ['true', 'false']) {
    turn.runOptions.requestedModel.parameters.push({id:'fast',value});
    const next = await route(turn, () => native, () => 2, undefined, config);
    assert.equal(options.customHeaders['x-byok-fast'], value);
    assert.equal(next.options.requestedModel.parameters.find(p=>p.id==='fast').value, value);
    assert.equal(turn.runOptions.requestedModel.parameters.pop().value, value);
  }
  turn.runOptions.requestedModel.parameters[0].value = '200k';
  for (const [id, value, expected] of [
    ['speed','fast','true'],
    ['service_tier','default','false'],
    ['service_tier','priority','true'],
    ['service_tier','ultrafast','ultrafast'],
  ]) {
    turn.runOptions.requestedModel.parameters.push({id,value});
    await route(turn, () => native, () => 2, undefined, config);
    assert.equal(options.customHeaders['x-byok-fast'], expected);
    turn.runOptions.requestedModel.parameters.pop();
  }
  turn.runOptions.requestedModel.parameters.push({id:'service_tier',value:'ultrafast'});
  serviceTiers = ['priority'];
  await assert.rejects(route(turn, () => native, () => 2, undefined, config), /Ultrafast is unavailable/);
  turn.runOptions.requestedModel.parameters.pop();
  for (const count of [200000, 500000, 1000000]) {
    contextWindowTokens = count;
    const next = await route(turn, () => native, () => 2, undefined, config);
    assert.equal(next.options.requestedModel.parameters.find(p=>p.id==='context').value,String(count));
  }
  contextWindowTokens = null;
  const reset = await route(turn, () => native, () => 2, undefined, config);
  assert.deepEqual(reset.options.requestedModel.parameters,[{id:'reasoning',value:'high'}]);
  contextWindowTokens = '200k';
  await assert.rejects(route(turn, () => native, () => 2, undefined, config), /完整 token/);
  fs.writeFileSync(config, JSON.stringify({
    enabled: false
  }));
  await assert.rejects(route(turn, () => native, () => 2, undefined, config), /接管未开启/);
});
test('provider reasoning and context metadata retain native routing and default variants', () => {
  class Entry { constructor(value){this.value=value;} toJson(){return structuredClone(this.value);} static fromJson(value){return new Entry(value);} }
  const source = new Entry({name:'gpt-6.1-sol',clientDisplayName:'GPT',supportsThinking:false,parameterDefinitions:[],variants:[]});
  const result = catalogEntry(source,{cursorId:'byok:account',source:'Codex',contextLength:1000000,reasoningEfforts:['low','high','xhigh'],defaultReasoningEffort:'high'}).toJson();
  assert.equal(result.name,'byok:account');assert.equal(result.contextTokenLimit,1000000);
  assert.deepEqual(result.parameterDefinitions[0].parameterType.enumParameter.values.map(v=>v.value),['low','high','xhigh']);
  assert.equal(result.variants.find(v=>v.isDefaultNonMaxConfig).parameterValues[0].value,'high');
  assert.ok(result.variants.every(v=>v.legacySlug==='byok:account'));
  assert.equal(source.toJson().supportsThinking,false);
});
test('Fast is a native per-conversation option alongside reasoning, with standard as default', () => {
  class Entry { constructor(value){this.value=value;} toJson(){return structuredClone(this.value);} static fromJson(value){return new Entry(value);} }
  const source = new Entry({clientDisplayName:'GPT',parameterDefinitions:[],variants:[]});
  const metadata = {cursorId:'byok:codex',source:'Codex',reasoningEfforts:['low','high'],defaultReasoningEffort:'high',supportsFast:true};
  const result = catalogEntry(source, metadata).toJson();
  assert.deepEqual(result.parameterDefinitions.find(p=>p.id==='fast').parameterType, {booleanParameter:{values:[{value:'false',displayName:'Off'},{value:'true',displayName:'On'}]}});
  assert.equal(result.variants.length,4);
  for (const effort of ['low','high']) for (const fast of ['false','true']) {
    const matches = result.variants.filter(v=>v.parameterValues.some(p=>p.id==='reasoning'&&p.value===effort)&&v.parameterValues.some(p=>p.id==='fast'&&p.value===fast));
    assert.equal(matches.length,1);
    assert.equal(matches[0].legacySlug,'byok:codex');
    assert.equal(matches[0].isDefaultNonMaxConfig,effort==='high'&&fast==='false');
    assert.equal(matches[0].displayName.endsWith(' Fast'),fast==='true');
  }
  assert.equal(catalogEntry(source,{...metadata,supportsFast:false}).toJson().parameterDefinitions.some(p=>p.id==='fast'),false);
  assert.equal(source.toJson().parameterDefinitions.length,0);
});

test('account service tiers replace native speed options and preserve reasoning variants', () => {
  class Entry { constructor(value){this.value=value;} toJson(){return structuredClone(this.value);} static fromJson(value){return new Entry(value);} }
  const source = new Entry({clientDisplayName:'GPT',parameterDefinitions:[{id:'fast'}],variants:[
    {parameterValues:[{id:'fast',value:'false'}],isDefaultNonMaxConfig:true},
    {parameterValues:[{id:'fast',value:'true'}]},
  ]});
  for (const tiers of [[], ['priority'], ['priority','ultrafast']]) {
    const entry = catalogEntry(source, {cursorId:'byok:test', serviceTiers:tiers, reasoningEfforts:['low','high']}).toJson();
    const speeds = entry.parameterDefinitions.find(p=>p.id==='service_tier');
    assert.deepEqual(speeds?.parameterType.enumParameter.values.map(v=>v.value) ?? [],
      tiers.length ? ['default',...tiers] : []);
    assert.equal(entry.parameterDefinitions.some(p=>p.id==='fast' || p.id==='speed'),false);
    for (const tier of tiers) {
      const variant = entry.variants.find(v=>v.parameterValues.some(p=>p.id==='reasoning' && p.value==='high')
        && v.parameterValues.some(p=>p.id==='service_tier' && p.value===tier));
      assert.ok(variant, `High reasoning with ${tier}`);
    }
    assert.equal(entry.variants.length,2*(1+tiers.length));
    assert.equal(entry.variants.filter(v=>v.isDefaultNonMaxConfig).length,1);
  }
});

test('native router retains every host-owned state object and callback', async () => {
  let received;
  const sandbox = {
    log() {},
    loadedChunks: [],
    require: () => ({
      run: async (turn,load,privacy,search,loadControl,invoke) => {
        assert.equal(typeof await loadControl(), 'function');
        return invoke({
          client: {
            run(t) {
              received = t;
              return 'native';
            }
          },
          details: {
            modelId: 'grok-4.6'
          },
          options: {}
        },turn);
      }
    })
  };
  registerControl(sandbox);
  vm.runInNewContext(patchedHost(host, '/test/route.cjs'), sandbox);
  const turn = Object.fromEntries(['ctx', 'conversationState', 'action', 'resources', 'blobStore', 'conversationActionManager', 'checkpointHandler', 'interactionListener', 'mcpTools'].map(k => [k, {}]));
  turn.modelDetails={modelId:'byok:test'};
  turn.runOptions={};
  assert.equal(await new sandbox.Router().run({...turn,modelDetails:{modelId:'official'}}),'official');
  assert.deepEqual(sandbox.loadedChunks,[],'ordinary native turns do not load the BYOK control factory');
  assert.equal(await new sandbox.Router().run(turn), 'native');
  assert.deepEqual(sandbox.loadedChunks, [11,900]);
  for (const key of Object.keys(turn).filter(key=>!['modelDetails','runOptions'].includes(key))) assert.equal(received[key], turn[key]);
});

test('each patched Host router retains its own authenticated search client', async () => {
  const sandbox={log(){},require:()=>({})};
  registerControl(sandbox);
  vm.runInNewContext(patchedHost(host,'/test/route.cjs'),sandbox);
  await sandbox.loadNativeControl();
  const ctx={signal:new AbortController().signal};
  const routers=['account-a','account-b'].map(account=>sandbox.createRouter({managedAgentToolsClient:{runWebSearch:async(query,options)=>{assert.equal(query.modelId,'grok-4.6');assert.equal(options.signal,ctx.signal);return {answer:account,documents:[]};}}}));
  const results=await Promise.all(routers.map(router=>router.__byokCreateWebSearch('grok-4.6')(ctx,{searchTerm:'query'},{})));
  assert.deepEqual(results.map(r=>r.answer),['account-a','account-b']);
  assert.equal(sandbox.createRouter({}).__byokCreateWebSearch('grok-4.6'),undefined);
  assert.equal(sandbox.createRouter({managedAgentToolsClient:{}},{enabled:true}).__byokCreateWebSearch('grok-4.6'),undefined);
});

for (const shadow of ['local', 'parameter']) test(`Host control and search use the module loader despite ${shadow} shadowing`, async () => {
  const shadowed = host
    .replace('async run(t){', shadow === 'local'
      ? 'async run(t){const load=null,_byokRequire=null,_byokRequire2=null;'
      : 'async run(load){const _byokRequire=null,_byokRequire2=null;')
    .replace('function createRouter(network,privateInference){', 'function createRouter(network,privateInference){const load=null,_byokRequire=null,_byokRequire2=null;');
  const sandbox = {
    log(){}, loadedChunks:[],
    require:()=>({run:async(turn,load,privacy,search,loadControl)=>{
      const factory=await loadControl();
      const control=factory({},()=>{},'generation',2,()=>{});
      control.push('steer');
      assert.equal(control.receiver.action.action,'steer');
      return 'native';
    }}),
  };
  registerControl(sandbox);
  vm.runInNewContext(patchedHost(shadowed,'/test/route.cjs'),sandbox);
  assert.equal(await new sandbox.Router().run({modelDetails:{modelId:'byok:fixture'},runOptions:{}}),'native');
  assert.deepEqual(sandbox.loadedChunks,[11,900]);
  const router=sandbox.createRouter({managedAgentToolsClient:{runWebSearch:async()=>({answer:'native search',documents:[]})}});
  assert.equal((await router.__byokCreateWebSearch('gpt-5.4')({signal:new AbortController().signal},{searchTerm:'query'},{})).answer,'native search');
});
for (const [boundary, candidateWorkbench] of [['combined',workbench],['topology',topologyWorkbench]])
test(`driver ${boundary} installation is idempotent, reversible and never restores an old version over an update`, async t => {
  const workbench=candidateWorkbench;
  const directory = temp(t),
    app = path.join(directory, 'app'),
    data = path.join(directory, 'data');
  const files = ['extensions/cursor-agent-host/dist/main.js', 'extensions/cursor-local-agent-runtime/dist/main.js', 'out/vs/workbench/workbench.desktop.main.js','extensions/cursor-agent-host/dist/900.js'];
  files.forEach((f, i) => {
    fs.mkdirSync(path.dirname(path.join(app, f)), {
      recursive: true
    });
    fs.writeFileSync(path.join(app, f), [host, runtime, workbench, controlChunk][i]);
  });
  fs.writeFileSync(path.join(app, 'product.json'), JSON.stringify({
    version: 'test',
    commit: 'test',
    checksums: {'vs/workbench/workbench.desktop.main.js':'original-checksum'}
  }));
  const dependency = path.join(app, 'extensions/cursor-agent-host/dist/11.js');
  fs.writeFileSync(dependency,'// unmodified route dependency');
  const originalProduct = fs.readFileSync(path.join(app, 'product.json'), 'utf8');
  const checked = await check(app, data);
  assert.equal(checked.files.length, 6);
  assert.equal(fs.existsSync(data), false, 'preflight must not write a backup or installation');
  for(const [i,file] of files.entries()) assert.equal(fs.readFileSync(path.join(app,file),'utf8'),[host,runtime,workbench,controlChunk][i]);
  const enable = (revision = 'test-revision') => install(app, data, false, revision);
  const first = enable();
  assert.equal(first.changed, true);
  assert.equal(first.cached, false);
  assert.deepEqual(verify(app, data), checked);
  assert.notDeepEqual(first.activeCheck.files, checked.files);
  const unrelated = path.join(app, 'extensions/cursor-agent-host/dist/765.js');
  fs.writeFileSync(unrelated, '// another feature');
  assert.deepEqual(await recheck(app, data), first.activeCheck);
  fs.writeFileSync(unrelated, controlChunk);
  await assert.rejects(recheck(app, data), /control bundle/);
  fs.unlinkSync(unrelated);
  fs.writeFileSync(dependency, '// changed dependency');
  await assert.rejects(recheck(app, data), /dependency changed/);
  fs.writeFileSync(dependency, '// unmodified route dependency');
  assert.match(fs.readFileSync(path.join(app, files[3]),'utf8'),/__byokControl/);
  const context = {fn:()=>Symbol('aiService')};
  vm.runInNewContext(fs.readFileSync(path.join(app, files[2]), 'utf8'), context);
  assert.equal(new context.HostEnablement(false,false,true).isCursorAgentHostEnabled(),true);
  assert.equal(new context.HostEnablement(true,true,false).isCursorAgentHostEnabled(),false);
  const service = new context.ComposerService();
  Object.assign(service, {saved:[],globalModel:{modelName:'default'},
    aiService:{aiClient:async()=>({getDefaultModel:async()=>({model:'byok:packaged'})})},
    modelConfigService:{getAvailableDefaultModels:()=>[{name:'byok:packaged'}]},
    _notificationService:{error:message=>assert.fail(message)},
  });
  assert.equal((await service.createComposerImpl()).modelConfig.modelName, 'byok:packaged');
  assert.equal(JSON.parse(fs.readFileSync(path.join(app, 'product.json'))).checksums['vs/workbench/workbench.desktop.main.js'], crypto.createHash('sha256').update(fs.readFileSync(path.join(app, files[2]))).digest('base64').replace(/=+$/, ''));
  const repeated = enable();
  assert.equal(repeated.changed, false);
  assert.equal(repeated.cached, true);
  assert.throws(() => install(app, path.join(directory, 'another-owner')), /unrecognized BYOK patch/);
  assert.equal(install(app, data, true).restored, true);
  assert.equal(fs.readFileSync(path.join(app, files[0]), 'utf8'), host);
  assert.equal(fs.readFileSync(path.join(app, files[2]), 'utf8'), workbench);
  assert.equal(fs.readFileSync(path.join(app, files[3]), 'utf8'), controlChunk);
  assert.equal(enable().cached, true, 'reuse output after a clean restore');
  assert.deepEqual(verify(app, data), checked);
  const refreshed = enable('updated-installer');
  assert.equal(refreshed.cached, false, 'installer changes invalidate previous output');
  assert.equal(refreshed.changed, false);
  install(app, data, true);
  const cacheFile = path.join(data, 'installations',
    crypto.createHash('sha256').update(fs.realpathSync(app)).digest('hex'), 'native-bundles.json');
  const damaged = JSON.parse(fs.readFileSync(cacheFile, 'utf8'));
  damaged.files[0].source = 'incorrect cached output';
  fs.writeFileSync(cacheFile, JSON.stringify(damaged));
  assert.equal(enable('updated-installer').cached, false);
  assert.deepEqual(verify(app, data), checked);
  install(app, data, true);
  // A missing or ambiguous control bundle fails before any installed file is changed.
  fs.writeFileSync(path.join(app, files[3]),'exports.modules={};');
  assert.throws(()=>enable('updated-installer'),/control bundle/);
  assert.equal(fs.readFileSync(path.join(app, files[0]),'utf8'),host);
  fs.writeFileSync(path.join(app, files[3]),controlChunk);
  const duplicate=path.join(app,'extensions/cursor-agent-host/dist/901.js');
  fs.writeFileSync(duplicate,controlChunk);
  assert.throws(()=>enable('updated-installer'),/control bundle/);
  fs.unlinkSync(duplicate);
  assert.equal(fs.readFileSync(path.join(app, 'product.json'), 'utf8'), originalProduct);
  assert.equal(enable('updated-installer').cached, true);
  fs.writeFileSync(path.join(app, files[0]), host + '\n// Updated Cursor');
  fs.writeFileSync(path.join(app, files[3]),controlChunk+'\n// Updated control chunk');
  install(app, data, true);
  assert.equal(fs.readFileSync(path.join(app, files[0]), 'utf8'), host + '\n// Updated Cursor');
  assert.equal(fs.readFileSync(path.join(app, files[3]), 'utf8'), controlChunk+'\n// Updated control chunk');
  assert.equal(enable('updated-installer').cached, false, 'changed native sources rebuild at the same version');
  install(app, data, true);
  fs.writeFileSync(path.join(app, files[2]), 'const unsupportedWorkbench=true;');
  assert.throws(() => install(app, data), /Agent Host enablement/);
  assert.equal(fs.readFileSync(path.join(app, files[0]), 'utf8'), host + '\n// Updated Cursor');
  fs.writeFileSync(path.join(app, files[2]), workbench);
  fs.writeFileSync(path.join(app, files[1]), 'const unsupported=true;');
  assert.throws(() => install(app, data), /native (LocalAgentClient|turn control boundary)/);
  assert.equal(fs.readFileSync(path.join(app, files[0]), 'utf8'), host + '\n// Updated Cursor');
  fs.writeFileSync(path.join(app,files[1]),runtime);
  install(app,data);
  fs.unlinkSync(path.join(app,files[3]));
  install(app,data,true);
  assert.equal(fs.existsSync(path.join(app,files[3])),false,'restore does not recreate a chunk removed by Cursor update');
});

const missingDefault = workbench.replace('async createComposerImpl(', 'async newComposerImpl(');
const missingHostSearch = controlChunk.replace('.runWebSearch(', '.newSearch(');
const missingRuntimeSearch = runtime.replace('webSearch:providerSearch', 'newSearch:providerSearch');
test('workspace identifiers measure renamed model metadata on Host and Workbench', async () => {
  const {compileStructureFeatures} = await import('./structure-features.mjs');
  const spec = {
    host:{turnContexts:['pickerOrigin'], stateNotifications:['pickerCaption']},
    workbench:{combinedAssignments:['uiModel'], topologyAssignments:['pickerEpoch'], hostQueries:['readPickerEpoch']},
  };
  const probe = compileStructureFeatures(spec);
  assert.deepEqual(probe.host('const x={pickerOrigin:1, pickerCaption:"x"}'), [true,true]);
  assert.deepEqual(probe.host('const x={spickerOrigin:1, pickerCaptionOld:"x"}'), [false,false]);
  assert.deepEqual(probe.workbench('this.pickerEpoch=2;readPickerEpoch(){return this.pickerEpoch}'),
    {combinedAssignments:0,topologyAssignments:1,hostQueries:1});
  assert.throws(()=>compileStructureFeatures({...spec,host:{...spec.host,turnContexts:['.*']}}),/turnContexts/);
});
test('the same packaged checker accepts workspace-only repairs for both historical layout changes', t => {
  const root = temp(t), app = path.join(root, 'app'), data = path.join(root, 'data');
  const installer = fileURLToPath(new URL('./install.mjs', import.meta.url));
  const sources = Object.fromEntries(['cursor-adapter.mjs','model-picker.mjs','structure.mjs'].map(name =>
    [name, fs.readFileSync(new URL('./adapter/' + name, import.meta.url), 'utf8')]));
  const run = (mode, source = sources) => spawnSync(process.execPath,
    [installer, app, data, mode, '--adapter-stdin'],
    {encoding:'utf8', input:JSON.stringify({source})});
  const write = (file, text) => {
    const target = path.join(app,file);
    fs.mkdirSync(path.dirname(target),{recursive:true});
    fs.writeFileSync(target,text);
  };
  write('extensions/cursor-agent-host/dist/main.js', host);
  write('extensions/cursor-agent-host/dist/900.js', controlChunk);
  write('extensions/cursor-agent-host/dist/11.js', '// peer');
  write('extensions/cursor-local-agent-runtime/dist/main.js', runtime);
  write('product.json', JSON.stringify({version:'fixture',commit:'fixture'}));
  const legacyHost = 'export function recognizeHostLayout({entry}) {return entry.controlPairs === 1 ? "entry" : null}';
  const legacyWorkbench = 'export function recognizeWorkbenchLayout({combinedAssignments}) {return combinedAssignments === 1 ? "combined" : null}';
  const override = (...rules) => ({...sources, 'cursor-adapter.mjs':[sources['cursor-adapter.mjs'], ...rules].join('\n')});
  write('out/vs/workbench/workbench.desktop.main.js', workbench);
  const observed = run('inspect-structure', {'cursor-adapter.mjs':'invalid draft !'});
  assert.equal(observed.status, 0, observed.stderr);
  assert.equal(JSON.parse(observed.stdout).host.chunks.controlPairs, 1);
  assert.match(run('check-adapter', override(legacyHost, legacyWorkbench)).stderr, /Host layout/);
  const hostRepair = override(legacyWorkbench);
  assert.equal(run('check-adapter', hostRepair).status, 0);
  write('out/vs/workbench/workbench.desktop.main.js', topologyWorkbench);
  assert.match(run('check-adapter', hostRepair).stderr, /Workbench layout/);
  const out = run('check-adapter');
  assert.equal(out.status, 0, out.stderr);
  assert.deepEqual(JSON.parse(out.stdout).layouts, {host:'lazy-chunk',workbench:'split'});
  assert.deepEqual(JSON.parse(out.stdout).updateRequest,{url:'https://api2.cursor.sh/updates/api/update/win32-x64-user/cursor/fixture/00000000-0000-0000-0000-000000000000/stable'});
  const customRequest = {...sources, 'cursor-adapter.mjs': sources['cursor-adapter.mjs'].replace('export function updateRequest', 'function previousRequest')
    + "\nexport function updateRequest({version}) {return {url:'https://api.cursor.com/latest',body:{version}};}"};
  const preview = run('check-adapter', customRequest);
  assert.equal(preview.status,0,preview.stderr);
  assert.deepEqual(JSON.parse(preview.stdout).updateRequest,{url:'https://api.cursor.com/latest',body:{version:'fixture'}});
  // The same declarations must control execution when actual Host keys change.
  write('out/vs/workbench/workbench.desktop.main.js', topologyWorkbench.replaceAll('_topologyEnabled','_topologyActive').replaceAll('isCursorAgentHostEnabled','getNativeHostState'));
  write('extensions/cursor-agent-host/dist/900.js',controlChunk.replaceAll('contextInjection:', 'turnInjection:').replaceAll('onInjectionStateChange','onTurnStateChange'));
  const renamed = {...sources, 'structure.mjs': sources['structure.mjs']
    .replace("['contextInjection']", "['contextInjection', 'turnInjection']")
    .replace("['onInjectionStateChange']", "['onInjectionStateChange','onTurnStateChange']")
    .replace("['_topologyEnabled']", "['_topologyEnabled','_topologyActive']")
    .replace("['isCursorAgentHostEnabled']", "['isCursorAgentHostEnabled','getNativeHostState']")};
  const renamedResult = run('check-adapter', renamed);
  assert.equal(renamedResult.status,0,renamedResult.stderr);
  assert.equal(run('install',renamed).status,0);
  const patched=fs.readFileSync(path.join(app,'extensions/cursor-agent-host/dist/900.js'),'utf8');
  assert.match(patched, /__byokControl.*turnInjection.*onTurnStateChange/);
  assert.equal(run('restore',renamed).status,0);
  write('extensions/cursor-agent-host/dist/900.js', controlChunk);
  // An editable rule can count an additional model menu key for a known layout.
  write('out/vs/workbench/workbench.desktop.main.js', topologyWorkbench + '\n;void ({"modelMenu": 1});');
  const menuRule = notation => override(
    "import {structureFeatures as base} from './structure.mjs';" +
    'export const structureFeatures = {...base,workbench:{...base.workbench,observations:' +
    JSON.stringify({menuKeys:{kind:'objectKey',names:[{name:'modelMenu', notation}]}}) + '}};',
    "export function recognizeWorkbenchLayout(facts){return facts.observations.menuKeys === 1 && facts.topologyAssignments === 1 ? 'split' : null;}"
  );
  assert.match(run('check-adapter', menuRule('bare')).stderr, /Workbench layout/);
  const draft = run('inspect-draft-structure', menuRule('quoted'));
  assert.equal(draft.status, 0, draft.stderr);
  assert.deepEqual(JSON.parse(draft.stdout).workbench.observations, {menuKeys:1});
  const withMenu = run('check-adapter', menuRule('quoted'));
  assert.equal(withMenu.status, 0, withMenu.stderr);
  assert.equal(JSON.parse(withMenu.stdout).layouts.workbench, 'split');
  // Existing user workspaces with no structure exports retain native recognition.
  const old = run('check-adapter', {...sources, 'cursor-adapter.mjs':sources['cursor-adapter.mjs'].replace("export * from './structure.mjs';", '')});
  assert.equal(old.status, 0, old.stderr);
  assert.deepEqual(JSON.parse(old.stdout).layouts, JSON.parse(out.stdout).layouts);
  write('extensions/cursor-agent-host/dist/901.js', controlChunk);
  assert.match(run('check-adapter', override('export function recognizeHostLayout(){return "lazy-chunk"}')).stderr, /one native turn control bundle/);
});
test('an edited adapter works in the packaged installer, active-install preflight and catalog RPCs', t => {
  const directory = temp(t), app = path.join(directory, 'app'), data = path.join(directory, 'data');
  const installer = fileURLToPath(new URL('./install.mjs', import.meta.url));
  const modelsSource = fs.readFileSync(new URL('./adapter/model-picker.mjs', import.meta.url), 'utf8')
    .replace('buildGatewayPickerModels', 'buildNextModelPicker')
    .replace('fetchLocalProviderModels', 'listProviderModelInventory')
    .replace('pickerArguments(model)', 'pickerArguments(model, {pickerExport})')
    .replace('return [[model]]', 'return pickerExport === "buildNextModelPicker" ? [{items:[model]}] : [[model]]')
    .replace('export const pickerEntryPath', 'export const pickerResultPath = (_,ctx) => ctx.pickerExport === "buildNextModelPicker" ? ["items",0] : [0]; export const pickerEntryPath')
    .replace("return {object:'list',data:models}", "return {inventory:{available:models}}")
    .replace('availableModels: 2', 'availableModels: 7')
    .replace('displayNameShort:model.displayName', 'displayNameShort:"Custom " + model.displayName');
  const source = {
    'cursor-adapter.mjs':fs.readFileSync(new URL('./adapter/cursor-adapter.mjs', import.meta.url), 'utf8')
      .replace('metadata.productVersion', 'metadata.release.version'),
    'model-picker.mjs':modelsSource,
    'structure.mjs':fs.readFileSync(new URL('./adapter/structure.mjs', import.meta.url), 'utf8'),
  };
  const updated = runtime.replace('buildBottlerocketPickerModels', 'buildNextModelPicker')
    .replace('fetchLocalProviderModels:', 'listProviderModelInventory:')
    .replace('models=>models.map(m=>new Model(m))', '({items})=>({items:items.map(m=>new Model(m))})')
    .replace('.data.map(m=>m.id)', '.inventory.available.map(m=>m.id)')
    .replace('return new Uint8Array([1])', 'return Buffer.from(JSON.stringify(this))');
  const files = {
    'extensions/cursor-agent-host/dist/main.js':inlineHost,
    'extensions/cursor-local-agent-runtime/dist/main.js':updated,
    'out/vs/workbench/workbench.desktop.main.js':workbench,
    'product.json':JSON.stringify({version:'fixture', commit:'example'}),
  };
  for (const [file, contents] of Object.entries(files)) {
    const target = path.join(app, file);
    fs.mkdirSync(path.dirname(target), {recursive:true});
    fs.writeFileSync(target, contents);
  }
  const model = {id:'one', cursorId:'byok:one', displayName:'One', contextLength:64000};
  const run = (mode, custom, modules = source) => spawnSync(process.execPath,
    [installer, app, data, mode, 'test-revision', ...(custom ? ['--adapter-stdin'] : [])],
    {encoding:'utf8', input:JSON.stringify({source:modules, payload:mode === 'catalog-replies' ? [model] : null})});
  assert.match(run('check-adapter', false).stderr, /Discovered model picker exports: buildNextModelPicker/);
  const reply = {method:'GetDefaultModel', value:{model:'X'}, original:[10,1,88]};
  const encode = edited => spawnSync(process.execPath, [installer, app, data, 'default-model-reply', '--adapter-stdin'], {
    encoding:'utf8', input:JSON.stringify({source:{...source,'cursor-adapter.mjs':edited}, payload:reply}),
  });
  const oldWorkspace = "export * from './model-picker.mjs'; export function readUpdate(x){return x;}";
  assert.deepEqual(JSON.parse(encode(oldWorkspace).stdout), reply.original);
  const mapped = encode(oldWorkspace + 'export function encodeDefaultModelReply({original}){return [34,...original.slice(1)]}');
  assert.equal(mapped.status, 0, mapped.stderr);
  assert.deepEqual(JSON.parse(mapped.stdout), [34,1,88]);
  const update = spawnSync(process.execPath, [installer, app, data, 'update-metadata', '--adapter-stdin'], {
    encoding:'utf8', input:JSON.stringify({source, payload:{release:{version:'3.33.23'}, url:'https://example.test/update'}}),
  });
  assert.equal(update.status, 0, update.stderr);
  assert.deepEqual(JSON.parse(update.stdout), {productVersion:'3.33.23', url:'https://example.test/update'});
  const malformed = {...source, 'cursor-adapter.mjs':source['cursor-adapter.mjs'] +
    '\nexport function encodeCatalogReply(){return [18,3,8]}'};
  assert.match(run('check-adapter', true, malformed).stderr, /encodeCatalogReply for AvailableModels/);
  // Preflight cannot infer a future request or the format of a complete upstream catalog.
  source['cursor-adapter.mjs'] += `
    modelRpcAliases['/editor.v3.ModelIndex/ListVariants'] = 'ModelQuery';
    export function modelQuery({request,models}) {
      if (!request.payload.length) throw Error('model id required');
      return [8,models.length];
    }
    export function mergeCatalogReply({upstream,local}) {
      if (upstream.length && upstream[0] !== 8) throw Error('revision required');
      return [...upstream,...local];
    }
    export function encodeCatalogReply({original}) {return [120,1,...original]}
  `;
  for (const mode of ['check-adapter', 'install', 'check-adapter', 'recheck']) {
    const out = run(mode, true);
    assert.equal(out.status, 0, mode + ': ' + out.stderr);
  }
  const out = run('catalog-replies', true);
  assert.equal(out.status, 0, out.stderr);
  const {available,usable} = JSON.parse(out.stdout);
  function readCatalog(payload) {
    const reader = new BinaryReader(Buffer.from(payload, 'base64'));
    assert.deepEqual(reader.tag(), [15,0]);
    assert.equal(reader.uint32(), 1);
    return reader;
  }
  const menu = readCatalog(available);
  assert.deepEqual(menu.tag(), [1,2]);
  assert.equal(menu.string(), model.cursorId);
  assert.deepEqual(menu.tag(), [7,2]);
  assert.equal(JSON.parse(Buffer.from(menu.bytes())).name, model.cursorId);
  const details = readCatalog(usable);
  assert.deepEqual(details.tag(), [1,2]);
  assert.equal(JSON.parse(Buffer.from(details.bytes())).displayNameShort, 'Custom One');
  assert.match(run('catalog-replies', true, malformed).stderr, /encodeCatalogReply for AvailableModels/);
  assert.equal(run('restore', false).status, 0);
  for (const [file, original] of Object.entries(files)) assert.equal(fs.readFileSync(path.join(app,file), 'utf8'), original);
});
test('missing and ambiguous native factory exports fail preflight', () => {
  const missing = splitFactories.replace('fetchLocalProviderModels:', 'otherExport:');
  const duplicate = splitFactories + ',27(e,t,r){r.d(t,{fetchLocalProviderModels:()=>refresh});}';
  for (const exports of [missing, duplicate]) {
    assert.throws(() => patchLocalRuntime(runtime.replace(groupedFactories, exports), 'bridge', 'search'), /fetchLocalProviderModels/);
  }
  const noPicker = runtime.replace('buildBottlerocketPickerModels', 'unrelatedPicker');
  assert.throws(() => patchLocalRuntime(noPicker, 'bridge', 'search'), /Missing Cursor runtime export: buildGatewayPickerModels or buildBottlerocketPickerModels/);
});
test('the gateway picker takes precedence when both picker exports exist', () => {
  const both = splitFactories + ',46(e,t,r){r.d(t,{buildGatewayPickerModels:()=>models=>models});}';
  const {core} = patchLocalRuntime(runtime.replace(groupedFactories, both), 'bridge', 'search');
  const native = {};
  vm.runInNewContext(core, {exports:native});
  const models = [{id:'gateway-model'}];
  assert.equal(native.__byokModelCatalog(models), models);
});
test('a workspace can select a renamed read-only model discovery export and retain the previous one', async () => {
  const newer = 'listProviderModelInventory';
  const older = 'fetchLocalProviderModels';
  const names = [newer, older];
  const updated = splitFactories.replace(older, newer);
  const onlyNew = runtime.replace(groupedFactories, updated);
  assert.throws(() => patchLocalRuntime(onlyNew, 'bridge', 'search'), /Discovered model discovery exports: listProviderModelInventory/);

  // When both names exist the second implementation returns a different catalog.
  const both = updated + ',26(e,t,r){r.d(t,{fetchLocalProviderModels:()=>async()=>({allModelIds:["other"]})});}';
  for (const exports of [splitFactories, updated, both]) {
    const {core} = patchLocalRuntime(runtime.replace(groupedFactories, exports), 'bridge', 'search', undefined, names);
    const native = {};
    vm.runInNewContext(core, {exports:native});
    const metadata = await native.__byokRefreshModels({
      baseUrl:'http://127.0.0.1:1/v1',
      fetchImpl:async () => Response.json({data:[{id:'chosen'}]}),
    });
    assert.deepEqual(Array.from(metadata.allModelIds), ['chosen']);
  }
  for (const candidates of [[], ['deleteProviderModels'], ['getModelCredentials'], ['LocalAgentClient'], ['buildGatewayPickerModels']]) {
    assert.throws(() => patchLocalRuntime(runtime, 'bridge', 'search', undefined, candidates), /modelDiscoveryExports/);
  }
  assert.throws(() => patchLocalRuntime(runtime, 'bridge', 'search', ['getModelCatalog'], ['getModelCatalog']), /distinct/);
});
test('a saved adapter with no discovery export uses the original model discovery function', async () => {
  const legacy = await loadCursorAdapter({
    'cursor-adapter.mjs':`export {pickerExports,catalogFields,pickerEntryPath,pickerArguments,decorateModel,modelDetails} from './menu.mjs';
      export function readUpdate(metadata){return metadata}`,
    'menu.mjs':fs.readFileSync(new URL('./adapter/model-picker.mjs', import.meta.url), 'utf8'),
  });
  try {
    assert.deepEqual(legacy.modelDiscoveryExports, ['fetchLocalProviderModels']);
    const {core} = patchLocalRuntime(runtime, 'bridge', 'search', legacy.pickerExports, legacy.modelDiscoveryExports);
    const native = {};
    vm.runInNewContext(core, {exports:native});
    const metadata = await native.__byokRefreshModels({
      baseUrl:'http://127.0.0.1:1/v1',
      fetchImpl:async () => Response.json({data:[{id:'legacy-model'}]}),
    });
    assert.deepEqual(Array.from(metadata.allModelIds), ['legacy-model']);
  } finally { legacy.dispose(); }
});
for (const [scenario, hostSource, chunkSource, runtimeSource, workbenchSource, defaultModel, webSearch] of [
  ['chunked', host, controlChunk, runtime, workbench, true, true],
  ['separate native factory modules', host, controlChunk, runtime.replace(groupedFactories, splitFactories), workbench, true, true],
  ['gateway picker export', host, controlChunk, runtime.replace('buildBottlerocketPickerModels', 'buildGatewayPickerModels'), workbench, true, true],
  ['inline', inlineHost, null, runtime, workbench, true, true],
  ['missing default model hook', host, controlChunk, runtime, missingDefault, false, true],
  ['missing Host search export', host, missingHostSearch, runtime, workbench, true, false],
  ['missing search client binding', host.replace('runtimeCapabilities:', 'newCapabilities:'), controlChunk, runtime, workbench, true, false],
  ['missing runtime search tool', host, controlChunk, missingRuntimeSearch, workbench, true, false],
  ['missing both optional hooks', host, controlChunk, missingRuntimeSearch, missingDefault, false, false],
]) {
  test(`driver ${scenario}: manual model selection survives disable and re-enable in the same Host`, async t => {
    const directory = temp(t), app = path.join(directory, 'app'), data = path.join(directory, 'data');
    const files = new Map([
      ['extensions/cursor-agent-host/dist/main.js', hostSource],
      ['extensions/cursor-local-agent-runtime/dist/main.js', runtimeSource],
      ['out/vs/workbench/workbench.desktop.main.js', workbenchSource],
      ['product.json', '{}'],
      ...(chunkSource ? [['extensions/cursor-agent-host/dist/900.js', chunkSource], ['extensions/cursor-agent-host/dist/11.js', '// peer']] : []),
    ]);
    for (const [file, source] of files) {
      fs.mkdirSync(path.dirname(path.join(app, file)), {recursive:true});
      fs.writeFileSync(path.join(app, file), source);
    }
    fs.mkdirSync(data, {recursive:true});
    fs.copyFileSync(new URL('./route.cjs', import.meta.url), path.join(data, 'route.cjs'));
    let requests = 0, invocations = 0;
    const server = http.createServer(async (req, res) => {
      requests++;
      res.writeHead(200, {'content-type':'application/json'});
      if (req.method === 'POST' && req.url === '/models/byok%3Afixture/exchange') return res.end(JSON.stringify({model:{id:'byok:fixture',modelId:'fixture-model'}}));
      if (req.method === 'GET' && req.url === '/models/byok%3Afixture/v1/models') return res.end(JSON.stringify({data:[{id:'fixture-model'}]}));
      assert.equal(req.method, 'POST');
      assert.equal(req.url, '/models/byok%3Afixture/v1/chat/completions');
      let body = '';
      for await (const chunk of req) body += chunk;
      assert.equal(JSON.parse(body).model, 'fixture-model');
      invocations++;
      res.end(JSON.stringify({choices:[{message:{content:'local reply'}}]}));
    });
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    t.after(() => { server.closeAllConnections(); server.close(); });
    const connection = enabled => fs.writeFileSync(path.join(data, 'connection.json'), JSON.stringify({enabled, baseUrl:`http://127.0.0.1:${server.address().port}`, apiKey:'fixture'}));
    const diskRequire = createRequire(path.join(app, 'extensions/cursor-agent-host/dist/main.js'));
    const sandbox = {loadedChunks:[], log(){}, require:id=>id==='vscode'
      ? {cursor:{getPrivacyModeEnum:()=>2}}
      : diskRequire(id)};
    // Loading a restored chunk really caches the original module for this Host's lifetime.
    Object.defineProperty(sandbox, 'controlModules', {get:()=>diskRequire('./900.js').modules});
    const turn = () => {
      const controller = new AbortController();
      return {
        ctx:{withCancel:()=>[{signal:controller.signal}, reason=>controller.abort(reason)]},
        conversationActionManager:{signal:new AbortController().signal, run:async()=>{}},
        modelDetails:{modelId:'byok:fixture', clone(){return {modelId:this.modelId};}},
        runOptions:{}, interactionListener:{sendUpdate:async()=>{}},
      };
    };
    connection(true);
    const checked = await check(app, data);
    assert.deepEqual(checked.capabilities, {defaultModel, webSearch});
    const installed = install(app, data, false, 'test-revision');
    assert.equal(installed.changed, true);
    assert.deepEqual(installed.capabilities, checked.capabilities);
    assert.deepEqual(verify(app, data), checked);
    if (!webSearch) {
      const hostBundle = fs.readFileSync(path.join(app, 'extensions/cursor-agent-host/dist/main.js'), 'utf8');
      assert.doesNotMatch(hostBundle, /Object\.assign\(new Router[^;]+__byokCreateWebSearch/);
      const searchOwner = chunkSource ? fs.readFileSync(path.join(app, 'extensions/cursor-agent-host/dist/900.js'), 'utf8') : hostBundle;
      assert.doesNotMatch(searchOwner, /__byokWebSearch:/);
      assert.doesNotMatch(fs.readFileSync(path.join(app, 'extensions/cursor-local-agent-runtime/dist/main.js'), 'utf8'), /search\.cjs/);
    }
    vm.runInNewContext(fs.readFileSync(path.join(app, 'extensions/cursor-agent-host/dist/main.js'), 'utf8'), sandbox);
    const router = new sandbox.Router();
    connection(false);
    install(app, data, true);
    await assert.rejects(router.run(turn()), /Cursor BYOK 接管未开启/);
    assert.deepEqual(sandbox.loadedChunks, []);
    assert.equal(requests, 0);
    assert.equal(invocations, 0);
    for (const [file, original] of files) assert.equal(fs.readFileSync(path.join(app, file), 'utf8'), original);

    const reenabled = install(app, data, false, 'test-revision');
    assert.equal(reenabled.cached, true);
    assert.deepEqual(reenabled.capabilities, checked.capabilities);
    connection(true);
    assert.equal(await router.run(turn()), 'local reply');
    assert.equal(invocations, 1);
    assert.equal(requests, 3);
    assert.deepEqual(sandbox.loadedChunks, chunkSource ? [11,900] : []);
    connection(false);
    install(app, data, true);
    await assert.rejects(router.run(turn()), /Cursor BYOK 接管未开启/);
    assert.equal(requests, 3, 'a warm Host also stops before model lookup when disabled');
    assert.deepEqual(sandbox.loadedChunks, chunkSource ? [11,900] : []);
  });
}
