// Standalone model-catalog example used by example.test.mjs.
// This reference exposes one read-only MCP resource with the configured model catalog.
const uri = 'byok://models';
const ok = (id,result) => ({reply:{status:200,body:{jsonrpc:'2.0',id,result}}});
const fail = (id,code,message) => ({reply:{status:200,body:{jsonrpc:'2.0',id,error:{code,message}}}});

export function handleMcp(event) {
  if (event.type === 'gatewayResult') {
    const {id} = event.state;
    if (event.status !== 200) return fail(id,-32603,'Model gateway failed');
    return ok(id,{contents:[{uri,mimeType:'application/json',text:JSON.stringify(event.body)}]});
  }
  const {id,method,params} = event.body ?? {};
  if (id === undefined) return {reply:{status:202}};
  switch (method) {
    case 'initialize':
      return ok(id,{protocolVersion:'2025-06-18',capabilities:{resources:{}},serverInfo:{name:'Cursor BYOK',version:'1'}});
    case 'ping':
      return ok(id,{});
    case 'resources/list':
      return ok(id,{resources:[{uri,name:'BYOK models',mimeType:'application/json'}]});
    case 'resources/read':
      if (params?.uri !== uri) return fail(id,-32602,'Unknown resource');
      return {gateway:'models',state:{id}};
    default:
      return fail(id,-32601,'Method not found');
  }
}
