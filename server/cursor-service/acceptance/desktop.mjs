// Windows acceptance with an isolated Tauri identifier. Run from the repository root.
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';

const [command,destination,desktopExe,bootstrapExe,testHost,originalArg]=process.argv.slice(2);
const flow=command?.startsWith('flow-');
const originalApp=flow?testHost:originalArg;
if(!destination) throw Error('Usage: desktop.mjs prepare <new-dir> <acceptance-desktop.exe> <cursor-server.exe> <Rust lib test.exe> <Cursor resources/app>, or flow-prepare <new-dir> <acceptance-desktop.exe> <cursor-server.exe> <Cursor resources/app>. See MAINTAINING.md for probes.');
const root=path.resolve(destination), data=path.join(root,'data'), profile=path.join(root,'profile');
const application=path.join(root,'cursor-byok-desktop.exe');
const app=path.join(root,'editor/resources/app'), exercise=path.join(root,'exercise'), work=path.join(exercise,'service');
const candidate=command==='old' && process.env.BYOK_TEST_ADAPTER_WORKSPACE
  ? fs.realpathSync(process.env.BYOK_TEST_ADAPTER_WORKSPACE) : work;
const apiBase='/__byok-api__/api', service='/harness/cursor/service';
const sha=data=>crypto.createHash('sha256').update(data).digest('hex');
const read=file=>JSON.parse(fs.readFileSync(file,'utf8'));
const save=(file,value)=>fs.writeFileSync(file,JSON.stringify(value,null,2));
const env={...process.env,APPDATA:profile,WEBVIEW2_USER_DATA_FOLDER:path.join(root,'webview'),
  CURSOR_APP_DIR:app,CURSOR_BYOK_CURSOR_CONFIG_DIR:profile,CURSOR_BYOK_DATA_DIR:data,RUST_LOG:'cursor_server=info',NO_COLOR:'1'};

