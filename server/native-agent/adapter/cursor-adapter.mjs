export * from './model-picker.mjs';
export * from './structure.mjs';

// Exact additional POST paths for model metadata operations.
export const modelRpcAliases = {};
// For a new read-only query a client can ask whether any models are configured:
// modelRpcAliases['/editor.v3.ModelIndex/HasModels'] = 'ModelQuery';
// export function modelQuery({request, models}) {
//   return [8, Number(models.length > 0)]; // protobuf field 1, boolean
// }
// Map model-query parameter names to protobuf tag paths ending in a varint.
export const defaultModelRequestFields = {};

// Cursor data formats. The update host owns version, origin and signature checks.
export function updateRequest({version}) {
  return {url:`https://api2.cursor.sh/updates/api/update/win32-x64-user/cursor/${version}/00000000-0000-0000-0000-000000000000/stable`};
}

export function readUpdate(metadata) {
  return {productVersion: metadata.productVersion, url: metadata.url};
}

// request.path and request.payload contain the actual method path and query bytes.
// request.fields contains the numeric values selected by defaultModelRequestFields.
export function encodeDefaultModelReply({original}) {
  return original;
}

// For a new catalog envelope, optionally export encodeCatalogReply({method,
// pickerExport, entries, original}). Each entry contains cursorId and message bytes.
// To change how the two catalogs combine, optionally export:
// export function mergeCatalogReply({method, request, upstream, local}) {
//   return [...upstream, ...local]; // upstream is [] when unavailable.
// }
