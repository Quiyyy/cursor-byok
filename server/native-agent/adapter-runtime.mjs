import {loadJsonModule, builtin} from './vendor.bundle.mjs';
const {modelDiscoveryExports, modelDiscoveryLists} = builtin;

export async function loadCursorAdapter(sources) {
  const module = await loadJsonModule(sources,'cursor-adapter.mjs');
  try {
    const {type, data, call} = module;
    const optionalData = (name, fallback) => type(name) === 'undefined' ? fallback : data(name);
    const catalogType = type('providerCatalog');
    const pathType = type('pickerResultPath');
    if (pathType !== 'undefined' && pathType !== 'function') throw Error('pickerResultPath must be a function');
    if (catalogType !== 'undefined' && catalogType !== 'function') throw Error('providerCatalog must be a function');
    for (const name of ['mergeCatalogReply', 'updateRequest', 'modelQuery']) {
      if (!['undefined','function'].includes(type(name))) throw Error(name+' must be a function');
    }
    const replyType = type('encodeDefaultModelReply');
    if (replyType !== 'undefined' && replyType !== 'function') throw Error('encodeDefaultModelReply must be a function');
    const catalogReplyType = type('encodeCatalogReply');
    if (catalogReplyType !== 'undefined' && catalogReplyType !== 'function') throw Error('encodeCatalogReply must be a function');
    for (const name of ['pickerArguments', 'decorateModel', 'modelDetails', 'readUpdate']) {
      if (type(name) !== 'function') throw Error(`cursor-adapter.mjs must export ${name}()`);
    }
    function recognizer(name) {
      if (type(name) === 'undefined') return builtin[name];
      if (type(name) !== 'function') throw Error(`cursor-adapter.mjs must export ${name} as a function`);
      return facts => call(name, [facts]);
    }
    return {
      recognizeHostLayout:recognizer('recognizeHostLayout'), recognizeWorkbenchLayout:recognizer('recognizeWorkbenchLayout'),
      structureFeatures:optionalData('structureFeatures',builtin.structureFeatures), modelRpcAliases:optionalData('modelRpcAliases',{}),
      pickerExports:data('pickerExports'), catalogFields:data('catalogFields'), pickerEntryPath:data('pickerEntryPath'),
      modelDiscoveryExports:optionalData('modelDiscoveryExports',modelDiscoveryExports),
      modelDiscoveryLists:optionalData('modelDiscoveryLists',modelDiscoveryLists),
      providerCatalog:models => catalogType === 'function' ? call('providerCatalog', [models]) : {object:'list',data:models},
      encodeDefaultModelReply:reply => replyType === 'function' ? call('encodeDefaultModelReply', [reply]) : reply.original,
      defaultModelRequestFields:optionalData('defaultModelRequestFields',{}),
      encodeCatalogReply:catalogReplyType === 'function' ? reply => call('encodeCatalogReply', [reply]) : undefined,
      mergeCatalogReply:type('mergeCatalogReply') === 'function' ? reply => call('mergeCatalogReply', [reply]) : undefined,
      modelQuery:type('modelQuery') === 'function' ? query => call('modelQuery', [query]) : undefined,
      updateRequest:type('updateRequest') === 'function' ? current => call('updateRequest', [current]) : builtin.updateRequest,
      readUpdate:metadata => call('readUpdate', [metadata]),
      pickerArguments:(model, context) => call('pickerArguments', [model,context]),
      pickerResultPath:pathType === 'function' ? (model,context) => call('pickerResultPath', [model,context]) : undefined,
      modelDetails:model => call('modelDetails', [model]),
      decorateModel:(value, model) => call('decorateModel', [value, model]),
      dispose:module.dispose,
    };
  } catch (error) {module.dispose(); throw error;}
}