async function killOwned(child){
  if(child && child.exitCode===null && child.signalCode===null){const done=once(child,'exit');child.kill();await done;}
}
function alive(pid){try{process.kill(pid,0);return true;}catch{return false;}}
async function eventually(test,title,timeout=15000){
  const deadline=Date.now()+timeout;
  while(Date.now()<deadline){if(await test())return;await delay(150);}
  throw Error(title);
}
async function api(origin,route,method='GET',value){
  const res=await fetch(origin+apiBase+route,{method,headers:{'content-type':'application/json'},body:JSON.stringify(value),signal:AbortSignal.timeout(30000)});
  const text=await res.text();if(!res.ok)throw Error(method+' '+route+' ('+res.status+'): '+text.slice(0,400));
  return text?JSON.parse(text):null;
}
async function provider(port,secret){
  const calls=[];
  const server=http.createServer(async(req,res)=>{
    try {
      const uri=new URL(req.url,'http://127.0.0.1:'+server.address().port);
      assert.equal(uri.hostname,'127.0.0.1');assert.equal(Number(uri.port),server.address().port);
      assert.equal(req.method,'POST');assert.equal(uri.pathname,'/v1/chat/completions');
      assert.ok(req.headers.authorization==='Bearer '+secret);
      const chunks=[];for await(const c of req)chunks.push(c);const body=JSON.parse(Buffer.concat(chunks));
      assert.equal(body.model,'gpt-5.4');assert.equal(body.stream,true);
      const answer='native-reply-'+crypto.randomUUID();calls.push({input:JSON.stringify(body.messages),answer,model:body.model});
      res.writeHead(200,{'content-type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:answer},null],[{},'stop']])
        res.write('data: '+JSON.stringify({id:'fixture',object:'chat.completion.chunk',created:1,model:body.model,choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    }catch{res.writeHead(400,{'content-type':'application/json'});res.end('{"error":"unexpected fixture request"}');}
  });
  server.on('connect',(_req,socket)=>socket.end('HTTP/1.1 502 Local fixture has no external network\r\nConnection: close\r\n\r\n'));
  server.listen(port,'127.0.0.1');await once(server,'listening');
  return {server,port:server.address().port,calls};
}
async function prepare(){
  const binary=fs.readFileSync(desktopExe);
  assert.ok(binary.includes(Buffer.from('dev.cursorbyok.service-acceptance')),'Build with the acceptance app identifier');
  const runner=fs.readFileSync(new URL('../runtime.bundle.mjs',import.meta.url));assert.ok(binary.includes(runner));
  assert.equal(path.dirname(root),fs.realpathSync((await import('node:os')).tmpdir()));
  assert.ok(path.basename(root).startsWith('byok-native-accept-'));
  assert.equal(read(path.join(originalApp,'product.json')).commit,'4a44c846d0b817fab060823f93c63ea2861ac190');
  fs.mkdirSync(root);for(const p of [data,profile,exercise])fs.mkdirSync(p);
  fs.copyFileSync(desktopExe,application);
  if(!flow)fs.copyFileSync(testHost,path.join(root,'native-host-test.exe'));
  fs.copyFileSync(new URL('./native-turn.cjs',import.meta.url),path.join(root,'native-turn.cjs'));
  const clientFiles=['product.json','extensions/cursor-agent-exec/dist/node_modules'];
  if(!flow)clientFiles.push('resources/helpers/node.exe');
  if(!flow)clientFiles.push('extensions/cursor-agent-host/dist','extensions/cursor-local-agent-runtime','out/vs/workbench/workbench.desktop.main.js');
  for(const f of clientFiles){
    const target=path.join(app,f);fs.mkdirSync(path.dirname(target),{recursive:true});fs.cpSync(path.join(originalApp,f),target,{recursive:true,dereference:true});
  }
  if(flow){
    fs.copyFileSync(path.join(originalApp,'resources/helpers/node.exe'),path.join(root,'client-node.exe'));
    fs.cpSync(path.join(originalApp,'extensions/cursor-local-agent-runtime'),path.join(app,'extensions/fixture-model-client'),{recursive:true,dereference:true});
    // A separate, inert extension manifest advertises the hypothetical editor capability.
    fs.mkdirSync(path.join(app,'extensions/catalog-session'));
    save(path.join(app,'extensions/catalog-session/package.json'),{publisher:'fixture',name:'catalog-session',version:'3.0.0',contributes:{catalogSessions:[]}});
    fs.copyFileSync(new URL('./flow-client.cjs',import.meta.url),path.join(root,'flow-client.cjs'));
    const settings=path.join(profile,'Cursor/User/settings.json');
    fs.mkdirSync(path.dirname(settings),{recursive:true});save(settings,{'editor.fontSize':19,'http.proxy':'http://user-proxy.invalid:81'});
  }
  const secret=crypto.randomUUID(), upstream=await provider(0,secret);
  const seed=spawn(bootstrapExe,[],{cwd:root,env:{...env,CURSOR_LISTEN_ADDR:'127.0.0.1:0'},windowsHide:true,stdio:['ignore','pipe','pipe']});
  try{
    const origin=await new Promise((resolve,reject)=>{
      let logs='';const timer=setTimeout(()=>reject(Error('bootstrap timeout')),16000);
      seed.once('exit',code=>{clearTimeout(timer);reject(Error('bootstrap exited '+code));});
      for(const stream of [seed.stdout,seed.stderr])stream.on('data',c=>{logs=(logs+c).slice(-5000);const m=logs.match(/cursor server listening[^\n]*address=(127\.0\.0\.1:\d+)/);if(m){clearTimeout(timer);resolve('http://'+m[1]);}});
    });
    const port=Number(new URL(origin).port);
    await api(origin,'/settings/desktop','PUT',{silent_start:true,show_dock_icon:false});
    await api(origin,'/settings/ports','PUT',{service_port:port,proxy_port:0});
    await api(origin,'/models','POST',{models:[['Acceptance alternate','gpt-5.4-mini'],['Acceptance choice','gpt-5.4']].map(([display_name,model_id])=>({
      type:'openai',group_name:'Acceptance',display_name,model_id,openai_endpoint:'/v1/chat/completions',base_url:'http://127.0.0.1:'+upstream.port+'/v1',api_key:secret,tooltip_data:'fixture'}))});
    await api(origin,'/settings/proxy','PUT',{mode:'custom',address:'http://127.0.0.1:'+upstream.port,auth_enabled:false,username:''});
    assert.equal((await api(origin,'/settings/external-api')).enabled,false);
    save(path.join(root,'fixture.json'),{port,upstreamPort:upstream.port,secret});
    const installer=fs.readFileSync(new URL('../../native-agent/install.mjs',import.meta.url));
    assert.ok(binary.includes(installer));
    const frozen={desktop:sha(binary),installer:sha(installer),runtime:sha(runner),client:sha(fs.readFileSync(path.join(root,'native-turn.cjs')))};
    if(flow){
      for(const name of ['fixture.catalog-session','catalogSessions'])assert.ok(!binary.includes(Buffer.from(name)),'simulated client leaked into desktop');
      frozen.picker=sha(fs.readFileSync(path.join(root,'flow-client.cjs')));
      frozen.clientNode=sha(fs.readFileSync(path.join(root,'client-node.exe')));
      frozen.cursorRuntime=sha(fs.readFileSync(path.join(originalApp,'extensions/cursor-local-agent-runtime/dist/main.js')));
      assert.equal(sha(fs.readFileSync(path.join(app,'extensions/fixture-model-client/dist/main.js'))),frozen.cursorRuntime);
      frozen.fixture=sha(JSON.stringify(Object.entries(editorSnapshot()).sort()));
    }
    else{const testBin=fs.readFileSync(path.join(root,'native-host-test.exe'));assert.ok(testBin.includes(installer));frozen.hostTest=sha(testBin);}
    save(path.join(root,'frozen.json'),frozen);

  }finally{await killOwned(seed);upstream.server.close();}
  const script=fileURLToPath(import.meta.url).replaceAll("'","''");
  if(flow){
    fs.writeFileSync(path.join(exercise,'probe.ps1'),"param([ValidateSet('inspect','check','trial')][string]$Action)\n& node '"+script+"' ('flow-'+$Action) (Split-Path $PSScriptRoot)\nexit $LASTEXITCODE\n");
  }else fs.writeFileSync(path.join(exercise,'probe.ps1'),"param([ValidateSet('inspect','sample','check','trial','old')][string]$Action)\n& node '"+script+"' $Action (Split-Path $PSScriptRoot)\nexit $LASTEXITCODE\n");
}
async function desktop(run, overrides = {}){
  const fixture=read(path.join(root,'fixture.json')), frozen=read(path.join(root,'frozen.json'));
  assert.equal(sha(fs.readFileSync(application)),frozen.desktop);
  const upstream=await provider(fixture.upstreamPort,fixture.secret), origin='http://127.0.0.1:'+fixture.port;
  const child=spawn(application,['--autostart'],{cwd:root,env:{...env,...overrides},windowsHide:true,stdio:'ignore'});
  try{
    await eventually(async()=>{
      if(child.exitCode!==null)throw Error('test desktop exited '+child.exitCode);
      try{return (await api(origin,service)).workspace.startsWith(data+path.sep);}catch{return false;}
    },'isolated desktop readiness timeout');
    assert.ok((await fetch(origin+'/__byok-api__/')).ok,'desktop UI document');
    return await run(origin,upstream,child.pid,frozen,child);
  }finally{

    await killOwned(child);upstream.server.close();
  }
}
function sourceDigest(dir){
  return sha(JSON.stringify(fs.readdirSync(dir).filter(n=>n.endsWith('.mjs')||n==='byok-package.json').sort().map(n=>[n,fs.readFileSync(path.join(dir,n),'utf8')])));
}

const runtimeFile=path.join(app,'extensions/cursor-local-agent-runtime/dist/main.js');
function simulateUpdate(){
  const original=fs.readFileSync(runtimeFile,'utf8');
  const factory=/buildBottlerocketPickerModels:\(\)=>([\w$]+)/g;
  assert.equal([...original.matchAll(factory)].length,1,'unexpected picker export in base build');
  const reader='const o=lKe(await r.json());';
  assert.equal(original.split(reader).length,2,'unexpected provider catalog reader in base build');
  const discovery='fetchLocalProviderModels:()=>';
  assert.equal(original.split(discovery).length,2,'unexpected discovery export in base build');
  const updated=original.replace(factory,(_,impl)=>
    'compilePickerModelRows:()=>(catalog,options)=>{if(!Array.isArray(catalog?.candidates)||options?.surface!=="composer")throw Error("Invalid picker invocation");return {menu:{entries:'+impl+'(catalog.candidates)}}}')
    .replace(reader,'const o=lKe((await r.json())?.inventory?.available??[]);')
    .replace(discovery,'listProviderModelInventory:()=>');
  fs.writeFileSync(path.join(root,'original.js'),original);
  fs.writeFileSync(runtimeFile,updated);
  save(path.join(root,'simulation.json'),{original:sha(original),updated:sha(updated)});
  save(path.join(exercise,'observations.json'),{
    baseVersion:'3.30.8',simulated:true,
    modelPicker:{exportName:'compilePickerModelRows',observedArgs:[{candidates:[{id:'example',displayName:'Example'}]},{surface:'composer'}],
      observedResult:{menu:{entries:['native protobuf model message']}}},
    providerDiscovery:{exportName:'listProviderModelInventory',path:'GET /v1/models',sampleResponse:{inventory:{available:[{id:'example',object:'model',api_types:['chat_completions'],capabilities:{supports_streaming:true}}]}}},
    modelQuery:{AvailableModels:'The former catalog message is nested inside field 13 (length-delimited).',
      GetUsableModels:'The former catalog message is nested inside field 13 (length-delimited).',
      GetDefaultModel:'The client sends a nested message at field 5 with varint field 1 carrying a menu revision. For revision 2 it reads the selected model from string field 18. With revision 1 or absent, the old reply is required (no field 18).'},
  });
}
async function stage(mode, override){
  return desktop(async(origin,_up,pid,frozen)=>{
    if(flow && mode!=='seed' && (await api(origin,'/harness/cursor/status')).integration!=='disabled')
      await api(origin,'/harness/cursor/enabled','PUT',{enabled:false});
    const retired=await fetch(origin+'/__byok-service__/client',{method:'POST'});
    assert.equal(retired.status,410,'retired MCP endpoint must not forward any request');
    const opened=await api(origin,service+'/workspace','POST',null);
    if(mode==='seed'){
      const reference=await api(origin,service+'/reference');
      fs.mkdirSync(work);
      for(const [name,source] of Object.entries(reference)){
        assert.equal(fs.readFileSync(path.join(opened,name),'utf8'),source,'fresh workspace differs from '+name);
        fs.mkdirSync(path.dirname(path.join(work,name)),{recursive:true});
        fs.copyFileSync(path.join(opened,name),path.join(work,name));
      }
      assert.ok(reference['service.mjs'] && reference['byok.cjs'] && !reference['NATIVE.md']);
      return;
    }
    const files=fs.readdirSync(candidate).filter(n=>n.endsWith('.mjs'));
    for(const n of fs.readdirSync(opened).filter(n=>n.endsWith('.mjs')&&!files.includes(n)))fs.unlinkSync(path.join(opened,n));
    for(const n of files)fs.copyFileSync(path.join(candidate,n),path.join(opened,n));
    const declaration='byok-package.json';
    if(fs.existsSync(path.join(candidate,declaration)))fs.copyFileSync(path.join(candidate,declaration),path.join(opened,declaration));
    else fs.rmSync(path.join(opened,declaration),{force:true});
    if(fs.existsSync(path.join(candidate,'driver'))) {
      fs.cpSync(path.join(candidate,'driver'), path.join(opened,'driver'),{recursive:true});
    }
    if(override){
      const saved='control-'+crypto.randomUUID()+'.mjs';
      const entry=path.join(opened,'cursor-adapter.mjs');
      fs.renameSync(entry,path.join(opened,saved));
      fs.writeFileSync(entry,"export * from './"+saved+"';\n"+override+'\n');
    }
    if(mode==='inspect')return api(origin,'/harness/cursor/adapter/structure');
    if(mode==='sample')return {samples:await api(origin,'/harness/cursor/adapter/check-default-model','POST',{method:'GetDefaultModel',payload:[42,2,8,2]})};
    const checked=await api(origin,service,'POST','check');
    assert.equal(checked.binding,'native');
    if(mode!=='check')await api(origin,service,'POST','apply');
    return {source:sourceDigest(candidate),driver:checked.driver,desktopPid:pid,frozen};
  });
}
async function trial(mode){
  const evidence=await stage(mode);
  if(['inspect','sample','check'].includes(mode))return evidence;
  // Start a fresh host so the native RPCs are registered from the exact snapshot
  // selected by the frozen desktop. No per-user system CA or account is needed.
  const fixture=read(path.join(root,'fixture.json')),frozen=read(path.join(root,'frozen.json'));
  const executable=path.join(root,'native-host-test.exe');
  assert.equal(sha(fs.readFileSync(executable)),frozen.hostTest);
  assert.equal(sha(fs.readFileSync(path.join(root,'native-turn.cjs'))),frozen.client);
  const runtimeDigest=sha(fs.readFileSync(runtimeFile)), providerServer=await provider(fixture.upstreamPort,fixture.secret);
  const receipt=path.join(root,'native-result.json'), marker=path.join(root,'handoff.json');
  for(const old of [receipt,marker])fs.rmSync(old,{force:true});
  const handoff=mode==='recover'?{BYOK_NATIVE_ACCEPTANCE_HANDOFF:'1'}:{};
  const child=spawn(executable,['--ignored','--exact','local_app::native_conversation_acceptance::frozen_native_conversation','--nocapture'],
    {cwd:root,env:{...env,...handoff,BYOK_NATIVE_ACCEPTANCE_KIT:root,CURSOR_LISTEN_ADDR:'127.0.0.1:0'},windowsHide:true,stdio:['ignore','pipe','pipe']});
  let log='';for(const s of [child.stdout,child.stderr])s.on('data',chunk=>{log=(log+chunk).slice(-6000);});
  const timer=setTimeout(()=>child.kill(),105000);
  try{
    let proof;
    if(mode==='recover'){
      await eventually(()=>{
        if(child.exitCode!==null || child.signalCode!==null)throw Error('Host exited before recovery: '+log.slice(-2200));
        return fs.existsSync(marker);
      },'Native conversation handoff timed out',85000);
      const pending=read(marker);
      const files=pending.originals.map(file=>{
        const filename=fs.realpathSync(path.resolve(app,file.file));
        assert.ok(filename.startsWith(fs.realpathSync(app)+path.sep));
        return {...file,filename};
      });
      const changed=()=>files.filter(f=>sha(fs.readFileSync(f.filename))!==f.sha256).map(f=>f.file).sort();
      assert.ok(pending.changedFiles.length>0);
      assert.deepEqual(changed(),pending.changedFiles.sort());
      await killOwned(child);
      await eventually(()=>!alive(pending.servicePid),'orphaned service process did not exit');
      await new Promise(resolve=>providerServer.server.close(resolve));
      const detached=[];
      try{
      if(command==='driver-update'){
        for(const name of ['driver']){
          const from=path.join(data,'native-agent/service/workspace',name),to=path.join(root,'detached-'+name);
          fs.renameSync(from,to);detached.push([to,from]);
        }
      }
      await desktop(async origin=>{
        assert.deepEqual(changed(),pending.changedFiles,'expected the pending installation before disabling');
        const {chromium}=await import('../../../apps/desktop/node_modules/playwright/index.mjs');
        const browser=await chromium.launch();
        try{
          const page=await browser.newPage({locale:'zh-CN'});
          await page.route('**/*',route=>new URL(route.request().url()).origin===origin ? route.continue() : route.abort());
          await page.goto(origin+'/__byok-api__/#/settings');
          const toggle=page.getByRole('switch',{name:'Cursor 接管',exact:true});
          await eventually(async()=>await toggle.getAttribute('aria-checked')==='true','pending takeover was not visible');
          const reply=page.waitForResponse(r=>r.url()===origin+apiBase+'/harness/cursor/enabled' && r.request().method()==='PUT');
          await toggle.click();
          const disabled=await reply;
          assert.equal(disabled.request().postDataJSON().enabled,false);
          assert.equal((await disabled.json()).integration,'disabled');
          await eventually(async()=>await toggle.getAttribute('aria-checked')==='false','disabled state was not visible');
        }finally{await browser.close();}
        assert.deepEqual(changed(),[]);
        assert.equal(read(path.join(data,'native-agent/connection.json')).enabled,false);
      });
      }finally{for(const [from,to] of detached)fs.renameSync(from,to);}
      proof={...pending,originalFilesVerified:files.length,restored:true,nativeGatewayDisabled:true};
    }else{
      const [exit]=await once(child,'exit');
      assert.equal(exit,0,log.slice(-2200));assert.ok(fs.existsSync(receipt),'native test did not produce a fresh receipt');
      proof=read(receipt);
    }
    const {chat}=proof;
    const calls=providerServer.calls;
    assert.equal(calls.length,2,'expected exactly two upstream model requests');
    for(const [i,call] of calls.entries()){
      assert.equal(chat.answers[i],call.answer,'native text delta differs from upstream reply');
      assert.ok(call.input.includes(chat.prompts[i]),'prompt missing at provider');
    }
    assert.ok(calls[1].input.includes(chat.prompts[0]) && calls[1].input.includes(calls[0].answer),'second native turn lost original context');
    assert.ok(proof.restored && proof.nativeGatewayDisabled);
    assert.equal(sha(fs.readFileSync(runtimeFile)),runtimeDigest);
    assert.ok(!fs.existsSync(path.join(data,'ca/ca.key')),'test unexpectedly initialized a CA');
    assert.ok(!fs.existsSync(path.join(profile,'Cursor/User/globalStorage/state.vscdb')),'test touched account state');
    return {...evidence, selected:chat.selected,model:chat.model,nativeTurns:calls.length,checkpointSizes:chat.checkpointSizes,
      retainedHistory:true, servicePid:proof.servicePid, changedFiles:proof.changedFiles.length,
      restoredFilesChecked:proof.originalFilesVerified, stopped:true, restored:true,desktopRecovery:mode==='recover'};
  }finally{clearTimeout(timer);await killOwned(child);if(providerServer.server.listening)providerServer.server.close();}
}
async function record(mode){
  let event;
  try{event={mode,ok:true,...await trial(mode)};}
  catch(error){event={mode,ok:false,source:sourceDigest(candidate),problem:error.message.slice(0,1000)};}
  fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');console.log(JSON.stringify(event));
  return event;
}

function editorSnapshot(){
  const files={};
  function visit(dir){
    for(const e of fs.readdirSync(dir,{withFileTypes:true})){
      const file=path.join(dir,e.name);
      if(e.isDirectory())visit(file);
      else if(e.isFile())files[path.relative(app,file)]=sha(fs.readFileSync(file));
    }
  }
  visit(app);
  files['user-settings']=sha(fs.readFileSync(path.join(profile,'Cursor/User/settings.json')));
  return files;
}

async function packageTrial(){
  const evidence=await stage('apply');
  const before=editorSnapshot(), frozen=read(path.join(root,'frozen.json'));
  assert.equal(sha(JSON.stringify(Object.entries(before).sort())),frozen.fixture);
  const conn=()=>read(path.join(data,'native-agent/connection.json'));
  let orphan, stoppedKey;
  const proof=await desktop(async(origin,upstream,_pid,_frozen,host)=>{
    for(const [file,key] of [['native-turn.cjs','client'],['flow-client.cjs','picker'],['client-node.exe','clientNode']])
      assert.equal(sha(fs.readFileSync(path.join(root,file))),frozen[key]);
    assert.equal(fs.existsSync(path.join(app,'out/vs/workbench/workbench.desktop.main.js')),false);
    assert.equal(fs.existsSync(path.join(app,'resources/helpers/node.exe')),false);
    try{
      const status=await api(origin,'/harness/cursor/enabled','PUT',{enabled:true});
      assert.equal(status.integration,'enabled');assert.equal(status.ca,'not_required');
      assert.equal(status.proxy_url,null);assert.equal(status.settings_applied,false);
      orphan=status.service_pid;assert.ok(orphan && alive(orphan));
      assert.ok(conn().enabled);
      const client=spawn(path.join(root,'client-node.exe'),[path.join(root,'native-turn.cjs'),root,new URL(origin).host,'exchange'],{
        cwd:root,env:{...env,ELECTRON_RUN_AS_NODE:'1'},windowsHide:true,stdio:['ignore','pipe','pipe'],
      });
      let out='',err='';
      client.stdout.on('data',b=>out+=b);client.stderr.on('data',b=>err=(err+b).slice(-1800));
      const timer=setTimeout(()=>client.kill(),65000);
      try{const [exit]=await once(client,'exit');assert.equal(exit,0,err);}finally{clearTimeout(timer);await killOwned(client);}
      const chat=JSON.parse(out);
      assert.equal(upstream.calls.length,2);
      for(const [i,call] of upstream.calls.entries()){
        assert.equal(call.answer,chat.answers[i]);assert.ok(call.input.includes(chat.prompts[i]));
      }
      assert.ok(upstream.calls[1].input.includes(chat.prompts[0]) && upstream.calls[1].input.includes(chat.answers[0]));
      assert.deepEqual(editorSnapshot(),before);
      // Simulate losing the desktop: the authorized intent stays set, but the
      // package process must follow its parent; the next desktop renegotiates.
      stoppedKey=conn().apiKey;
      await killOwned(host);
      return {selected:chat.selected,model:chat.model,turns:chat.replies,retainedHistory:true,checkpointSizes:chat.checkpointSizes};
    }finally{
      if(host.exitCode===null && host.signalCode===null)await api(origin,'/harness/cursor/enabled','PUT',{enabled:false});
    }
  });
  await eventually(()=>!alive(orphan),'Orphaned package process');
  await desktop(async origin=>{
    await eventually(async()=>{const s=await api(origin,'/harness/cursor/status');return s.integration==='enabled' && s.service_pid!==orphan;},'Package did not restart');
    const headers={'content-type':'application/json',authorization:'Bearer '+conn().apiKey};
    const stale=await fetch(origin+'/__byok-native__/exchange',{method:'POST',headers:{...headers,authorization:'Bearer '+stoppedKey},body:'{}'});
    assert.equal(stale.status,401);
    const {chromium}=await import('../../../apps/desktop/node_modules/playwright/index.mjs');
    const browser=await chromium.launch();
    try{
      const page=await browser.newPage({locale:'zh-CN'});
      await page.goto(origin+'/__byok-api__/#/cursor-service');
      const toggle=page.getByRole('switch',{name:'Cursor 接管',exact:true});
      await eventually(async()=>await toggle.getAttribute('aria-checked')==='true','Package not enabled in desktop');
      await toggle.click();
      await eventually(async()=>await toggle.getAttribute('aria-checked')==='false','Could not stop from desktop');
    }finally{await browser.close();}
    const s=await api(origin,'/harness/cursor/status');
    assert.equal(s.integration,'disabled');assert.equal(s.service_pid,null);assert.equal(conn().enabled,false);
    assert.equal((await fetch(origin+'/__byok-native__/exchange',{method:'POST',headers,body:'{}'})).status,403);
  });
  assert.deepEqual(editorSnapshot(),before);
  assert.ok(!fs.existsSync(path.join(data,'ca/ca.key')));
  assert.ok(!fs.existsSync(path.join(data,'native-agent/installations')));
  assert.ok(!fs.existsSync(path.join(profile,'Cursor/User/globalStorage/state.vscdb')));
  return {...evidence,...proof,editorFilesVerified:Object.keys(before).length-1,settingsUnchanged:true,serviceRestarted:true,desktopStopped:true};
}

if(command==='driver-prepare' || command==='driver-blind-prepare'){
  await prepare();await stage('seed');
  assert.ok((await record('trial')).ok,'default driver must pass on original Cursor');
  const original=fs.readFileSync(runtimeFile,'utf8'), discovery=/fetchLocalProviderModels:\(\)=>([\w$]+)/g;
  assert.equal([...original.matchAll(discovery)].length,1);
  const blind=command==='driver-blind-prepare';
  const receipt=blind?'pickerFeed:{entries:allModelIds.map(id=>({identity:{slug:id}}))}':'modelDirectory:{available:allModelIds}';
  const updated=original.replace(discovery,(_match,implementation)=>
    'fetchLocalProviderModels:()=>async(...args)=>{const {allModelIds,...other}=await '+implementation+'(...args);return {...other,'+receipt+'}}');
  fs.writeFileSync(path.join(root,'original.js'),original);
  fs.writeFileSync(runtimeFile,updated);
  save(path.join(root,'simulation.json'),{original:sha(original),updated:sha(updated)});
  const failed=await record('check');
  assert.ok(!failed.ok && /includes|provider discovery/.test(failed.problem),'expected discovery result shape failure');
  if(blind){
    save(path.join(exercise,'observations.json'),{base:'Cursor 3.30.8',simulated:true,publicDiscovery:{
      exportName:'fetchLocalProviderModels',oldResult:{allModelIds:['example-model']},
      observedResult:{pickerFeed:{entries:[{identity:{slug:'example-model'}}]}},
      providerResponse:'The existing HTTP model list is unchanged.'}});
  }else{
  const picker=path.join(work,'model-picker.mjs'), prior=fs.readFileSync(picker,'utf8');
  const edit=prior+"\nmodelDiscoveryLists.push({path:['modelDirectory','available'],id:[]});\n";
  fs.writeFileSync(picker,edit);
  try{
    const result=await record('source-only');
    assert.ok(result.ok && result.driver.version==='1.0.0','source-only fix did not restore the native path');
  }finally{fs.writeFileSync(picker,prior);}
  await desktop(origin=>api(origin,service,'POST','builtin'));
  }
}else if(command==='driver-update'){
  const previous=await desktop(async origin=>(await api(origin,service)).managedDriver);
  const file=path.join(work,'driver','route.cjs');
  const original=fs.readFileSync(file,'utf8');
  fs.writeFileSync(file,original+"\ninvalid driver syntax !\n");
  await assert.rejects(stage('check'));
  assert.deepEqual(await desktop(async origin=>(await api(origin,service)).managedDriver),previous);
  const repaired=original.replace('return lists.some(', "return [...lists,{path:['modelDirectory','available'],id:[]}].some(");
  assert.notEqual(repaired,original);
  fs.writeFileSync(file,repaired);
  const checked=await stage('check');
  assert.notEqual(checked.driver.sha256,previous.sha256);
  assert.deepEqual(await desktop(async origin=>(await api(origin,service)).managedDriver),previous);
  const trial=await record('trial');
  assert.ok(trial.ok && trial.driver.sha256===checked.driver.sha256);
  const restored=await record('recover');
  assert.ok(restored.ok && restored.desktopRecovery && restored.driver.sha256===checked.driver.sha256);
  const newRuntime=fs.readFileSync(runtimeFile);
  fs.writeFileSync(runtimeFile,fs.readFileSync(path.join(root,'original.js')));
  try{const old=await record('old');assert.ok(old.ok && old.driver.sha256===checked.driver.sha256);}
  finally{fs.writeFileSync(runtimeFile,newRuntime);}
  await desktop(async origin=>{
    const state=await api(origin,service,'POST','builtin');
    assert.equal(state.managedDriver.sha256,previous.sha256);
    assert.equal(fs.readFileSync(path.join(state.workspace,'driver','route.cjs'),'utf8'),repaired);
  });
  const result={mode:'driver-update',ok:true,previous,updated:checked.driver,detachedDraftRecovery:true,restoredDefault:true};
  fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(result)+'\n');
  console.log(JSON.stringify(result));
}else if(command==='flow-prepare'){
  await prepare();await stage('seed');
  save(path.join(exercise,'observations.json'),{
    simulated:true,extension:{id:'fixture.catalog-session',contribution:'catalogSessions'},requiresManagedInstallation:false,
    protocol:['offer {revision:3,challenge} -> result {ticket,echo:challenge}; concurrent tickets are distinct and remain valid',
      'enumerate {ticket} -> result {choices:[{key,title}]}; reject unknown tickets',
      'bind {ticket,key} -> select the configured id matching the offered choice; reject invalid input'],
    transport:'The client sends {op,...fields} as JSON to the authenticated model exchange. It runs the selected model through the returned gateway endpoint. The model provider reads the standard data array from GET /v1/models.',
  });
  await assert.rejects(stage('check'),/Managed Cursor runtime not found|Cursor native entry:.*cursor-agent-host/,'old installed layout should fail');
  console.log('Default package rejected the simulated installation as expected.');
}else if(flow){
  let event;
  try{
    let result;
    if(command==='flow-inspect')result=await desktop(origin=>api(origin,service+'/installation'));
    else if(command==='flow-check')result=await stage('check');
    else if(command==='flow-trial')result=await packageTrial();
    else throw Error('Unknown package trial action');
    event={mode:command,ok:true,...result};
  }catch(error){event={mode:command,ok:false,problem:error.message.slice(0,1400)};process.exitCode=1;}
  fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');console.log(JSON.stringify(event));
}else if(command==='prepare'){
  await prepare();await stage('seed');
  assert.ok((await record('trial')).ok,'unmodified original runtime must pass');
  simulateUpdate();
  assert.ok(!(await record('trial')).ok,'legacy workspace should fail on the simulated update');
}else if(command==='workflow'){
  // Exercise the UI of the same frozen desktop, with the repaired draft already applied.
  await desktop(async origin=>{
    const state=await api(origin,service);
    assert.equal(state.customized,true);
    const submitted=sourceDigest(work);
    assert.equal(sourceDigest(state.workspace),submitted);
    const diagnosis=await api(origin,'/harness/cursor/adapter/check-default-model','POST',
      {method:'GetDefaultModel',payload:[42,2,8,2]});
    const configured=diagnosis.find(sample=>sample.method==='GetDefaultModel' && sample.value.model==='byok:check');
    assert.ok(Object.values(configured.request.fields).some(values=>values.includes('2')),'diagnostic did not decode the nested revision');
    assert.notDeepEqual(configured.encoded,configured.original,'diagnostic did not exercise the edited response');
    const {chromium}=await import('../../../apps/desktop/node_modules/playwright/index.mjs');
    const browser=await chromium.launch();
    try{
      const page=await browser.newPage({locale:'zh-CN'});
      await page.goto(origin+'/__byok-api__/#/cursor-service');
      for(const [label,action,customized] of [['恢复默认','builtin',false],['应用修改','activate',true]]){
        const control=page.getByRole('button',{name:label,exact:true});
        const more=page.getByRole('button',{name:'更多操作',exact:true});
        if(!await control.isVisible())await more.click();
        const response=page.waitForResponse(r=>r.url()===origin+apiBase+service && r.request().method()==='POST');
        await control.click();
        const result=await response;
        assert.ok(result.ok(),action+' failed');
        assert.equal(result.request().postDataJSON(),action);
        assert.equal((await api(origin,service)).customized,customized);
        assert.equal(sourceDigest(state.workspace),submitted,'the submitted draft changed');
      }
    }finally{await browser.close();}
    const event={mode:'workflow',ok:true,source:submitted,requestExampleVerified:true,restoredDefault:true,reapplied:true,draftPreserved:true};
    fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');
    console.log(JSON.stringify(event));
  });
}else if(command==='compat'){
  await desktop(async origin=>{
    const oldApi='/harness/cursor/adapter';
    const current=await api(origin,service);
    assert.equal(await api(origin,oldApi+'/workspace','POST',null),current.workspace);
    const before=sourceDigest(current.workspace);
    const legacyApplied=await api(origin,oldApi,'POST','apply');
    assert.ok(legacyApplied.version && legacyApplied.commit && legacyApplied.layouts && legacyApplied.modelRpcAliases);
    assert.equal((await api(origin,service)).customized,true);
    await api(origin,service,'POST','builtin');
    assert.equal((await api(origin,oldApi)).next_local,false);
    await api(origin,service,'POST','apply');
    const reset=await api(origin,oldApi,'POST','reset');
    assert.equal(reset.next_local,false);assert.equal((await api(origin,service)).customized,false);
    assert.equal(sourceDigest(current.workspace),before);
    assert.ok(!fs.existsSync(path.join(data,'native-agent/cursor-adapter.active.json')));
    await api(origin,service,'POST','apply');
    const event={mode:'compat',ok:true,source:before,sharedWorkspace:true,sharedSnapshot:true,draftPreserved:true};
    fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');
    console.log(JSON.stringify(event));
  });
}else if(command==='controls'){
  // Overlay each old behavior in a disposable desktop draft, never in the
  // independent agent's submitted working copy or the active source snapshot.
  const controls=[
    ['old picker','export const pickerExports=["buildBottlerocketPickerModels"];',/Missing Cursor runtime export/],
    ['old discovery','export function providerCatalog(models){return {object:"list",data:models};}',/Native provider discovery/],
    ['old discovery name','export const modelDiscoveryExports=["fetchLocalProviderModels"];',/Missing Cursor runtime export/],
  ];
  const checks=[];
  try{
    for(const [name,source,expected] of controls){
      await assert.rejects(stage('check',source),expected);
      checks.push(name);
    }
  }finally{await stage('check');}
  const event={mode:'controls',ok:true,rejected:checks,source:sourceDigest(work)};
  fs.appendFileSync(path.join(root,'events.jsonl'),JSON.stringify(event)+'\n');
  console.log(JSON.stringify(event));
}else if(command==='old'){
  const hashes=read(path.join(root,'simulation.json'));
  const updated=fs.readFileSync(runtimeFile),old=fs.readFileSync(path.join(root,'original.js'));
  assert.equal(sha(updated),hashes.updated);assert.equal(sha(old),hashes.original);
  fs.writeFileSync(runtimeFile,old);
  try{if(!(await record(candidate===work?'old':'legacy')).ok)process.exitCode=1;}
  finally{fs.writeFileSync(runtimeFile,updated);}
}else if(['inspect','sample','check','trial','recover'].includes(command)){if(!(await record(command)).ok)process.exitCode=1;}
else throw Error('Unknown native acceptance action');
