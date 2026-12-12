import {createInterface} from 'node:readline';
import {loadJsonModule} from './isolate.mjs';

// Model RPCs reuse one isolated module instance for the lifetime of the selected
// service. They do not require custom service.mjs implementations to forward them.
function modelAdapter(module, {operation,payload}) {
  switch(operation) {
    case 'model-query':
      return module.call('modelQuery',[payload]);
    case 'default-model-request-fields':
      return module.type('defaultModelRequestFields') === 'undefined' ? {} : module.data('defaultModelRequestFields');
    case 'default-model-reply':
      return module.type('encodeDefaultModelReply') === 'function'
        ? module.call('encodeDefaultModelReply',[payload]) : payload.original;
    case 'has-catalog-merge':
      return module.type('mergeCatalogReply') === 'function';
    case 'merge-catalog-reply':
      return module.type('mergeCatalogReply') === 'function'
        ? module.call('mergeCatalogReply',[payload]) : null;
    default:
      throw Error('Unknown model adapter operation: '+operation);
  }
}

// Transport for the service process. The guest sees only the JSON events.
export async function serveStdio() {
  const lines=createInterface({input:process.stdin, crlfDelay:Infinity});
  let service, adapter, sources, installation, plan;
  try {
    for await (const line of lines) {
      let id;
      try {
        const request=JSON.parse(line);
        id=request.id;
        if (request.init && !service) { sources=request.init; installation=request.installation; service=await loadJsonModule(sources,'service.mjs'); }
        if (!service || service.type('dispatch')!=='function') throw Error('service.mjs must export dispatch(event)');
        let result;
        if (request.init) {
          const declaration = sources['byok-package.json'] ? JSON.parse(sources['byok-package.json']) : undefined;
          plan=service.call('dispatch',[{type:'plan',version:1,protocols:[1,2],installation,declaration}]);
          result=plan;
        } else if (request.event?.type === 'modelAdapter') {
          adapter ??= await loadJsonModule(sources,'cursor-adapter.mjs');
          result = modelAdapter(adapter, request.event);
        } else if (plan?.version === 1 && request.event?.type === 'exchange' && request.event.message?.method === 'select') {
          // The original bridge selected the configured id directly. Adapt v1
          // snapshots to the model-scoped exchange without changing their code.
          result={select:request.event.message.id};
        } else if (plan?.version === 1 && request.event?.type === 'providerCatalog') {
          if (sources['cursor-adapter.mjs']) adapter ??= await loadJsonModule(sources,'cursor-adapter.mjs');
          result = adapter?.type('providerCatalog') === 'function'
            ? adapter.call('providerCatalog',[request.event.models]) : {object:'list',data:request.event.models};
        } else {
          const event=request.event;
          result=service.call('dispatch',[plan?.version===2 && ['start','check'].includes(event.type) ? {...event,installation} : event]);
        }
        process.stdout.write(JSON.stringify({id,result})+'\n');
      } catch(error) {
        process.stdout.write(JSON.stringify({id,error:String(error.message ?? error)})+'\n');
      }
    }
  } finally {adapter?.dispose(); service?.dispose();}
}

await serveStdio();
