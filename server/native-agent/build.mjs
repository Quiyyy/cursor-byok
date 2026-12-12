// Bundle only our loader and bridge dependencies; never bundle Cursor itself.
import { rolldown } from '../../apps/desktop/node_modules/rolldown/dist/index.mjs';
import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
const root = path.dirname(fileURLToPath(import.meta.url));
const quickjsWasm = fs.readFileSync(new URL(
  '../../apps/desktop/node_modules/@jitl/quickjs-wasmfile-release-sync/dist/emscripten-module.wasm', import.meta.url
)).toString('base64');
const licenses = new Map();
async function bundle(input, file) {
  const build = await rolldown({
    input,
    platform: 'node',
    transform: {define: {__BYOK_QUICKJS_WASM__: JSON.stringify(quickjsWasm)}},
    external: id => id.startsWith('node:') || id === './quickjs.bundle.mjs',
    treeshake: true
  });
  try {
    const {
      output
    } = await build.generate({
      file,
      codeSplitting: false,
      format: 'es',
      minify: true,
      comments: {
        legal: true
      }
    });
    const code = output.find(item => item.type === 'chunk').code;
    for (const id of Object.keys(output.find(item => item.type === 'chunk').modules)) {
      if (!id.replace(/\\/g, '/').includes('/node_modules/')) continue;
      let directory = path.dirname(id);
      while (!fs.existsSync(path.join(directory, 'package.json')) && directory !== path.dirname(directory)) directory = path.dirname(directory);
      const pkg = JSON.parse(fs.readFileSync(path.join(directory, 'package.json'), 'utf8'));
      const license = fs.readdirSync(directory).find(name => /^licen[sc]e(?:-mit)?(?:\.md|\.txt)?$/i.test(name));
      if (!license) throw new Error(`Missing license for bundled dependency ${pkg.name}`);
      licenses.set(`${pkg.name}@${pkg.version}`, fs.readFileSync(path.join(directory, license), 'utf8').trim());
      // The protobuf package places its third-party BSD notices in the
      // corresponding implementation files rather than its Apache LICENSE.
      const name = path.basename(id);
      if (pkg.name === '@protobuf-ts/runtime' && ['goog-varint.js', 'protobufjs-utf8.js'].includes(name)) {
        const notice = fs.readFileSync(id, 'utf8').match(/^\/\/ Copyright[^\r\n]*(?:\r?\n\/\/[^\r\n]*)*/m);
        if (!notice) throw Error(`Missing protobuf source notice in ${name}`);
        licenses.set(`${pkg.name}@${pkg.version}/${name}`, notice[0].replace(/^\/\/ ?/gm, '').trim());
      }
    }

    if (process.argv.includes('--check')) {
      if (fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n') !== code.replace(/\r\n/g, '\n')) throw Error(`Stale runtime bundle: ${file}`);
    } else fs.writeFileSync(file, code);
  } finally { await build.close(); }
}
await bundle(path.join(root,'dependencies.mjs'),path.join(root,'vendor.bundle.mjs'));
await bundle(path.join(root,'../cursor-service/isolate.mjs'),path.join(root,'quickjs.bundle.mjs'));
const notice = [...licenses].sort(([a], [b]) => a.localeCompare(b, 'en')).map(([name, text]) => `${name}\n${'='.repeat(name.length)}\n${text}\n`).join('\n');
const licenseFile = path.join(root, 'THIRD_PARTY_LICENSES.txt');
if (process.argv.includes('--check')) {
  if (fs.readFileSync(licenseFile, 'utf8').replace(/\r\n/g, '\n') !== notice.replace(/\r\n/g, '\n')) throw new Error('Native installer dependency notices are stale');
} else {
  fs.writeFileSync(licenseFile, notice);
}
