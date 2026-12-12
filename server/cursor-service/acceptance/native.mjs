// Run against an isolated copy of the Windows Cursor installation supplied by the maintainer.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

assert.equal(process.platform, 'win32');
assert.ok(process.argv[2], 'Pass the path to Cursor resources/app');
const source = fs.realpathSync(process.argv[2]);
const run = (cmd, args, options) => execFileSync(cmd, args, {
  encoding:'utf8', windowsHide:true, maxBuffer:16*1024*1024, stdio:['ignore','pipe','inherit'], ...options,
});
const build = run('cargo', ['test','--locked','-p','cursor-server','--lib','--no-run','--message-format=json-render-diagnostics']);
const host = build.trim().split('\n').map(line => JSON.parse(line)).find(r => r.profile?.test && r.executable);
assert.ok(host, 'Missing test executable');

const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'byok-native-accept-'));
const app = path.join(root,'editor/resources/app'), data = path.join(root,'data'), profile = path.join(root,'profile');
try {
  for (const file of ['product.json','out/vs/workbench/workbench.desktop.main.js',
    'extensions/cursor-agent-host/dist','extensions/cursor-local-agent-runtime',
    'extensions/cursor-agent-exec/dist/node_modules','resources/helpers/node.exe']) {
    fs.cpSync(path.join(source,file), path.join(app,file), {recursive:true, dereference:true});
  }
  fs.mkdirSync(profile);
  fs.mkdirSync(data);
  fs.copyFileSync(fileURLToPath(new URL('./native-turn.cjs', import.meta.url)),path.join(root,'native-turn.cjs'));
  const output = run(host.executable, ['--ignored','--nocapture','--exact','local_app::native_conversation_acceptance::native_conversation'], {
    cwd:root, timeout:180000,
    // Windows resolves this spelling to the same installation. Its backups must match too.
    env:{...process.env, BYOK_NATIVE_ACCEPTANCE_KIT:root, CURSOR_APP_DIR:path.join(root,'Editor/resources/app'), CURSOR_BYOK_DATA_DIR:data,
      CURSOR_DATABASE_URL:'sqlite://'+path.join(data,'test.db'), CURSOR_LISTEN_ADDR:'127.0.0.1:0',
      CURSOR_CONSOLE_DIR:undefined, CURSOR_CONSOLE_PROXY:undefined, CURSOR_BYOK_SERVICE_NODE:process.execPath,
      APPDATA:profile, LOCALAPPDATA:profile, USERPROFILE:profile, HOME:profile, NO_PROXY:'127.0.0.1,localhost'},
  });
  console.log(output);
  assert.match(output,/1 passed/);
} finally {
  assert.equal(fs.realpathSync(root), root);
  await fs.promises.rm(root,{recursive:true,force:true,maxRetries:10,retryDelay:400});
}
