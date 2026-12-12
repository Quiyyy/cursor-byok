// Run with CURSOR_BYOK_TEST_SERVER pointing at a locally built cursor-server.
// The package uses only the gateway. No installed editor, credentials or CA are needed.
import assert from 'node:assert/strict';
import {execFile, spawn} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {setTimeout as delay} from 'node:timers/promises';

const control = '/__byok-api__/api/harness/cursor';
const service = control + '/service';
const source = (revision, fail = false) => `
  export function dispatch(e) {
    if (e.type === 'plan') return {version:2, binding:'native', hostResources:[]};
    if (e.type === 'start' && !e.dryRun && ${fail}) throw Error('fixture startup failed');
    if (e.type === 'exchange') return {result:${JSON.stringify(revision)}};
    if (e.type === 'providerCatalog') return {object:'list', data:e.models};
    return {ok:true};
  }
`;

async function start(t) {
  assert.ok(process.env.CURSOR_BYOK_TEST_SERVER, 'Set CURSOR_BYOK_TEST_SERVER to the built server');
  const executable = await fs.realpath(process.env.CURSOR_BYOK_TEST_SERVER);
  const temp = await fs.realpath(tmpdir());
  const root = await fs.mkdtemp(path.join(temp, 'byok-activation-'));
  let child;
  t.after(async () => {
    if (child?.pid && child.exitCode === null && child.signalCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    assert.equal(path.dirname(await fs.realpath(root)), temp);
    await fs.rm(root, {recursive:true, force:true, maxRetries:5});
  });
  const profile = path.join(root, 'profile'), editor = path.join(root, 'editor/resources/app');
  await fs.mkdir(profile);
  await fs.mkdir(editor, {recursive:true});
  await fs.writeFile(path.join(editor, 'product.json'), '{"version":"1.2.3","commit":"fixture"}');
  const env = {
    ...process.env, HOME:profile, USERPROFILE:profile, APPDATA:profile, LOCALAPPDATA:profile,
    XDG_CONFIG_HOME:profile, CURSOR_APP_DIR:editor,
    CURSOR_BYOK_DATA_DIR:root, CURSOR_DATABASE_URL:'sqlite://' + path.join(root, 'test.db'),
    CURSOR_BYOK_SERVICE_NODE:process.execPath, CURSOR_LISTEN_ADDR:'127.0.0.1:0',
    CURSOR_CONSOLE_DIR:undefined, CURSOR_CONSOLE_PROXY:undefined,
    NO_PROXY:'127.0.0.1,localhost', NO_COLOR:'1', RUST_LOG:'cursor_server=info',
  };
  child = spawn(executable, [], {cwd:root, env, windowsHide:true, stdio:['ignore','pipe','pipe']});
  const origin = await new Promise((resolve, reject) => {
    let log = '';
    const timer = setTimeout(() => reject(Error('test server startup timed out')), 15000);
    child.once('error', error => { clearTimeout(timer); reject(error); });
    child.once('exit', code => { clearTimeout(timer); reject(Error('server exited '+code)); });
    for (const stream of [child.stdout,child.stderr]) stream.on('data', chunk => {
      log = (log + chunk).slice(-4096);
      const address = log.match(/cursor server listening[^\n]*address=(127\.0\.0\.1:\d+)/);
      if (address) { clearTimeout(timer); resolve('http://' + address[1]); }
    });
  });
  const request = async (route, method = 'GET', value, key) => {
    const headers = {'content-type':'application/json'};
    if (key) headers.authorization = 'Bearer ' + key;
    const res = await fetch(origin + route, {
      method, headers, body:JSON.stringify(value), signal:AbortSignal.timeout(25000), redirect:'error',
    });
    if (!res.ok) throw Error(method+' '+route+' HTTP '+res.status+': '+(await res.text()).slice(0,300));
    return res;
  };
  const api = async (...args) => (await request(...args)).json();
  const workspace = await api(service+'/workspace', 'POST', null);
  assert.equal(await fs.realpath(workspace), path.join(root, 'native-agent/service/workspace'));
  const cli = (...args) => new Promise(resolve => {
    execFile(process.execPath, ['byok.cjs', ...args], {cwd:workspace, env, windowsHide:true, timeout:25000},
      (error, stdout, stderr) => resolve({code:error ? error.code : 0, stdout, stderr}));
  });
  return {root, api, request, cli, draft:path.join(workspace,'service.mjs')};
}

function result(run, success = true) {
  assert.ok(Number.isInteger(run.code) && (success ? run.code === 0 : run.code > 0), run.stderr || run.stdout);
  return JSON.parse(run.stdout);
}

test('Agent CLI drains a live stream and rolls back a failed start', {timeout:60000}, async t => {
  const {root, api, request, cli, draft} = await start(t);
  const enable = enabled => api(control+'/enabled', 'PUT', {enabled});
  const files = await fs.readdir(path.dirname(draft));
  assert.deepEqual(files.filter(name=>name.endsWith('.md')), ['AGENTS.md']);
  assert.match((await cli('guide')).stdout, /modelRpcAliases/);
  assert.equal((await cli('reference','driver/patch.mjs')).stdout,
    await fs.readFile(path.join(path.dirname(draft),'driver','patch.mjs'),'utf8'));
  assert.equal(result(await cli('installation')).product.version,'1.2.3');
  // The fixture lacks native extensions. A failed draft check must not install
  // a persistent copy of the driver or change the selected version.
  const routeFile = path.join(path.dirname(draft),'driver','route.cjs');
  await fs.appendFile(routeFile, '\n// local edit\n');
  const failed = await cli('check');
  assert.notEqual(failed.code, 0);
  assert.equal((await api(service)).customized, false);
  const filesAfterCheck = await fs.readdir(path.join(root,'native-agent'));
  assert.ok(!filesAfterCheck.includes('driver-code') && !filesAfterCheck.includes('driver-packages'));
  await fs.writeFile(draft, source('one'));
  assert.equal(result(await cli('activate')).activation.state, 'saved');
  assert.equal((await api(control+'/status')).integration, 'disabled');
  const initial = await enable(true);
  assert.equal(initial.ca, 'not_required');
  const {apiKey} = JSON.parse(await fs.readFile(path.join(root, 'native-agent/connection.json'), 'utf8'));
  const current = async () => (await api('/__byok-native__/exchange','POST',{},apiKey)).result;
  assert.equal(await current(), 'one');

  let calls = 0;
  const resume = Promise.withResolvers();
  const provider = createServer(async (req,res) => {
    req.resume();
    calls++;
    res.writeHead(200, {'content-type':'text/event-stream'});
    const chunk = (content, finish_reason = null) => 'data: ' + JSON.stringify({
      id:'test', object:'chat.completion.chunk', model:'stream-test',
      choices:[{index:0,delta:{content},finish_reason}],
    }) + '\n\n';
    res.write(chunk('before-switch'));
    await resume.promise;
    res.end(chunk('after-switch', 'stop') + 'data: [DONE]\n\n');
  });
  provider.listen(0, '127.0.0.1');
  await once(provider, 'listening');
  t.after(() => { resume.resolve(); provider.closeAllConnections(); provider.close(); });
  const [registered] = await api('/__byok-api__/api/models','POST',{models:[{
    type:'openai', model_id:'stream-test', display_name:'Stream', openai_endpoint:'/v1/chat/completions',
    base_url:'http://127.0.0.1:'+provider.address().port+'/v1', api_key:'fixture', tooltip_data:'test',
  }]});
  const route = '/__byok-native__/models/'+encodeURIComponent('byok:'+registered.model_hash)+'/v1/chat/completions';
  const response = await request(route,'POST',{model:'stream-test',stream:true,messages:[{role:'user',content:'hello'}]},apiKey);
  const stream = response.body.getReader();
  const decoder = new TextDecoder();
  let body = '';
  while (!body.includes('before-switch')) {
    const part = await stream.read();
    assert.equal(part.done,false,'stream closed before the first reply');
    body += decoder.decode(part.value);
  }
  await fs.writeFile(draft, source('two'));
  const pending = cli('activate');
  const end = Date.now()+10000;
  while ((await api(service)).activation?.state !== 'waiting') {
    assert.ok(Date.now()<end, 'expected waiting until the model stream completes');
    await delay(50);
  }
  const during = result(await cli('status'));
  assert.equal(during.activation.state,'waiting');
  assert.equal(during.pid,initial.service_pid);
  // Later saves must not sneak into a preflighted activation.
  await fs.writeFile(draft,source('not validated'));
  const repeat=await cli('activate');
  assert.notEqual(repeat.code,0);
  assert.equal((await api(service)).activation.id,during.activation.id);
  resume.resolve();
  for (;;) {
    const part = await stream.read();
    if (part.done) break;
    body += decoder.decode(part.value);
  }
  assert.match(body, /before-switch[\s\S]*after-switch[\s\S]*\[DONE\]/);
  assert.equal(calls,1);
  assert.equal(result(await pending).activation.state,'active');
  assert.equal(await current(),'two');

  const broken = source('three',true);
  await fs.writeFile(draft,broken);
  result(await cli('check'));
  const rollback = result(await cli('activate'),false);
  assert.equal(rollback.activation.state,'rolledBack');
  assert.match(rollback.activation.message,/fixture startup failed/);
  assert.equal((await api(service)).activation.state,'rolledBack');
  assert.equal(await current(),'two');
  assert.equal(await fs.readFile(draft,'utf8'),broken);
  assert.equal((await enable(false)).integration,'disabled');
  assert.equal((await enable(true)).integration,'enabled');
  assert.equal(await current(),'two');
  await fs.writeFile(draft,source('deferred'));
  await api(service,'POST','apply');
  assert.equal((await api(service)).pendingActivation,true);
  await enable(true);
  assert.equal(await current(),'two');
  await enable(false);
  await enable(true);
  assert.equal(await current(),'deferred');
  assert.equal((await api(service)).pendingActivation,false);
  assert.equal((await enable(false)).integration,'disabled');
});
