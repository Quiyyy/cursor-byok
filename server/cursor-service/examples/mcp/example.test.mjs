import test from 'node:test';
import assert from 'node:assert/strict';
import {dispatch} from './service.mjs';

test('standalone MCP example lists and reads the model resource', () => {
  const request=(method,params)=>dispatch({type:'request',body:{id:7,jsonrpc:'2.0',method,params}});
  assert.equal(dispatch({type:'plan'}).binding,'mcp');
  assert.deepEqual(request('initialize').reply.body.result.capabilities,{resources:{}});
  const [{uri}]=request('resources/list').reply.body.result.resources;
  const action=request('resources/read',{uri});
  assert.equal(action.gateway,'models');
  const catalog={data:[{id:'example-model'}]};
  const response=dispatch({type:'gatewayResult',state:action.state,status:200,body:catalog});
  assert.equal(response.reply.body.id,7);
  assert.deepEqual(JSON.parse(response.reply.body.result.contents[0].text),catalog);
});
