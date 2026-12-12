// Acceptance client for Cursor 3.30.8's registered local runtime. Only the editor
// registration, empty workspace context, blob storage and interaction sink are fixtures.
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

async function openManagedModel(extension,origin,assets) {
  const rpc=async (name,body=new Uint8Array())=>{
    const response=await fetch(origin+name,{method:'POST',headers:{'content-type':'application/proto'},body});
    if(response.status!==200)throw Error(name+' ('+response.status+'): '+(await response.text()).slice(0,700));
    return fields(await response.arrayBuffer());
  };
  // Read the same two model RPCs used by the Workbench. Decode usable rows
  // using the actual ModelDetails type from the installed extension.
  const updated=extension.__byokPickerExport==='compilePickerModelRows';
  const catalog=async path=>{
    const reply=await rpc(path);
    if(!updated)return reply;
    const envelope=reply.find(([tag])=>tag===13);
    assert.ok(envelope,'updated model query requires a catalog in field 13');
    return fields(envelope[1]);
  };
  const available=await catalog('/aiserver.v1.AiService/AvailableModels');
  const usable=await catalog('/agent.v1.AgentService/GetUsableModels');
  // The simulated client knows its own picker ABI; the tested adapter must
  // produce valid menu bytes independently on the server side.
  const schemaModel={id:'gpt-5.4', displayName:'Schema probe'};
  const schemaRow=updated
    ? extension.__byokModelCatalog({candidates:[schemaModel]},{surface:'composer'}).menu.entries[0]
    : extension.__byokModelCatalog([schemaModel])[0];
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
  for(const revision of updated?[2,1,2]:[1]){
    const defaults=await rpc('/aiserver.v1.AiService/GetDefaultModel',updated?field(5,field(1,revision)):undefined);
    const tag=revision===2?18:1;
    assert.ok(defaults.some(([n,b])=>n===tag && b.toString()===details.modelId),'selection did not round-trip for menu revision '+revision);
    if(revision===1)assert.ok(!defaults.some(([n])=>n===18),'old revision received a cached new response');
  }
  const installs=path.join(assets,'installations');
  const owner=JSON.parse(require('node:fs').readFileSync(path.join(installs,require('node:fs').readdirSync(installs)[0],'driver-owner.json'),'utf8'));
  const route=require(path.join(assets,'driver-code',owner.sha256,'route.cjs')).route;
  return {id:details.modelId,model:'gpt-5.4',count:rows.length,async openTurn(signal,conversationId,generationUUID){
    const routed=await route({ctx:{signal},modelDetails:details,runOptions:{conversationId,generationUUID}},
      ()=>extension,()=>2,undefined,path.join(assets,'connection.json'));
    assert.equal(routed.details.modelId,'gpt-5.4');
    return {endpoint:routed.client.options.localProvider.endpoints[0],modelId:routed.details.modelId,
      details:routed.details.toBinary(),headers:routed.client.options.customHeaders,options:routed.options};
  }};
}

async function main(){
  const [root,address,mode]=process.argv.slice(2),origin='http://'+address;
  assert.equal(new URL(origin).hostname,'127.0.0.1');
  const flow=mode==='exchange';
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
    const extension=require(path.join(app,flow?'extensions/fixture-model-client/dist/main.js':'extensions/cursor-local-agent-runtime/dist/main.js'));
    await extension.activate({subscriptions:[]});
    assert.equal(typeof provider?.runLocalAgent,'function');
    const selection=flow ? await require('./flow-client.cjs').openModel(root,origin,field) : await openManagedModel(extension,origin,assets);
    const conversationId=crypto.randomUUID(), blobs=new Map(), prompts=[], answers=[],checkpointSizes=[];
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
      prompts.push(prompt); answers.push(deltas.join('')); checkpointSizes.push(state.length);
    }
    return {selected:selection.id,model:selection.model,choices:selection.count,replies:answers.length,prompts,answers,checkpointSizes,conversationId};
  }finally{Module._load=originalLoad;global.fetch=originalFetch;}
}
main().then(value=>console.log(JSON.stringify(value))).catch(e=>{console.error(String(e.message));process.exitCode=1;});
