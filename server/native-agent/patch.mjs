import {parse, generatorModule as gm, builtin} from './vendor.bundle.mjs';
const {modelDiscoveryExports, pickerExports} = builtin;
// Locate private runtime entry points structurally; keep native state and execution intact.
import { BundlePatch, UnsupportedOptionalBoundary } from './bundle-patch.mjs';
import { patchHostSearch, patchLocalSearch } from './search-patch.mjs';
import { patchLocalControl } from './control-patch.mjs';
const generate = gm.default ?? gm;
export function patchTaskModels(patch, bridgePath) {
  const factories = [];
  patch.visitNodes('FunctionDeclaration', node => {
    const code = patch.source.slice(node.start, node.end);
    if (['parentRequestedModelName:', 'subagentModels:', 'getTaskToolConfig:', 'requireServerSideSubagent:', '.localProvider'].every(marker => code.includes(marker))) factories.push(node);
  });
  if (factories.length !== 1) throw Error('Unsupported Cursor: expected one native Task model factory');
  const factory = factories[0];
  if (factory.async || factory.generator || factory.params.length !== 1 || factory.params[0].type !== 'Identifier') throw Error('Unsupported Cursor Task model factory signature');
  const input = factory.params[0].name;
  patch.replace(factory.start, factory.body.start + 1,
    `function ${factory.id.name}(${input}){return require(${JSON.stringify(bridgePath)}).taskModels(${input},(${input})=>{`);
  patch.replace(factory.body.end - 1, factory.end, '})}');
}
export function patchAgentHost(patch, bridgePath, control) {
  const routers = [],
    adapters = [];
  let factory;
  patch.visit({
    noScope: true,
    Class(p) {
      const code = patch.source.slice(p.node.start, p.node.end);
      if (code.includes('Selected Agent Host turn runtime') && p.node.body.body.some(m => m.key?.name === 'run')) {
        routers.push(p.node);
        const module = p.findParent(v => v.isObjectMethod() && v.node.key.type === 'NumericLiteral');
        if (module?.node.params.length === 3 && module.node.params[2].type === 'Identifier') {
          factory = module.node;
        }
      }
      if (code.includes('this.mintLlmGatewayCredential') && code.includes('this.client.run(')) adapters.push(p.node);
    }
  });
  if (routers.length !== 1 || adapters.length !== 1 || !factory) throw Error('Unsupported Cursor: expected one native turn router and client adapter');
  const method = routers[0].body.body.find(m => m.key?.name === 'run');
  if (!method.async || method.params.length !== 1 || method.params[0].type !== 'Identifier') throw Error('Unsupported Cursor Run signature');
  const turn = method.params[0].name;
  let loader, bindSearch;
  patch.withFactoryScope(factory, scope => {
    loader = scope.scope.generateUid('byokRequire');
    const start = factory.body.directives.at(-1)?.end ?? factory.body.start + 1;
    patch.replace(start, start, `const ${loader}=${factory.params[2].name};`);
    bindSearch = moduleId => patchHostSearch(patch, scope, routers[0], moduleId);
  });
  const injection = `if ((${turn}.runOptions.requestedModel?.modelId||${turn}.modelDetails?.modelId)?.startsWith('byok:')) return require(${JSON.stringify(bridgePath)}).run(${turn}, () => require(${JSON.stringify(control.runtimeImport.startsWith('.') ? control.runtimeImport : './'+control.runtimeImport)}), () => require('vscode').cursor.getPrivacyModeEnum(), this.__byokCreateWebSearch, async()=>{await Promise.all(${JSON.stringify(control.chunkIds)}.map(id=>${loader}.e(id)));return ${loader}(${control.moduleId}).__byokControl;}, (__byok,controlled)=>new ${adapters[0].id.name}(__byok.client).run({...controlled,modelDetails:__byok.details,runOptions:__byok.options}));`;
  const prefix = parse(`async function inject(){${injection}}`).program.body[0].body.body;
  const patchedMethod = {...method, body: {...method.body, body: [...prefix, ...method.body.body]}};
  patch.replace(method.start, method.end, generate(patchedMethod, {compact: true}).code);
  return bindSearch;
}
const isPickerName = name => typeof name === 'string'
  && /^[A-Za-z_$][\w$]*$/.test(name) && /model/i.test(name) && /picker|catalog/i.test(name);

const isDiscoveryName = name => typeof name === 'string'
  && /^(?:fetch|get|list|load|read|discover|query|enumerate)(?:Available|Local|Native|Provider|Gateway|Remote|Configured|Supported|Cached|Known|Active|All|Models?|Catalog|Inventory|Entries|Directory|Ids|List|Metadata|From|For|V[0-9]+)+$/.test(name)
  && /Models|Model(?:Catalog|Inventory|List|Ids|Entries|Directory|Metadata)/.test(name);

