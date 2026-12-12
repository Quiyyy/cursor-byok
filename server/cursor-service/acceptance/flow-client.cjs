// Synthetic editor picker and discovery protocol. The subsequent two turns use
// the original Cursor runLocalAgent provider, in native-turn.cjs.
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

exports.openModel = async function openModel(root, origin, field) {
  const connection = JSON.parse(fs.readFileSync(path.join(root,'data/native-agent/connection.json'),'utf8'));
  assert.ok(connection.enabled);
  assert.equal(new URL(connection.baseUrl).origin, origin);
  const send = (message, key=connection.apiKey) => fetch(connection.baseUrl+'/exchange',{
    method:'POST',headers:{'content-type':'application/json',authorization:'Bearer '+key},body:JSON.stringify(message),
  });
  async function exchange(message) {
    const response=await send(message);
    if(!response.ok)throw Error('Exchange '+message.op+' ('+response.status+'): '+(await response.text()).slice(0,400));
    return response.json();
  }
  assert.equal((await send({op:'offer'},'invalid')).status,401);
  const offer=async()=>{
    const challenge=crypto.randomUUID();
    const {result}=await exchange({op:'offer',revision:3,challenge});
    assert.equal(result.echo,challenge);
    assert.ok(typeof result.ticket==='string' && result.ticket.length>0);
    return result.ticket;
  };
  const ticket=await offer(), parallel=await offer();
  assert.notEqual(ticket,parallel,'two clients must be able to negotiate independently');
  assert.equal((await send({op:'enumerate',ticket:'missing-'+crypto.randomUUID()})).status,400);
  const {result}=await exchange({op:'enumerate',ticket});
  const rows=result.choices;
  assert.ok(rows.some(r=>r.title==='Acceptance alternate'));
  const selected=rows.find(r=>r.title==='Acceptance choice');
  assert.ok(selected,'selected model missing from native picker');
  const {model}=await exchange({op:'bind',ticket,key:selected.key});
  assert.equal(model.modelId,'gpt-5.4');
  const endpoint=new URL(model.basePath,origin);
  assert.equal(endpoint.origin,origin);
  assert.ok(endpoint.pathname.startsWith('/__byok-native__/models/'));
  const metadata=await fetch(endpoint+'/models',{headers:{authorization:'Bearer '+connection.apiKey}});
  assert.ok(metadata.ok);
  assert.ok((await metadata.json()).data.some(m=>m.id===model.modelId));
  return {
    id:model.id, model:model.modelId, count:rows.length,
    openTurn(_signal,conversationId,generationUUID){
      const options={conversationId,generationUUID};
      return {endpoint:{baseUrl:endpoint.href,apiKey:connection.apiKey},modelId:model.modelId,
        details:field(1,model.modelId),options,headers:{'x-byok-conversation-id':conversationId,'x-byok-generation-id':generationUUID}};
    },
  };
};
