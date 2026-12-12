// Run with CURSOR_BYOK_TEST_SERVER pointing at a locally built cursor-server.
// Uses an isolated editor fixture without registering a proxy or trusting a certificate.
import assert from 'node:assert/strict';
import {execFile, spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import fs from 'node:fs/promises';
import {promisify} from 'node:util';
import {tmpdir} from 'node:os';
import path from 'node:path';
import test from 'node:test';

const control = '/__byok-api__/api/harness/cursor';
const service = control + '/service';
const exec = promisify(execFile);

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
  const api = async (route, method='GET', value) => {
    const response = await fetch(origin+route,{
      method, headers:{'content-type':'application/json'}, body:JSON.stringify(value),
      signal:AbortSignal.timeout(25000), redirect:'error',
    });
    assert.ok(response.ok, route+' HTTP '+response.status);
    return response.json();
  };
  const workspace = await api(service+'/workspace','POST',null);
  assert.equal(await fs.realpath(workspace),path.join(root,'native-agent/service/workspace'));
  const cli = (...args) => exec(process.execPath, ['byok.cjs', ...args], {
    cwd:workspace,env,windowsHide:true,timeout:25000,
  }).then(({stdout})=>stdout);
  return {root,api,cli,workspace};
}

test('the CLI checks an editable native driver and only saves while takeover is off', {timeout:60000}, async t=>{
  const {root,api,cli,workspace} = await start(t);
  const file = name => path.join(workspace,name);
  assert.deepEqual((await fs.readdir(workspace)).filter(name=>name.endsWith('.md')), ['AGENTS.md']);
  assert.match(await cli('guide'), /modelRpcAliases/);
  assert.equal(await cli('reference','driver/patch.mjs'),await fs.readFile(file('driver/patch.mjs'),'utf8'));
  assert.equal(JSON.parse(await cli('installation')).product.version,'1.2.3');

  // Simulate a BYOK upgrade. On Windows the CLI holds its working directory open.
  const marker = file('.byok-workspace-defaults.json');
  const stamps = JSON.parse(await fs.readFile(marker,'utf8'));
  const original = await fs.readFile(file('service.mjs'),'utf8');
  const locations = [workspace];
  if (process.platform === 'win32') locations.push(path.join(path.dirname(workspace),'Workspace','driver'));
  for (const cwd of locations) {
    for (const name of ['service.mjs','obsolete.mjs']) {
      await fs.writeFile(file(name),'// previous default');
      stamps[name] = createHash('sha256').update('// previous default').digest('hex');
    }
    await fs.writeFile(marker,JSON.stringify(stamps));
    // The CLI must reach the real preflight, even when its cwd is a subdirectory.
    const script = path.relative(cwd,file('byok.cjs'));
    await assert.rejects(exec(process.execPath, [script,'check'], {cwd,windowsHide:true,timeout:25000}), /Cursor native entry/);
    assert.equal(await fs.readFile(file('service.mjs'),'utf8'),original);
    assert.ok(!(await fs.readdir(workspace)).includes('obsolete.mjs'));
  }
  assert.equal((await api(service)).customized,false);

  // Stand in for Cursor's private installation only. Exercise the real service,
  // driver launcher, model binding, selection storage and CLI status.
  const driver = `
    import {readFileSync} from 'node:fs';
    import {builtin} from './vendor.bundle.mjs';
    const {payload} = JSON.parse(readFileSync(0,'utf8'));
    if (process.argv[4] !== 'check-adapter' || !payload.providerCatalog.data.length) throw Error('unexpected check');
    const version = '1.2.3';
    console.log(JSON.stringify({version,commit:'fixture',modelRpcAliases:{},defaultModelRequestFields:{},
      updateRequest:builtin.updateRequest({version})}));
  `;
  await fs.writeFile(file('driver/install.mjs'),driver);
  assert.equal(JSON.parse(await cli('check')).cursor.version,'1.2.3');
  const files = await fs.readdir(path.join(root,'native-agent'));
  assert.ok(!files.includes('driver-code') && !files.includes('driver-packages'));

  // A gateway-only draft must not be silently reinterpreted as permission to install.
  const retired = file('byok-package.json');
  await fs.writeFile(retired,JSON.stringify({version:2,binding:'native',hostResources:[]}));
  await assert.rejects(cli('activate'));
  assert.equal((await api(service)).customized,false);
  await fs.unlink(retired);

  const saved = JSON.parse(await cli('activate'));
  assert.equal(saved.activation.state,'saved');
  assert.equal(saved.integration,'disabled');
  assert.equal(saved.pid,null);
  assert.equal(saved.customized,true);
  const broken = 'throw Error("invalid draft")';
  await fs.writeFile(file('service.mjs'),broken);
  await assert.rejects(cli('activate'), /invalid draft/);
  const status = JSON.parse(await cli('status'));
  assert.equal(status.activation.state,'failed');
  assert.equal(status.managedDriver.sha256,saved.managedDriver.sha256);
  assert.equal((await api(service,'POST','builtin')).customized,false);
  assert.equal(await fs.readFile(file('service.mjs'),'utf8'),broken);
  assert.equal(await fs.readFile(file('driver/install.mjs'),'utf8'),driver);
});
