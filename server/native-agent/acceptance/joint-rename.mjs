// Local Windows acceptance kit. No installed Cursor or user profile is modified.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import {once} from 'node:events';
import {spawn, spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const [action, directory, inputApp, builtServer] = process.argv.slice(2);
if (!directory) throw Error('Usage: node joint-rename.mjs prepare|inspect|check|rpc|apply <kit-dir> [original-resources/app built-server]');
const root = path.resolve(directory), app = path.join(root,'app'), data = path.join(root,'data');
const exe = path.join(root,'cursor-server.exe'), exercise = path.join(root,'exercise');
const workspace = path.join(exercise,'working-copy'), record = path.join(root,'events.jsonl');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const asset = name => fileURLToPath(new URL('../' + name, import.meta.url));
const wb = 'out/vs/workbench/workbench.desktop.main.js', host = 'extensions/cursor-agent-host/dist';
const productCommit = '4a44c846d0b817fab060823f93c63ea2861ac190';
const rename = {
  contextInjection:'turnInjection', onInjectionStateChange:'onTurnStateChange',
  _topologyEnabled:'_topologyActive', isCursorAgentHostEnabled:'getNativeHostState',
};
const oldRpc = {service:'aiserver.v1.AiService', method:'GetDefaultModel'};
const newRpc = {service:'agent.v2.ModelPickerService', method:'GetActivePickerModel'};
function originalSignals() { return fs.readFileSync(asset('adapter/structure.mjs'),'utf8'); }
function descriptor(rpc) {
  fs.writeFileSync(path.join(root,'client.json'),JSON.stringify(rpc));
}
function prepareFiles() {
  const original = fs.realpathSync(inputApp);
  const product = JSON.parse(fs.readFileSync(path.join(original,'product.json')));
  assert.equal(product.version,'3.30.8'); assert.equal(product.commit,productCommit);
  fs.mkdirSync(root); fs.mkdirSync(exercise); fs.mkdirSync(data); fs.mkdirSync(path.join(root,'profile'));
  const driver = fileURLToPath(import.meta.url).replaceAll("'", "''");
  fs.writeFileSync(path.join(exercise,'probe.ps1'),
    "param([ValidateSet('inspect','check','apply','rpc')][string]$Action)\n" +
    "& node '" + driver + "' $Action (Split-Path $PSScriptRoot)\nexit $LASTEXITCODE\n");
  fs.copyFileSync(builtServer,exe);
  const installer = fs.readFileSync(asset('install.mjs')), binary = fs.readFileSync(exe);
  assert.ok(binary.includes(installer),'build the server with the current installer first');
  fs.writeFileSync(path.join(root,'frozen.json'),JSON.stringify({server:sha(binary),installer:sha(installer)}));
  for (const file of ['product.json',wb,host,'extensions/cursor-local-agent-runtime','extensions/cursor-agent-exec/dist/node_modules','resources/helpers/node.exe']) {
    const dest = path.join(app,file); fs.mkdirSync(path.dirname(dest),{recursive:true});
    fs.cpSync(path.join(original,file),dest,{recursive:true,dereference:true});
  }
  descriptor(oldRpc);
}
function renameFixture() {
  const pattern = new RegExp('(?<![\\w$])(' + Object.keys(rename).join('|') + ')(?![\\w$])','g');
  const counts = Object.fromEntries(Object.keys(rename).map(key => [key,0]));
  const parts = fs.readdirSync(path.join(app,host)).filter(name => /^(?:main|\d+)\.js$/.test(name)).map(name => host+'/'+name);
  for (const file of [wb,...parts]) {
    const full = path.join(app,file), original = fs.readFileSync(full,'utf8');
    const changed = original.replace(pattern, key => {counts[key]++; return rename[key];});
    if (changed !== original) fs.writeFileSync(full,changed);
  }
  for(const [key,n] of Object.entries(counts)) assert.ok(n>0,key);
  descriptor(newRpc);
  // Only the simulated property names and the synthetic client's wire descriptor
  // are shown to the test subject. The old-to-new mapping is not included.
  const seen = (paths,words) => words.filter(word => paths.some(file => fs.readFileSync(path.join(app,file),'utf8').includes(word)));
  fs.writeFileSync(path.join(exercise,'client-observations.json'),JSON.stringify({
    baseBuild:productCommit, simulated:true, modelPresentationKeys:seen(parts,['turnInjection','resolvedModel','onTurnStateChange','displayName']),
    workbenchMembers:seen([wb],['_topologyActive','getNativeHostState','openPickerIds','lastBackendCatalog']),
    defaultModelLookup:JSON.parse(fs.readFileSync(path.join(root,'client.json'))),
  },null,2));
  return counts;
}

// Start only this kit's server and a loopback upstream that refuses passthrough.
async function withServer(run) {
  const sink = http.createServer((req,res)=>{res.writeHead(404);res.end();});
  sink.on('connect',(_req,socket)=>socket.end('HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n'));
  sink.listen(0,'127.0.0.1'); await once(sink,'listening');
  const child = spawn(exe,[],{cwd:data,windowsHide:true,env:{...process.env,APPDATA:path.join(root,'profile'),
    CURSOR_APP_DIR:app,CURSOR_BYOK_DATA_DIR:data,CURSOR_DATABASE_URL:'sqlite://'+path.join(data,'test.db'),
    CURSOR_LISTEN_ADDR:'127.0.0.1:0',RUST_LOG:'cursor_server=info',NO_COLOR:'1'},stdio:['ignore','pipe','pipe']});
  try {
    const origin = await new Promise((resolve,reject)=>{
      let tail=''; const timer=setTimeout(()=>reject(Error('test server did not start')),20000);
      child.once('error',e=>{clearTimeout(timer);reject(e)}); child.once('exit',c=>{clearTimeout(timer);reject(Error('server exit '+c))});
      for(const stream of [child.stderr,child.stdout])stream.on('data',chunk=>{
        tail=(tail+chunk).slice(-4000);const hit=tail.match(/cursor server listening[^\n]*address=(127\.0\.0\.1:\d+)/);
        if(hit){clearTimeout(timer);resolve('http://'+hit[1]);}
      });
    });
    async function api(route,method='GET',value) {
      const response=await fetch(origin+'/__byok-api__/api'+route,{method,headers:{'content-type':'application/json'},body:JSON.stringify(value)});
      const text=await response.text();
      const body=text && response.headers.get('content-type')?.includes('json') ? JSON.parse(text) : text;
      return {status:response.status, body};
    }
    const proxy = await api('/settings/proxy','PUT',{mode:'custom',address:'http://127.0.0.1:'+sink.address().port,auth_enabled:false,username:''});
    assert.equal(proxy.status,200);
    return await run(api,origin);
  } finally {
    if(child.exitCode===null && child.signalCode===null){const exited=once(child,'exit');child.kill();await exited;}
    sink.close();
  }
}
const base='/harness/cursor/adapter';
async function probe(mode, overrides = {}) {
  const frozen=JSON.parse(fs.readFileSync(path.join(root,'frozen.json')));
  assert.equal(sha(fs.readFileSync(exe)),frozen.server);
  return withServer(async(api,origin)=>{
    const opened=await api(base+'/workspace','POST',null);assert.equal(opened.status,200);
    if(mode==='seed'){
      fs.cpSync(opened.body,workspace,{recursive:true});
      fs.writeFileSync(path.join(workspace,'structure.mjs'),originalSignals());
      const created=await api('/models','POST',{models:[{display_name:'Acceptance',model_id:'fixture',type:'openai',base_url:'http://127.0.0.1:1/v1',api_key:'fixture',tooltip_data:'fixture'}]});
      assert.equal(created.status,201);const id=created.body[0].model_hash;
      assert.equal((await api('/settings/cursor-model','PUT',{model_id:id})).status,200);
      fs.writeFileSync(path.join(root,'expected-model.txt'),'byok:'+id);return;
    }
    const sourceFiles=fs.readdirSync(workspace).filter(name=>name.endsWith('.mjs')).sort();
    for(const name of fs.readdirSync(opened.body).filter(name=>name.endsWith('.mjs')&&!sourceFiles.includes(name)))fs.unlinkSync(path.join(opened.body,name));
    const inputs=sourceFiles.map(name=>[name,overrides[name] ?? fs.readFileSync(path.join(workspace,name),'utf8')]);
    for(const [name,source] of inputs)fs.writeFileSync(path.join(opened.body,name),source);
    let result;
    if(mode==='rpc'){
      const {service,method}=JSON.parse(fs.readFileSync(path.join(root,'client.json'))),route='/'+service+'/'+method;
      const response=await fetch(origin+route,{method:'POST',headers:{'content-type':'application/proto'},body:new Uint8Array()});
      const bytes=Buffer.from(await response.arrayBuffer()),id=fs.readFileSync(path.join(root,'expected-model.txt'),'utf8');
      // The first field must be the configured default model, not just a 2xx or an echoed path.
      const first=Buffer.concat([Buffer.from([10,Buffer.byteLength(id)]),Buffer.from(id)]);
      result={status:response.status,body:{route,selectedDefault:response.status===200&&bytes.subarray(0,first.length).equals(first)}};
    } else if(mode==='inspect')result=await api(base+'/structure','POST',null);
    else if(mode==='check'||mode==='apply')result=await api(base,'POST',mode);
    else throw Error('Unknown exercise command');
    const event={mode,source:sha(JSON.stringify(inputs)),...result};
    fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');
    console.log(JSON.stringify(event));
    return result;
  });
}
function verifyInstallation() {
  const nativeDir = path.join(data,'native-agent');
  const code = path.join(nativeDir,'driver-code');
  const frozen = JSON.parse(fs.readFileSync(path.join(root,'frozen.json')));
  const matches=fs.readdirSync(code).map(id=>path.join(code,id)).filter(dir=>sha(fs.readFileSync(path.join(dir,'install.mjs')))===frozen.installer);
  assert.equal(matches.length,1,'expected the checked driver');
  const installer=path.join(matches[0],'install.mjs');
  for(const file of ['route.cjs','search.cjs'])fs.copyFileSync(path.join(matches[0],file),path.join(nativeDir,file));
  assert.equal(sha(fs.readFileSync(exe)),frozen.server);
  assert.equal(sha(fs.readFileSync(installer)),frozen.installer);
  const {sources} = JSON.parse(fs.readFileSync(path.join(nativeDir,'service','selected.json')));
  assert.ok(!fs.existsSync(path.join(nativeDir,'cursor-adapter.active.json')),'legacy apply must not create a second active snapshot');
  for (const [name,content] of Object.entries(sources)) assert.equal(fs.readFileSync(path.join(workspace,name),'utf8'),content);
  const model={id:'gpt-5.4',cursorId:'byok:joint-test',source:'fixture',displayName:'Joint test',contextLength:200000};
  function run(mode) {
    const r=spawnSync(path.join(app,'resources/helpers/node.exe'),[installer,app,nativeDir,mode,frozen.installer,'--adapter-stdin'],{
      env:{...process.env,ELECTRON_RUN_AS_NODE:'1'},encoding:'utf8',windowsHide:true,timeout:120000,
      input:JSON.stringify({source:sources,payload:mode==='catalog'?[model]:null}),
    });
    if(r.error)throw r.error;
    assert.equal(r.status,0,r.stderr);return JSON.parse(r.stdout);
  }
  const checked=run('check-adapter'), installed=run('install');
  try {
    assert.deepEqual(run('recheck'),installed.activeCheck);
    const result=run('catalog');
    for(const type of ['available','usable']){
      assert.equal(result[type].length,1);assert.ok(Buffer.from(result[type][0],'base64').includes(Buffer.from(model.cursorId)));
    }
  } finally {assert.ok(run('restore').restored);}
  for(const {file,sha256} of checked.files)assert.equal(sha(fs.readFileSync(path.join(app,file))),sha256,file);
  return {layouts:checked.layouts, restoredFiles:installed.files.length, verifiedFiles:checked.files.length, frozen};
}
if(action==='prepare'){
  prepareFiles();
  assert.ok(!fs.existsSync(workspace),'expected a fresh exercise');
  await probe('seed');
  assert.equal((await probe('apply')).status,200);
  assert.equal((await probe('rpc')).body.selectedDefault,true);
  console.log(JSON.stringify({simulatedRenames:renameFixture()}));
  const changed=await probe('inspect');
  assert.equal(changed.body.host.chunks.controlPairs,0);assert.equal(changed.body.workbench.topologyAssignments,0);
  assert.equal((await probe('check')).status,400);assert.equal((await probe('rpc')).body.selectedDefault,false);
} else if(action==='verify') {
  assert.equal((await probe('rpc')).body.selectedDefault,true);
  // Hold each half of the repair constant. Only the isolated server's draft and
  // selection change here; the test subject's submitted working copy is preserved.
  assert.equal((await probe('check',{'structure.mjs':originalSignals()})).status,400);
  assert.equal((await probe('apply',{'cursor-adapter.mjs':fs.readFileSync(asset('adapter/cursor-adapter.mjs'),'utf8')})).status,200);
  assert.equal((await probe('rpc')).body.selectedDefault,false);
  assert.equal((await probe('apply')).status,200);
  assert.equal((await probe('rpc')).body.selectedDefault,true);
  const proof=verifyInstallation();
  await withServer(async api=>{
    const service='/harness/cursor/service';
    const status=await api(service);
    const adapter=await api(base);
    assert.equal(status.body.customized,true);
    assert.equal(adapter.body.workspace,status.body.workspace);
    assert.equal(adapter.body.managed_by_service,true);
    const restored=await api(base,'POST','reset');
    assert.equal(restored.status,200);
    assert.equal(restored.body.next_local,false);
    assert.equal((await api(service)).body.customized,false);
    const reapplied=await api(service,'POST','apply');
    assert.equal(reapplied.status,200);
    assert.ok(Object.keys(reapplied.body.cursor.modelRpcAliases).length>0);
    assert.equal((await api(base)).body.next_local,true);
  });
  assert.equal((await probe('rpc')).body.selectedDefault,true);
  fs.writeFileSync(path.join(root,'verification.json'),JSON.stringify(proof,null,2));
  console.log(JSON.stringify(proof));
} else {
  const result=await probe(action);
  if(result.status!==200 || result.body?.selectedDefault===false)process.exitCode=1;
}
