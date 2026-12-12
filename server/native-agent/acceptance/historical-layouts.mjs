// Opt-in Windows acceptance against independently obtained original Cursor installations.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';

const native = fileURLToPath(new URL('../', import.meta.url));
const bundle = path.join(native, 'install.mjs');
const digest = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const frozen = digest(bundle);
function modules(dir) {
  return Object.fromEntries(fs.readdirSync(dir, {withFileTypes:true})
    .filter(entry => entry.isFile() && entry.name.endsWith('.mjs'))
    .map(({name}) => [name, fs.readFileSync(path.join(dir, name), 'utf8')]));
}
const defaults = modules(path.join(native, 'adapter'));
const repaired = process.env.BYOK_TEST_ADAPTER_WORKSPACE ? modules(process.env.BYOK_TEST_ADAPTER_WORKSPACE) : defaults;
const cases = [
  ['3.28.7', '25b52e7d03ebf2d5608914158e119f7992432a30', 'CURSOR_3287_APP', 'combined', 'Host layout'],
  ['3.30.8', '4a44c846d0b817fab060823f93c63ea2861ac190', 'CURSOR_3308_APP', 'split', 'Workbench layout'],
];
for (const [version, commit, variable, workbench, failure] of cases) {
  test(`Cursor ${version}: repair the historical recognition assumption with a frozen installer`, t => {
    assert.ok(process.env[variable], `Set ${variable} to the original resources/app directory`);
    const original = fs.realpathSync(process.env[variable]);
    const product = JSON.parse(fs.readFileSync(path.join(original, 'product.json')));
    assert.equal(product.version, version);
    assert.equal(product.commit, commit);
    const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'byok-history-'));
    t.after(() => fs.rmSync(temp, {recursive:true, force:true, maxRetries:3}));
    const app = path.join(temp, 'app'), data = path.join(temp, 'data');
    for (const file of ['product.json','out/vs/workbench/workbench.desktop.main.js','extensions/cursor-agent-host/dist',
      'extensions/cursor-local-agent-runtime','extensions/cursor-agent-exec/dist/node_modules']) {
      const target = path.join(app, file);
      fs.mkdirSync(path.dirname(target), {recursive:true});
      fs.cpSync(path.join(original, file), target, {recursive:true, dereference:true});
    }
    fs.mkdirSync(data);
    for (const asset of ['route.cjs','search.cjs']) fs.copyFileSync(path.join(native,asset),path.join(data,asset));
    const model = {id:'gpt-5.4', cursorId:'byok:history', displayName:'History test', source:'fixture', contextLength:200000};
    function run(mode, source, expectSuccess = true) {
      assert.equal(digest(bundle), frozen);
      const result = spawnSync(path.join(original,'resources/helpers/node.exe'),
        [bundle, app, data, mode, frozen, '--adapter-stdin'], {
          input:JSON.stringify({source, payload:mode === 'catalog' ? [model] : null}),
          env:{...process.env,ELECTRON_RUN_AS_NODE:'1'}, encoding:'utf8', windowsHide:true, timeout:120000,
        });
      if (result.error) throw result.error;
      if (!expectSuccess) { assert.equal(result.status,1); return result.stderr; }
      assert.equal(result.status,0,result.stderr);
      return JSON.parse(result.stdout);
    }
    // Replay the old assumptions, not a rejection keyed to the Cursor version.
    const oldFunction = workbench === 'combined'
      ? 'export function recognizeHostLayout({entry}) {return entry.controlPairs === 1 ? "entry" : null}'
      : 'export function recognizeWorkbenchLayout({combinedAssignments}) {return combinedAssignments === 1 ? "combined" : null}';
    const old = {...defaults, 'cursor-adapter.mjs':defaults['cursor-adapter.mjs'] + '\n' + oldFunction};
    assert.match(run('check-adapter', old, false),new RegExp(failure));
    const checked = run('check-adapter', repaired);
    assert.deepEqual(checked.layouts, {host:'lazy-chunk', workbench});
    assert.deepEqual(checked.capabilities, {defaultModel:true,webSearch:true});
    const installed = run('install', repaired);
    assert.ok(installed.changed);
    assert.deepEqual(run('recheck', repaired), installed.activeCheck);
    const catalog = run('catalog', repaired);
    for (const messages of [catalog.available, catalog.usable]) {
      assert.equal(messages.length, 1);
      assert.ok(Buffer.from(messages[0],'base64').includes(Buffer.from(model.cursorId)));
    }
    assert.ok(run('restore', repaired).restored);
    for (const {file,sha256} of checked.files) assert.equal(digest(path.join(app,file)),sha256,file);
    t.diagnostic(JSON.stringify({version, commit, layouts:checked.layouts, installer:frozen, restored:installed.files.length}));
  });
}
