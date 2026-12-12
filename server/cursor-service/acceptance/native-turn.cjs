// Exercise the installed Cursor runtime against a loopback model, without an IDE window.
const fs = require('node:fs');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const Module = require('node:module');
const path = require('node:path');

function varint(n) {
  const result=[];
  while(n>127){result.push(n%128|128);n=Math.floor(n/128);}
  result.push(n);return Buffer.from(result);
}
function field(tag, value) {
  if(typeof value==='number')return Buffer.concat([varint(tag*8),varint(value)]);
  const bytes=Buffer.from(value);return Buffer.concat([varint(tag*8+2),varint(bytes.length),bytes]);
}
function fields(input) {
  const bytes=Buffer.from(input), result=[];let pos=0;
  function integer(){
    let n=0,m=1;
    while(pos<bytes.length){const b=bytes[pos++];n+=(b&127)*m;if(b<128)return n;m*=128;}
    throw Error('Truncated protobuf integer');
  }
  while(pos<bytes.length){
    const key=integer(),tag=Math.floor(key/8);
    switch(key%8){
      case 0:result.push([tag,integer()]);break;
      case 2:{const len=integer();assert.ok(len<=bytes.length-pos);result.push([tag,bytes.subarray(pos,pos+len)]);pos+=len;break;}
      case 1:pos+=8;break;
      case 5:pos+=4;break;
      default:throw Error('Unexpected protobuf wire type');
    }
  }
  return result;
}

async function activateDraft(origin, assets, port) {
  const api = async (route, body, method='POST') => {
    const response = await fetch(origin + '/__byok-api__/api' + route, {
      method, headers:{'content-type':'application/json'}, body:JSON.stringify(body)
    });
    assert.ok(response.ok, route + ' ' + response.status);
    if (response.status !== 204) return response.json();
  };
  const base = 'http://127.0.0.1:' + port;
  await api('/settings/proxy', {mode:'custom',address:base,auth_enabled:false,username:''}, 'PUT');
  await api('/models', {models:['gpt-5.4-mini','gpt-5.4'].map((id,i)=>({
    type:'openai',model_id:id,display_name:i?'Acceptance choice':'Acceptance alternate',
    openai_endpoint:'/v1/chat/completions', base_url:base+'/v1', api_key:'fixture', tooltip_data:'fixture'
  }))});
  const cwd = await api('/harness/cursor/service/workspace', null);
  const real = file => path.toNamespacedPath(fs.realpathSync(file));
  assert.equal(real(cwd),real(path.join(assets,'service/workspace')));
  fs.appendFileSync(path.join(cwd,'cursor-adapter.mjs'), `
    modelRpcAliases['/editor.v3.ModelIndex/Count'] = 'ModelQuery';
    export function modelQuery({request,models}) {
      if (!request.payload.length) throw Error('missing query');
      return [8,models.length];
    }
  `);
  fs.appendFileSync(path.join(cwd,'driver/route.cjs'), '\nmodule.exports.testRevision = 2;\n');
  const activate = success => {
    const {status,stdout,stderr} = require('node:child_process').spawnSync(
      process.execPath, ['byok.cjs','activate'], {cwd,windowsHide:true,encoding:'utf8',timeout:45000});
    assert.equal(status,success ? 0 : 1,stderr || stdout);
    return JSON.parse(stdout);
  };
  const active = activate(true);
  assert.equal(active.activation.state,'active');

  // Fail only after the new installation is in place. The following conversation
  // must still use the previously selected driver, including its edited route.
  const entry = path.join(cwd,'driver/install.mjs');
  const broken = "if (process.argv[4] === 'catalog-replies') throw Error('failed catalog');\n" + fs.readFileSync(entry,'utf8');
  fs.writeFileSync(entry,broken);
  const rollback = activate(false);
  assert.equal(rollback.activation.state,'rolledBack');
  assert.match(rollback.activation.message,/failed catalog/);
  assert.equal(rollback.pid,active.pid);
  assert.equal(fs.readFileSync(entry,'utf8'),broken);
}