function collectFactoryExports(call, factories, observed) {
  const {callee, arguments: args} = call.node;
  if (callee.type !== 'MemberExpression' || callee.computed || callee.property.name !== 'd' || args[1]?.type !== 'ObjectExpression') return;
  const owner = call.getFunctionParent();
  const property = owner?.isObjectMethod() ? owner : owner?.parentPath;
  if (!(property?.isObjectMethod() || property?.isObjectProperty()) || property.node.key.type !== 'NumericLiteral') return;
  const [, exports, loader] = owner.node.params;
  if (exports?.type !== 'Identifier' || loader?.type !== 'Identifier'
      || args[0]?.name !== exports.name || callee.object.name !== loader.name) return;
  if (call.scope.getBinding(exports.name)?.identifier !== exports
      || call.scope.getBinding(loader.name)?.identifier !== loader) return;
  for (const entry of args[1].properties) {
    if (entry.type !== 'ObjectProperty' || entry.computed) continue;
    const name = entry.key.name ?? entry.key.value;
    if (isPickerName(name) || isDiscoveryName(name)) observed.add(name);
    if (!factories.has(name)) continue;
    if (factories.get(name) !== null) throw Error(`Ambiguous Cursor runtime export: ${name}`);
    factories.set(name, property.node.key.value);
  }
}

function exposeNativeClient(patch, pickerNames, discoveryNames) {
  const {source} = patch;
  if (!Array.isArray(pickerNames) || !pickerNames.length || !pickerNames.every(isPickerName)) {
    throw Error('pickerExports must name model picker or model catalog exports');
  }
  if (!Array.isArray(discoveryNames) || !discoveryNames.length || !discoveryNames.every(isDiscoveryName)) {
    throw Error('modelDiscoveryExports must name read-only model discovery exports');
  }
  if (discoveryNames.some(name => pickerNames.includes(name))) {
    throw Error('modelDiscoveryExports and pickerExports must use distinct exports');
  }
  const factories = new Map(['LocalAgentClient', ...pickerNames, ...discoveryNames].map(name => [name, null]));
  const observed = new Set();
  const modelTypes = [];
  patch.visit({
    CallExpression(p) {
      const node = p.node;
      collectFactoryExports(p, factories, observed);
      if (node.callee?.property?.name !== 'fromBinary' || node.arguments[0]?.property?.name !== 'defaultModel') return;
      const type = node.callee.object,
        binding = p.scope.getBinding(type.object?.name)?.path.node;
      if (binding?.init?.callee?.name === '__webpack_require__' && binding.init.arguments[0]?.type === 'NumericLiteral') modelTypes.push(`__webpack_require__(${binding.init.arguments[0].value}).${type.property.name}`);
    }
  });
  const ref = (names, label, matches, setting) => {
    const name = names.find(candidate => factories.get(candidate) != null);
    if (!name) {
      const hint = matches
        ? `. Discovered ${label} exports: ${[...observed].filter(matches).sort().join(', ') || '(none)'}. Check ${setting} in model-picker.mjs.` : '';
      throw Error(`Missing Cursor runtime export: ${names.join(' or ')}${hint}`);
    }
    return `__webpack_require__(${factories.get(name)})[${JSON.stringify(name)}]`;
  };
  const client = ref(['LocalAgentClient']);
  const picker = ref(pickerNames, 'model picker', isPickerName, 'pickerExports');
  const pickerExport = pickerNames.find(name => factories.get(name) != null);
  const refresh = ref(discoveryNames, 'model discovery', isDiscoveryName, 'modelDiscoveryExports');
  if (modelTypes.length !== 1) throw new Error('Expected one native ModelDetails constructor');
  const marker = 'const __webpack_export_target__=exports;';
  if (source.split(marker).length !== 2) throw new Error('Expected one extension export boundary');
  const start = source.indexOf(marker);
  patch.replace(start, start, `__webpack_exports__.__byokLocalAgentClient=()=>${client};__webpack_exports__.__byokRefreshModels=endpoint=>${refresh}(endpoint);__webpack_exports__.__byokPickerExport=${JSON.stringify(pickerExport)};__webpack_exports__.__byokModelCatalog=(...args)=>${picker}(...args);__webpack_exports__.__byokCreateModelDetails=id=>new (${modelTypes[0]})({modelId:id});`);
}

export function patchLocalRuntime(source, bridgePath, searchPath, pickerNames = pickerExports, discoveryNames = modelDiscoveryExports) {
  const patch = new BundlePatch(source);
  patchLocalControl(patch);
  exposeNativeClient(patch, pickerNames, discoveryNames);
  patchTaskModels(patch, bridgePath);
  // Keep both outputs until the Host side of WebSearch has been located. The
  // multi-megabyte runtime AST can be released before parsing the Host bundles.
  const core = patch.apply();
  try {
    patchLocalSearch(patch, searchPath);
    return {core, withSearch: patch.apply()};
  } catch (error) {
    if (!(error instanceof UnsupportedOptionalBoundary)) throw error;
    return {core};
  }
}
