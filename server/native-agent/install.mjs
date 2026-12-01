// Install/restore native routing and new-conversation entry points. No Cursor code is distributed.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { pathToFileURL } from 'node:url';
import Module, { createRequire } from 'node:module';
import { BundlePatch, UnsupportedOptionalBoundary } from './bundle-patch.mjs';
import { patchAgentHost, patchLocalRuntime } from './patch.mjs';
import { catalogEntry } from './catalog.mjs';
import { patchWorkbench, patchHostEnablement } from './workbench.mjs';
import { exposeHostSearch } from './search-patch.mjs';
import { patchHostControl, hostControlChunks } from './control-patch.mjs';
const baseFiles = ['extensions/cursor-agent-host/dist/main.js', 'extensions/cursor-local-agent-runtime/dist/main.js', 'out/vs/workbench/workbench.desktop.main.js', 'product.json'];
const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const read = file => fs.readFileSync(file, 'utf8');
function write(file, bytes) {
  const temporary = `${file}.byok-tmp`;
  fs.writeFileSync(temporary, bytes);
  fs.renameSync(temporary, file);
}
function readSource(app, file) {
  const resolved = fs.realpathSync(path.join(app, file));
  if (!resolved.startsWith(app + path.sep) || fs.statSync(resolved).nlink > 1) throw Error('Cursor runtime must be an independent installed file');
  return read(resolved);
}
// Only the native bundles need expensive full-file AST transforms. The Workbench
// and product checksum are cheap to regenerate from the current installation.
function nativeBundles(host, runtime, owner, directory, cache) {
  const separate = owner.file !== host.file;
  const inputs = separate ? [host, runtime, owner] : [host, runtime];
  const key = cache && hash(JSON.stringify([cache.revision, directory,
    ...inputs.map(entry => [entry.file, hash(entry.original)])]));
  if (cache) {
    try {
      const saved = JSON.parse(read(cache.file));
      if (saved.key === key && Array.isArray(saved.chunkIds) && saved.chunkIds.every(Number.isSafeInteger) && typeof saved.webSearch === 'boolean' && saved.files.length === inputs.length &&
          saved.files.every(file => typeof file.source === 'string' && hash(file.source) === file.sha256)) {
        return {sources: saved.files.map(file => file.source), webSearch: saved.webSearch, chunkIds: saved.chunkIds, cached: true};
      }
    } catch { /* A missing or damaged cache can be regenerated from the installation. */ }
  }

  const bridge = path.join(directory, 'route.cjs');
  const local = patchLocalRuntime(runtime.original, bridge, path.join(directory, 'search.cjs'));
  const main = new BundlePatch(host.original);
  const chunk = separate ? new BundlePatch(owner.original) : main;
  const moduleId = patchHostControl(chunk);
  const chunkIds = separate ? hostControlChunks(main, Number(path.basename(owner.file, '.js'))) : [];
  const bindSearch = patchAgentHost(main, bridge, {moduleId, chunkIds});
  // Search spans up to three files. Keep its changes together, or retain each
  // bundle's original search behavior while applying just the core edits.
  let webSearch = local.withSearch !== undefined;
  if (webSearch) {
    const hostEdits = main.edits.length, chunkEdits = chunk.edits.length;
    try {
      bindSearch(exposeHostSearch(chunk));
    } catch (error) {
      if (!(error instanceof UnsupportedOptionalBoundary)) throw error;
      main.edits.length = hostEdits;
      chunk.edits.length = chunkEdits;
      webSearch = false;
    }
  }
  const sources = [main.apply(), webSearch ? local.withSearch : local.core];
  if (separate) sources.push(chunk.apply());
  if (cache) {
    try {
      write(cache.file, JSON.stringify({key, webSearch, chunkIds, files: sources.map(source => ({source, sha256: hash(source)}))}));
    } catch (error) {
      console.error('Could not save Cursor native patch cache:', error.message);
    }
  }
  return {sources, webSearch, chunkIds, cached: false};
}

