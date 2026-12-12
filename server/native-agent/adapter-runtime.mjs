import {loadJsonModule, builtin} from './vendor.bundle.mjs';

export async function loadCursorAdapter(sources) {
  const module = await loadJsonModule(sources,'cursor-adapter.mjs');
  try {
    const {type, data, call} = module;
    const optionalData = (name, fallback) => type(name) === 'undefined' ? fallback : data(name);
    function required(name) {
      if (type(name) !== 'function') throw Error(`cursor-adapter.mjs must export ${name}()`);
      return (...args) => call(name, args);
    }
    const optional = (name, fallback) => type(name) === 'undefined' ? fallback : required(name);

    // The service invokes these handlers with real requests and upstream replies.
    const modelRpcAliases = optionalData('modelRpcAliases', {});
    if (Object.values(modelRpcAliases).includes('ModelQuery')) required('modelQuery');
    optional('mergeCatalogReply');
    return {
      modelRpcAliases,
      recognizeHostLayout:optional('recognizeHostLayout', builtin.recognizeHostLayout),
      recognizeWorkbenchLayout:optional('recognizeWorkbenchLayout', builtin.recognizeWorkbenchLayout),
      structureFeatures:optionalData('structureFeatures', builtin.structureFeatures),
      pickerExports:data('pickerExports'),
      catalogFields:data('catalogFields'),
      pickerEntryPath:data('pickerEntryPath'),
      modelDiscoveryExports:optionalData('modelDiscoveryExports', builtin.modelDiscoveryExports),
      modelDiscoveryLists:optionalData('modelDiscoveryLists', builtin.modelDiscoveryLists),
      providerCatalog:optional('providerCatalog', builtin.providerCatalog),
      encodeDefaultModelReply:optional('encodeDefaultModelReply', builtin.encodeDefaultModelReply),
      defaultModelRequestFields:optionalData('defaultModelRequestFields', {}),
      encodeCatalogReply:optional('encodeCatalogReply'),
      updateRequest:optional('updateRequest', builtin.updateRequest),
      readUpdate:required('readUpdate'),
      pickerArguments:required('pickerArguments'),
      pickerResultPath:optional('pickerResultPath'),
      modelDetails:required('modelDetails'),
      decorateModel:required('decorateModel'),
      dispose:module.dispose,
    };
  } catch (error) {module.dispose(); throw error;}
}
