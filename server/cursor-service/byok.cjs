// Local management client. The desktop owns this file and the adjacent port.
const fs = require('node:fs');
const path = require('node:path');
const {setTimeout: delay} = require('node:timers/promises');

async function main(action, file) {
  const port = fs.readFileSync(path.join(__dirname, '..', 'management-port'), 'utf8').trim();
  if (!/^[0-9]+$/.test(port)) throw Error('Reopen the adapter workspace in BYOK.');
  const base = 'http://127.0.0.1:' + port + '/__byok-api__/api/harness/cursor';
  async function request(route='/service', command) {
    const response = await fetch(base + route, {
      redirect:'error',
      ...(command ? {method:'POST', headers:{'content-type':'application/json'},body:JSON.stringify(command)} : {}),
    });
    const result = await response.json();
    if (!response.ok) throw Error(result.message || result.error?.message || JSON.stringify(result));
    return result;
  }
  const status = await request();
  if (fs.realpathSync.native(status.workspace) !== fs.realpathSync.native(__dirname)) throw Error('The running desktop uses another workspace.');
  if (action === 'status') return status;
  if (action === 'guide') return (await request('/adapter/reference')).guide;
  if (action === 'installation') return request('/service/installation');
  if (action === 'reference') {
    const source = await request('/service/reference');
    if (!file) return Object.keys(source);
    const name = file.replaceAll('\\','/').replace(/^\.\//,'');
    if (!Object.hasOwn(source,name)) throw Error('No bundled source for '+file);
    return source[name];
  }
  if (action === 'check') return request('/service',action);
  if (action !== 'activate') throw Error('Usage: node byok.cjs status|check|activate|guide|installation|reference [file]');
  const initial = await request('/service',action);
  let result = initial;
  while (['waiting','switching'].includes(result.activation?.state)) {
    await delay(500);
    result = await request();
    if (result.activation?.id !== initial.activation.id) throw Error('Activation was cancelled or superseded. Check status.');
  }
  if (!['active','saved'].includes(result.activation?.state)) process.exitCode = 1;
  const {integration, service_pid} = await request('/status');
  if (result.activation?.state === 'active' && (!service_pid || result.pid !== service_pid)) {
    throw Error('The active adapter changed. Check status.');
  }
  return {...result,cursor:initial.cursor,integration};
}

main(process.argv[2] || 'status',process.argv[3]).then(result => {
  if (typeof result === 'string') process.stdout.write(result);
  else console.log(JSON.stringify(result,null,2));
}).catch(error => {
  console.error(error.cause?.message || error.message);
  process.exitCode = 1;
});
