// Cursor integration service v1. Standalone MCP example; it is not a desktop integration mode.
// The host owns installations, credentials, file recovery and network access.
import {handleMcp} from './mcp.mjs';
export function dispatch(event) {
  switch (event.type) {
    case 'plan':
      return {version:1, binding:'mcp'};
    case 'start':
    case 'stop':
      return {ok:true};
    case 'request':
    case 'gatewayResult':
      return handleMcp(event);
    default:
      throw Error('Unsupported service event: ' + event.type);
  }
}