function loopback(calls) {
  const server = require('node:http').createServer(async (req,res)=>{
    if(req.url!=='/v1/chat/completions' || req.headers.authorization!=='Bearer fixture') {
      res.writeHead(400).end(); return;
    }
    const {model,messages} = await require('node:stream/consumers').json(req);
    assert.equal(model,'gpt-5.4');
    const answer = crypto.randomUUID();
    calls.push({messages,answer});
    res.writeHead(200,{'content-type':'text/event-stream'});
    for (const [delta,finish_reason] of [[{role:'assistant',content:answer},null],[{},'stop']]) {
      const chunk={id:'test',object:'chat.completion.chunk',model,created:1,choices:[{index:0,delta,finish_reason}]};
      res.write('data: '+JSON.stringify(chunk)+'\n\n');
    }
    res.end('data: [DONE]\n\n');
  });
  server.on('connect',(_request,socket)=>socket.end('HTTP/1.1 502 Local fixture only\r\nConnection: close\r\n\r\n'));
  return server;
}

async function openManagedModel(extension,origin,assets) {
  const rpc=async (name,body=new Uint8Array())=>{
    const response=await fetch(origin+name,{method:'POST',headers:{'content-type':'application/proto'},body});
    if(response.status!==200)throw Error(name+' ('+response.status+'): '+(await response.text()).slice(0,700));
    return fields(await response.arrayBuffer());
  };
  // Read the same two model RPCs used by the Workbench. Decode usable rows
  // using the actual ModelDetails type from the installed extension.
  assert.deepEqual(await rpc('/editor.v3.ModelIndex/Count',field(1,1)),[[1,2]]);
  const available=await rpc('/aiserver.v1.AiService/AvailableModels');
  const usable=await rpc('/agent.v1.AgentService/GetUsableModels');
  const schemaRow=extension.__byokModelCatalog([{id:'gpt-5.4',displayName:'Schema probe'}])[0];
  const menu=available.filter(([n])=>n===2).map(([,b])=>schemaRow.constructor.fromBinary(b).toJson());
  const offered=menu.filter(row=>row.clientDisplayName==='Acceptance choice');
  assert.equal(offered.length,1,'Expected one native menu entry with the selected label');
  const defaultVariant=offered[0].variants.find(v=>v.isDefaultNonMaxConfig);
  assert.ok(defaultVariant?.legacySlug && defaultVariant.legacySlug===offered[0].name,'default variant did not resolve to the configured route');
  const ModelDetails=extension.__byokCreateModelDetails('').constructor;
  const rows=usable.filter(([n])=>n===1).map(([,b])=>ModelDetails.fromBinary(b));
  const selected=rows.filter(row=>row.modelId===defaultVariant.legacySlug && row.displayName==='Acceptance choice');
  assert.equal(selected.length,1,'Expected one selectable row by display name');const details=selected[0];
  assert.ok(rows.some(row=>row.displayName==='Acceptance alternate' && row.modelId!==details.modelId));
  assert.ok(details.modelId.startsWith('byok:'));
  assert.ok(available.some(([n,b])=>n===1 && b.toString()===details.modelId),'choice missing from native menu');
  const response=await fetch(origin+'/__byok-api__/api/settings/cursor-model',{method:'PUT',headers:{'content-type':'application/json'},
    body:JSON.stringify({model_id:details.modelId.slice(5)})});
  assert.equal(response.status,200);
  const defaults=await rpc('/aiserver.v1.AiService/GetDefaultModel');
  assert.ok(defaults.some(([n,b])=>n===1 && b.toString()===details.modelId));
  const installs=path.join(assets,'installations');
  const owner=JSON.parse(fs.readFileSync(path.join(installs,fs.readdirSync(installs)[0],'driver-owner.json'),'utf8'));
  const {route,testRevision}=require(path.join(assets,'driver-code',owner.sha256,'route.cjs'));
  assert.equal(testRevision,2);
  return {async openTurn(signal,conversationId,generationUUID){
    const routed=await route({ctx:{signal},modelDetails:details,runOptions:{conversationId,generationUUID}},
      ()=>extension,()=>2,undefined,path.join(assets,'connection.json'));
    assert.equal(routed.details.modelId,'gpt-5.4');
    return {endpoint:routed.client.options.localProvider.endpoints[0],modelId:routed.details.modelId,
      details:routed.details.toBinary(),headers:routed.client.options.customHeaders,options:routed.options};
  }};
}

