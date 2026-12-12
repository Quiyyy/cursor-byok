import {builtin} from './vendor.bundle.mjs';
// Install/restore native routing and new-conversation entry points. No Cursor code is distributed.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { fileURLToPath, pathToFileURL } from 'node:url';
import Module, { createRequire } from 'node:module';
import { BundlePatch, UnsupportedOptionalBoundary } from './bundle-patch.mjs';
import { patchAgentHost, patchLocalRuntime } from './patch.mjs';
import { buildCatalog, validateWireMessage } from './catalog.mjs';
import { loadCursorAdapter } from './adapter-runtime.mjs';
import {hasDiscoveredModel} from './route.cjs';
import {compileStructureFeatures} from './structure-features.mjs';
import { patchWorkbench, patchHostEnablement, workbenchHostStructure } from './workbench.mjs';
import { exposeHostSearch } from './search-patch.mjs';
import { patchHostControl, hostControlChunks } from './control-patch.mjs';
const {requiredFiles} = JSON.parse(fs.readFileSync(new URL('./driver.json', import.meta.url), 'utf8'));
const {host, runtime, workbench, product, ...extraFiles} = requiredFiles;
const baseFiles = [host, runtime, workbench, product];
const runtimeImport = path.posix.relative(path.posix.dirname(host), runtime);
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
function nativeBundles(host, runtime, owner, directory, cache, adapter) {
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
  const local = patchLocalRuntime(runtime.original, bridge, path.join(directory, 'search.cjs'), adapter.pickerExports, adapter.modelDiscoveryExports);
  const main = new BundlePatch(host.original);
  const chunk = separate ? new BundlePatch(owner.original) : main;
  const moduleId = patchHostControl(chunk, adapter.structureFeatures.host);
  const chunkIds = separate ? hostControlChunks(main, Number(path.basename(owner.file, '.js'))) : [];
  const bindSearch = patchAgentHost(main, bridge, {moduleId, chunkIds, runtimeImport});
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

function hostStructure(app, readEntry, main, probes) {
  const hostDirectory = path.dirname(baseFiles[0]);
  const chunks = fs.readdirSync(path.join(app, hostDirectory)).filter(file => /^\d+\.js$/.test(file));
  function summarize(parts) {
    const candidates = [];
    const facts = {parts:0, turnContexts:0, stateNotifications:0, controlPairs:0};
    for (const part of parts) {
      const [context, notifications] = probes.host(part.original);
      facts.parts++;
      if (context) facts.turnContexts++;
      if (notifications) facts.stateNotifications++;
      if (context && notifications) candidates.push(part);
    }
    facts.controlPairs = candidates.length;
    return {candidates, facts};
  }
  const entry = summarize([main]);
  const numbered = summarize(chunks.map(file => readEntry(`${hostDirectory}/${file}`)));
  return {hostDirectory, chunks, entry, numbered, facts:{entry:entry.facts, chunks:numbered.facts}};
}

function prepare(app, directory, readEntry, cache, adapter) {
  const entries = baseFiles.map(readEntry);
  const probes = compileStructureFeatures(adapter.structureFeatures);
  const host = hostStructure(app, readEntry, entries[0], probes);
  const {hostDirectory, chunks} = host;
  const hostLayout = adapter.recognizeHostLayout(host.facts);
  const candidates = hostLayout === 'entry' ? host.entry.candidates : hostLayout === 'lazy-chunk' ? host.numbered.candidates : [];
  if (candidates.length !== 1 || host.entry.candidates.length + host.numbered.candidates.length !== 1) {
    throw Error(`Unsupported Host layout ${JSON.stringify(hostLayout)}: expected one native turn control bundle. Observed ${JSON.stringify(host.facts)}; check recognizeHostLayout.`);
  }
  const owner = candidates[0];
  const boundary = workbenchHostStructure(entries[2].original,adapter.structureFeatures.workbench);
  const workbenchFacts = probes.workbench(entries[2].original);
  const workbenchLayout = adapter.recognizeWorkbenchLayout(workbenchFacts);
  if (!((workbenchLayout === 'combined' && workbenchFacts.combinedAssignments === 1 && workbenchFacts.topologyAssignments === 0)
    || (workbenchLayout === 'split' && workbenchFacts.topologyAssignments === 1 && workbenchFacts.combinedAssignments === 0 && workbenchFacts.hostQueries === 1))) {
    throw Error(`Unsupported Workbench layout ${JSON.stringify(workbenchLayout)} for Agent Host enablement. Observed ${JSON.stringify(workbenchFacts)}; check structureFeatures and recognizeWorkbenchLayout.`);
  }
  const enabledWorkbench = patchHostEnablement(entries[2].original, boundary, workbenchLayout);
  const {sources, webSearch, chunkIds, cached} = nativeBundles(entries[0], entries[1], owner, directory, cache, adapter);
  const dependencies = Object.values(extraFiles).map(file => ({file, sha256:hash(readEntry(file).original)}));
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
  const checksumKey = path.posix.relative('out', baseFiles[2]);
  if (product.checksums?.[checksumKey]) {
    product.checksums[checksumKey] = crypto.createHash('sha256').update(generated[2]).digest('base64').replace(/=+$/, '');
  }
  generated.push(JSON.stringify(product, null, 2));
  if (owner.file !== baseFiles[0]) generated.push(sources[2]);
  return {files, current, originals, generated, product, cached, dependencies, layouts:{host:hostLayout,workbench:workbenchLayout}, capabilities: {defaultModel, webSearch}};
}

// Preflight exercises native model factories without starting an Agent.
export async function check(appPath, directory, originalFiles = new Map(), adapter = builtin) {
  const app = fs.realpathSync(appPath);
  return checkEntries(app, directory, file => {
    const original = originalFiles.get(file) ?? readSource(app, file);
    return {file, original, current:original};
  }, adapter);
}

async function checkEntries(app, directory, readEntry, adapter, reportLayouts = false) {
  const assets = process.argv.includes('--package-preflight') ? path.dirname(fileURLToPath(import.meta.url)) : directory;
  const {files, originals, generated, product, capabilities, dependencies, layouts} = prepare(app, assets, readEntry, undefined, adapter);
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
    const metadata = await native.__byokRefreshModels({baseUrl:'http://127.0.0.1:1/v1', apiKey:'fixture', fetchImpl:async()=>Response.json(adapter.providerCatalog([{...model,object:'model',api_types:['openai_responses'],capabilities:{context_length:200000,supports_tool_use:true,supports_streaming:true}}]))});
    if (!hasDiscoveredModel(metadata,model.id,adapter.modelDiscoveryLists)) throw Error('Native provider discovery did not return the fixture model; check providerCatalog and modelDiscoveryLists');
    const models = [{...model, cursorId:'byok:check', source:'BYOK check', supportsVision:false,
      extendedCapabilitiesDetected:true, reasoningEfforts:[], supportsFast:false}];
    const catalog = buildCatalog(native, models, adapter);
    checkModelQueries(adapter, models);
    checkCatalogMerges(adapter, catalog.replies);
    const details = native.__byokCreateModelDetails(model.id);
    if (!catalog.available[0] || !catalog.usable[0]) throw Error('Native model serialization check failed');
    const Client = native.__byokLocalAgentClient();
    const client = new Client({localProvider:{kind:'http',endpoints:[{baseUrl:'http://127.0.0.1:1/v1',apiKey:'fixture'}]}, defaultModel:details, availableModels:()=>[details], privacyMode:2, customHeaders:{}, maxRetries:10, enableSmartModeClassifier:true});
    if (typeof client.run !== 'function') throw Error('Native client Run entry is unavailable');
  } finally { Module._load = load; }
  return {version:product.version, commit:product.commit, capabilities, ...(reportLayouts ? {layouts} : {}), files:files.map((file,i)=>({file,sha256:hash(originals[i])})).concat(dependencies)};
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
export async function recheck(app, directory, checkLayout = true, adapter = builtin) {
  const originals = checkLayout ? new Map() : undefined;
  const manifest = verifiedManifest(app, directory, originals);
  if (originals && !isDeepStrictEqual(await check(app, directory, originals, adapter), installationCheck(manifest))) {
    throw Error('Cursor runtime no longer matches the installed preflight');
  }
  return installationCheck(manifest, 'patched');
}
function originalReader(app, base, previous) {
  return file => {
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
}

function workspaceReader(app, directory) {
  const base = path.join(directory, 'installations', hash(app));
  const manifest = path.join(base, 'manifest.json');
  return originalReader(app, base, fs.existsSync(manifest) ? JSON.parse(read(manifest)) : undefined);
}

function inspectStructure(appPath, directory, adapter) {
  const app = fs.realpathSync(appPath);
  const readEntry = workspaceReader(app, directory);
  const {version, commit} = JSON.parse(readEntry(baseFiles[3]).original);
  const probes = compileStructureFeatures(adapter.structureFeatures);
  const host = hostStructure(app, readEntry, readEntry(baseFiles[0]), probes);
  return {version, commit, host:host.facts, workbench:probes.workbench(readEntry(baseFiles[2]).original),
    features:adapter.structureFeatures, modelRpcAliases:adapter.modelRpcAliases};
}

export async function checkWorkingCopy(appPath, directory, adapter) {
  const app = fs.realpathSync(appPath);
  return checkEntries(app, directory, workspaceReader(app, directory), adapter, true);
}

export function install(appPath, directory, restore = false, revision, adapter = builtin) {
  directory = path.resolve(directory);
  const app = fs.realpathSync(appPath);
  const base = path.join(directory, 'installations', hash(app));
  fs.mkdirSync(base, {
    recursive: true
  });
  const manifestPath = path.join(base, 'manifest.json');
  const previous = fs.existsSync(manifestPath) ? JSON.parse(read(manifestPath)) : undefined;
  const readEntry = originalReader(app, base, previous);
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
  const {files, current, originals, generated, product, cached, capabilities, dependencies} = prepare(app, process.argv.includes('--driver-assets') ? path.dirname(fileURLToPath(import.meta.url)) : directory, readEntry, cache, adapter);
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
    bridgeProfile:{modelDiscoveryLists:adapter.modelDiscoveryLists},
    ...manifest
  };
}
function defaultModelReply(adapter, sample) {
  const bytes = adapter.encodeDefaultModelReply(sample);
  validateReply(bytes, 'encodeDefaultModelReply', sample.request?.path ?? sample.method);
  return bytes;
}

function validateReply(bytes, name, path) {
  try {
    if (!Array.isArray(bytes) || bytes.some(byte => !Number.isInteger(byte) || byte < 0 || byte > 255)) {
      throw Error('expected a byte array');
    }
    if (name === 'mergeCatalogReply' && !bytes.length) throw Error('empty catalog');
    validateWireMessage(Buffer.from(bytes));
  } catch (e) {
    throw Error(`${name} for ${path}: ${e.message}`);
  }
}

function pathsFor(adapter, method, defaults) {
  const paths = new Set(defaults);
  for (const [path, target] of Object.entries(adapter.modelRpcAliases ?? {})) {
    if (target === method) paths.add(path);
  }
  return paths;
}

export function defaultModelSamples(adapter, samples) {
  return samples.flatMap(sample => Array.from(pathsFor(adapter, sample.method, [sample.request.path]), path => {
    const row = {...sample, request:{...sample.request, path}};
    return {...row, encoded:defaultModelReply(adapter, row)};
  }));
}

export function checkModelQueries(adapter, configured) {
  for (const path of pathsFor(adapter,'ModelQuery',[])) {
    if (!adapter.modelQuery) throw Error(`Missing modelQuery() for ${path}`);
    for (const models of [configured, []]) {
      const bytes = adapter.modelQuery({request:{path,payload:[]}, models});
      validateReply(bytes, 'modelQuery', path);
    }
  }
}

export function checkCatalogMerges(adapter, replies) {
  if (!adapter.mergeCatalogReply) return;
  for (const [method, key, paths] of [
    ['AvailableModels', 'available', ['/aiserver.v1.AiService/AvailableModels']],
    ['GetUsableModels', 'usable', ['/agent.v1.AgentService/GetUsableModels','/aiserver.v1.AiService/GetUsableModels']],
  ]) {
    const local = [...Buffer.from(replies[key], 'base64')];
    for (const path of pathsFor(adapter, method, paths)) {
      for (const upstream of [[], local]) {
        const bytes = adapter.mergeCatalogReply({method,request:{path,payload:[]},local,upstream});
        validateReply(bytes, 'mergeCatalogReply', path);
      }
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let adapter = builtin;
  try {
    const mode = process.argv[4];
    const input = process.argv.includes('--adapter-stdin') ? JSON.parse(fs.readFileSync(0, 'utf8')) : undefined;
    if (input && mode !== 'inspect-structure') adapter = await loadCursorAdapter(input.source);
    if (mode === 'inspect-structure' || mode === 'inspect-draft-structure') {
      console.log(JSON.stringify(inspectStructure(process.argv[2], process.argv[3], adapter)));
    } else if (mode === 'default-model-request-fields') {
      console.log(JSON.stringify(adapter.defaultModelRequestFields));
    } else if (mode === 'default-model-reply') {
      console.log(JSON.stringify(defaultModelReply(adapter, input.payload)));
    } else if (mode === 'default-model-samples') {
      console.log(JSON.stringify(defaultModelSamples(adapter, input.payload)));
    } else if (mode === 'update-request') {
      console.log(JSON.stringify(adapter.updateRequest(input ? input.payload : JSON.parse(fs.readFileSync(0, 'utf8')))));
    } else if (mode === 'update-metadata') {
      const metadata = input ? input.payload : JSON.parse(fs.readFileSync(0, 'utf8'));
      console.log(JSON.stringify(adapter.readUpdate(metadata)));
    } else if (mode === 'check-adapter') {
      const payload = input?.payload;
      const defaultModelSamplesResult = defaultModelSamples(adapter, payload?.samples ?? payload ?? []);
      const candidate = payload?.providerCatalog === undefined ? adapter : {...adapter, providerCatalog:()=>payload.providerCatalog};
      const native = await checkWorkingCopy(process.argv[2], process.argv[3], candidate);
      console.log(JSON.stringify({...native, updateRequest:adapter.updateRequest({version:native.version}), defaultModelSamples:defaultModelSamplesResult, modelRpcAliases:adapter.modelRpcAliases, defaultModelRequestFields:adapter.defaultModelRequestFields}));
    } else if (mode === 'check') {
      const payload = input ? input.payload : process.argv.includes('--catalog-stdin') ? JSON.parse(fs.readFileSync(0, 'utf8')) : null;
      const candidate = payload?.providerCatalog === undefined ? adapter : {...adapter, providerCatalog:()=>payload.providerCatalog};
      console.log(JSON.stringify(await check(process.argv[2], process.argv[3], new Map(), candidate)));
    } else if (process.argv[4] === 'verify') {
      console.log(JSON.stringify(verify(process.argv[2], process.argv[3])));
    } else if (['recheck', 'verify-active'].includes(process.argv[4])) {
      console.log(JSON.stringify(await recheck(process.argv[2], process.argv[3], process.argv[4] === 'recheck', adapter)));
    } else if (mode === 'catalog' || mode === 'catalog-replies') {
      // The exported native picker factory owns effort choices and model-family defaults.
      const models = input ? input.payload : JSON.parse(fs.readFileSync(0, 'utf8'));
      const original = Module._load;
      Module._load = function (id, ...args) {
        return id === 'vscode' ? {} : original.call(this, id, ...args);
      };
      const library = createRequire(import.meta.url)(path.join(process.argv[2], baseFiles[1]));
      const catalog = buildCatalog(library, models, adapter);
      console.log(JSON.stringify(mode === 'catalog-replies' ? catalog.replies : catalog));
    } else if (mode === undefined || mode === 'restore' || mode === 'install') {
      console.log(JSON.stringify(install(process.argv[2], process.argv[3], mode === 'restore', process.argv[5], adapter)));
    } else throw Error(`Unknown native installer command: ${mode}`);
  } catch (error) {
    console.error(error.message);
    // Cache a completed incompatibility check. Filesystem and process errors can be retried.
    const checking = ['verify-active', 'recheck'].includes(process.argv[4]);
    process.exitCode = checking && (!error.code || error.code === 'BABEL_PARSER_SYNTAX_ERROR') ? 2 : 1;
  } finally {
    adapter.dispose?.();
  }
}