function prepare(app, directory, readEntry, cache) {
  const entries = baseFiles.map(readEntry);
  const hostDirectory = path.dirname(baseFiles[0]);
  const chunks = fs.readdirSync(path.join(app, hostDirectory)).filter(file => /^\d+\.js$/.test(file));
  const candidates = [entries[0], ...chunks.map(file => readEntry(`${hostDirectory}/${file}`))].filter(entry =>
    entry.original.includes('contextInjection:') && entry.original.includes('onInjectionStateChange'));
  if (candidates.length !== 1) throw Error('Unsupported Cursor: expected one native turn control bundle');
  const owner = candidates[0];
  const {sources, webSearch, chunkIds, cached} = nativeBundles(entries[0], entries[1], owner, directory, cache);
  const dependencies = [];
  for (const id of chunkIds) {
    const name = `${id}.js`;
    if (!chunks.includes(name)) throw Error(`Missing Cursor Host dependency: ${name}`);
    const file = `${hostDirectory}/${name}`;
    if (file !== owner.file) dependencies.push({file, sha256:hash(readEntry(file).original)});
  }
  if (owner.file !== baseFiles[0]) entries.push(owner);
  const files = entries.map(entry => entry.file);
  const current = entries.map(entry => entry.current);
  const originals = entries.map(entry => entry.original);
  const enabledWorkbench = patchHostEnablement(originals[2]);
  let workbench = enabledWorkbench, defaultModel = true;
  try {
    workbench = patchWorkbench(enabledWorkbench);
  } catch (error) {
    // The optional Workbench locator parses small candidate expressions cut out
    // of a bundle. A changed call shape can leave an unparseable fragment.
    if (!(error instanceof UnsupportedOptionalBoundary) && error.code !== 'BABEL_PARSER_SYNTAX_ERROR') throw error;
    defaultModel = false;
  }
  const generated = [sources[0], sources[1], workbench];
  const product = JSON.parse(originals[3]);
  if (product.checksums?.['vs/workbench/workbench.desktop.main.js']) {
    product.checksums['vs/workbench/workbench.desktop.main.js'] = crypto.createHash('sha256').update(generated[2]).digest('base64').replace(/=+$/, '');
  }
  generated.push(JSON.stringify(product, null, 2));
  if (owner.file !== baseFiles[0]) generated.push(sources[2]);
  return {files, current, originals, generated, product, cached, dependencies, capabilities: {defaultModel, webSearch}};
}

// Preflight exercises native model factories without starting an Agent.
export async function check(appPath, directory, originalFiles = new Map()) {
  const app = fs.realpathSync(appPath);
  const {files, originals, generated, product, capabilities, dependencies} = prepare(app, directory, file => {
    const original = originalFiles.get(file) ?? readSource(app, file);
    return {file, original, current:original};
  });
  const filename = path.join(app, baseFiles[1]);
  const library = new Module(filename);
  library.filename = filename;
  library.paths = Module._nodeModulePaths(path.dirname(filename));
  const load = Module._load;
  try {
    Module._load = function(id, ...args) { return id === 'vscode' ? {} : load.call(this, id, ...args); };
    library._compile(generated[1], filename);
    const native = library.exports;
    const model = {id:'gpt-5.4', displayName:'BYOK check', contextLength:200000};
    const metadata = await native.__byokRefreshModels({baseUrl:'http://127.0.0.1:1/v1', apiKey:'fixture', fetchImpl:async()=>Response.json({data:[{...model,object:'model',api_types:['openai_responses'],capabilities:{context_length:200000,supports_tool_use:true,supports_streaming:true}}]})});
    if (!metadata.allModelIds.includes(model.id)) throw Error('Native model metadata check failed');
    const [entry] = native.__byokModelCatalog([model]);
    const details = native.__byokCreateModelDetails(model.id);
    if (!entry?.toBinary().length || !details.toBinary().length) throw Error('Native model serialization check failed');
    const Client = native.__byokLocalAgentClient();
    const client = new Client({localProvider:{kind:'http',endpoints:[{baseUrl:'http://127.0.0.1:1/v1',apiKey:'fixture'}]}, defaultModel:details, availableModels:()=>[details], privacyMode:2, customHeaders:{}, maxRetries:10, enableSmartModeClassifier:true});
    if (typeof client.run !== 'function') throw Error('Native client Run entry is unavailable');
  } finally { Module._load = load; }
  return {version:product.version, commit:product.commit, capabilities, files:files.map((file,i)=>({file,sha256:hash(originals[i])})).concat(dependencies)};
}