async function main(){
  const [root,address]=process.argv.slice(2),origin='http://'+address;
  assert.equal(new URL(origin).hostname,'127.0.0.1');
  const calls=[], server=loopback(calls);
  server.listen(0,'127.0.0.1');
  await require('node:events').once(server,'listening');
  const app=path.join(root,'editor/resources/app'), assets=path.join(root,'data/native-agent');
  const originalLoad=Module._load, originalFetch=global.fetch;
  let provider;
  Module._load=function(name,...args){
    if(name==='vscode')return {
      window:{createOutputChannel:()=>({debug(){},info(){},warn(){},error(){},dispose(){}})},
      cursor:{registerLocalAgentRuntimeProvider(value){provider=value;return {dispose(){}};}},
    };
    return originalLoad.call(this,name,...args);
  };
  global.fetch=(resource,...args)=>{
    if(new URL(resource.url??resource).origin!==origin)throw Error('Native runtime attempted an unexpected network destination');
    return originalFetch(resource,...args);
  };
  try{
    await activateDraft(origin,assets,server.address().port);
    const extension=require(path.join(app,'extensions/cursor-local-agent-runtime/dist/main.js'));
    await extension.activate({subscriptions:[]});
    assert.equal(typeof provider?.runLocalAgent,'function');
    const selection=await openManagedModel(extension,origin,assets);
    const conversationId=crypto.randomUUID(), blobs=new Map(), prompts=[], answers=[];
    let state=Buffer.alloc(0);
    for(let i=0;i<2;i++){
      const prompt=(i?'Continue ':'Question ')+crypto.randomUUID(), generationUUID=crypto.randomUUID();
      const signal=AbortSignal.timeout(18000);
      const {endpoint,modelId,details,headers,options}=await selection.openTurn(signal,conversationId,generationUUID);
      assert.equal(new URL(endpoint.baseUrl).origin,origin);
      const user=Buffer.concat([field(1,prompt),field(2,crypto.randomUUID()),field(4,2)]); // ASK
      const action=field(1,Buffer.concat([field(1,user),field(2,Buffer.alloc(0))]));
      const deltas=[];
      await provider.runLocalAgent({
        ...endpoint, defaultModel:details,modelDetails:details,availableModelIds:[modelId],
        customHeaders:headers,conversationState:state,action,mcpTools:[],privacyMode:2,
        runOptions:{...options,enableAgentRetries:false},
      },{
        async sendInteractionUpdate(update){
          for(const [tag,part] of fields(update))if(tag===1)for(const [n,b] of fields(part))if(n===1)deltas.push(b.toString());
        },
        async queryInteraction(){throw Error('Unexpected interactive request');},
        async handleCheckpoint(bytes){state=Buffer.from(bytes);},
        async getBlob(key){return blobs.get(Buffer.from(key).toString('hex'));},
        async setBlob(key,bytes){blobs.set(Buffer.from(key).toString('hex'),bytes);},
        async uploadPromptQualitySnapshot(){},
        async *executeExec(bytes){
          const entries=fields(bytes);
          // Reply only to read-only request-context discovery. No file or shell executor.
          assert.ok(entries.some(([n])=>n===10),'Unexpected native tool request');
          const seq=entries.find(([n])=>n===1)?.[1]??0;
          yield Buffer.concat([Buffer.from('M'),field(1,seq),field(10,field(1,field(1,Buffer.alloc(0))))]);
        },
      },signal);
      assert.ok(state.length>0 && deltas.length>0,'Missing native checkpoint or reply');
      prompts.push(prompt); answers.push(deltas.join(''));
    }
    assert.equal(calls.length,2);
    assert.deepEqual(answers,calls.map(c=>c.answer));
    const history=JSON.stringify(calls[1].messages);
    assert.ok(history.includes(prompts[0]) && history.includes(answers[0]));
  } finally {
    Module._load=originalLoad;
    global.fetch=originalFetch;
    server.closeAllConnections();
    server.close();
  }
}
main().catch(e=>{console.error(e);process.exitCode=1;});
