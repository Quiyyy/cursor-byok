// Native Cursor service lifecycle. Native model adaptation lives in cursor-adapter.mjs
// and its imports; the host verifies the complete package before activation.
import * as adapter from './cursor-adapter.mjs';
export function dispatch(event) {
  switch (event.type) {
    case 'plan':
      return event.declaration;
    case 'check':
    case 'start':
    case 'stop':
      return {ok:true};
    case 'providerCatalog':
      return adapter.providerCatalog?.(event.models) ?? {object:'list',data:event.models};
    case 'exchange':
      if (event.message?.method === 'catalog') return {result:event.models};
      if (event.message?.method === 'select') return {select:event.message.id};
      throw Error('Unsupported model negotiation');
    default:
      throw Error('Unsupported native service event: ' + event.type);
  }
}