function verifiedManifest(appPath, directory, originalFiles) {
  const app = fs.realpathSync(appPath), base = path.join(directory, 'installations', hash(app));
  const manifest = JSON.parse(read(path.join(base, 'manifest.json')));
  for (const [i, entry] of manifest.files.entries()) {
    const original = read(path.join(base, `original-${i}.js`));
    if (hash(readSource(app, entry.file)) !== entry.patched || hash(original) !== entry.original) throw Error(`Cursor BYOK installed file verification failed: ${entry.file}`);
    originalFiles?.set(entry.file, original);
  }
  const dependencies = manifest.dependencies ?? [];
  for (const entry of dependencies) {
    if (hash(readSource(app, entry.file)) !== entry.sha256) throw Error(`Cursor Host dependency changed: ${entry.file}`);
  }
  return manifest;
}
function installationCheck(manifest, digest = 'original') {
  return {version:manifest.version, commit:manifest.commit, capabilities:manifest.capabilities,
    files:manifest.files.map(entry=>({file:entry.file,sha256:entry[digest]})).concat(manifest.dependencies ?? [])};
}
export function verify(app, directory) {
  return installationCheck(verifiedManifest(app, directory));
}
export async function recheck(app, directory, checkLayout = true) {
  const originals = checkLayout ? new Map() : undefined;
  const manifest = verifiedManifest(app, directory, originals);
  if (originals && !isDeepStrictEqual(await check(app, directory, originals), installationCheck(manifest))) {
    throw Error('Cursor runtime no longer matches the installed preflight');
  }
  return installationCheck(manifest, 'patched');
}
export function install(appPath, directory, restore = false, revision) {
  directory = path.resolve(directory);
  const app = fs.realpathSync(appPath);
  const base = path.join(directory, 'installations', hash(app));
  fs.mkdirSync(base, {
    recursive: true
  });
  const manifestPath = path.join(base, 'manifest.json');
  const previous = fs.existsSync(manifestPath) ? JSON.parse(read(manifestPath)) : undefined;
  const readEntry = file => {
    const current = readSource(app, file);
    const index = previous?.files.findIndex(entry => entry.file === file) ?? -1;
    if (previous?.files[index]?.patched !== hash(current)) {
      if (['__byokLocalAgentClient', '__byok.client', '__byokNewComposerDefault', '__byokControl'].some(marker => current.includes(marker))) throw Error('Cursor already has an unrecognized BYOK patch; restore its original installation backup first');
      return {file, current, original:current};
    }
    const original = read(path.join(base, `original-${index}.js`));
    if (hash(original) !== previous.files[index].original) throw Error('Cursor BYOK original backup checksum mismatch');
    return {file, current, original};
  };
  // A Cursor upgrade replaces files: never restore an obsolete backup over it.
  if (restore) {
    const entries = (previous?.files.map(entry => entry.file) ?? baseFiles)
      .filter(file => fs.existsSync(path.join(app, file))).map(readEntry);
    entries.forEach(({file, original, current}) => {
      if (original !== current) write(path.join(app, file), original);
    });
    if (fs.existsSync(manifestPath)) fs.unlinkSync(manifestPath);
    return {
      changed: entries.some(entry => entry.original !== entry.current),
      restored: true
    };
  }
  const cache = revision ? {file: path.join(base, 'native-bundles.json'), revision} : undefined;
  const {files, current, originals, generated, product, cached, capabilities, dependencies} = prepare(app, directory, readEntry, cache);
  const manifest = {
    version: product.version,
    commit: product.commit,
    capabilities,
    dependencies,
    files: files.map((file, i) => ({
      file,
      original: hash(originals[i]),
      patched: hash(generated[i])
    }))
  };
  // Prepare every transformation and durable backup before altering the installation.
  originals.forEach((source, i) => write(path.join(base, `original-${i}.js`), source));
  write(manifestPath, JSON.stringify(manifest));
  try {
    files.forEach((file, i) => {
      if (current[i] !== generated[i]) write(path.join(app, file), generated[i]);
    });
  } catch (error) {
    files.forEach((file, i) => {
      if (read(path.join(app, file)) !== current[i]) write(path.join(app, file), current[i]);
    });
    if (previous) write(manifestPath, JSON.stringify(previous));else fs.unlinkSync(manifestPath);
    throw error;
  }
  return {
    changed: generated.some((s, i) => s !== current[i]),
    cached,
    activeCheck: installationCheck(manifest, 'patched'),
    ...manifest
  };
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    if (process.argv[4] === 'check') {
      console.log(JSON.stringify(await check(process.argv[2], process.argv[3])));
    } else if (process.argv[4] === 'verify') {
      console.log(JSON.stringify(verify(process.argv[2], process.argv[3])));
    } else if (['recheck', 'verify-active'].includes(process.argv[4])) {
      console.log(JSON.stringify(await recheck(process.argv[2], process.argv[3], process.argv[4] === 'recheck')));
    } else if (process.argv[4] === 'catalog') {
      // The exported native picker factory owns effort choices and model-family defaults.
      const models = JSON.parse(fs.readFileSync(0, 'utf8'));
      const original = Module._load;
      Module._load = function (id, ...args) {
        return id === 'vscode' ? {} : original.call(this, id, ...args);
      };
      const library = createRequire(import.meta.url)(path.join(process.argv[2], baseFiles[1]));
      const catalog = {
        available: [],
        usable: []
      };
      for (const {
        cursorId,
        source,
        ...model
      } of models) {
        const [entry] = library.__byokModelCatalog([model]);
        if (!entry) throw Error(`Native Cursor cannot describe ${model.id}`);
        const enriched = catalogEntry(entry, {...model, cursorId, source});
        catalog.available.push(Buffer.from(enriched.toBinary()).toString('base64'));
        const details = library.__byokCreateModelDetails(cursorId);
        details.displayModelId = cursorId;
        details.displayName = model.displayName;
        details.displayNameShort = model.displayName;
        catalog.usable.push(Buffer.from(details.toBinary()).toString('base64'));
      }
      console.log(JSON.stringify(catalog));
    } else console.log(JSON.stringify(install(process.argv[2], process.argv[3], process.argv[4] === 'restore', process.argv[5])));
  } catch (error) {
    console.error(error.message);
    // Cache a completed incompatibility check. Filesystem and process errors can be retried.
    const checking = ['verify-active', 'recheck'].includes(process.argv[4]);
    process.exitCode = checking && (!error.code || error.code === 'BABEL_PARSER_SYNTAX_ERROR') ? 2 : 1;
  }
}
