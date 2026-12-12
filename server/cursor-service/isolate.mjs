import {newQuickJSWASMModuleFromVariant, newVariant} from '../../apps/desktop/node_modules/quickjs-emscripten-core/dist/index.mjs';
import variant from '../../apps/desktop/node_modules/@jitl/quickjs-wasmfile-release-sync/dist/index.mjs';

// Each local program sees JSON messages and its own modules.
export async function loadJsonModule(sources, entry) {
  // Source tests use the installed npm asset. The shipped installer is a single file.
  const runtime = typeof __BYOK_QUICKJS_WASM__ === 'undefined' ? variant
    : newVariant(variant, {wasmBinary: () => Buffer.from(__BYOK_QUICKJS_WASM__, 'base64')});
  const engine = await newQuickJSWASMModuleFromVariant(runtime);
  const context = engine.newContext();
  context.runtime.setMemoryLimit(32 * 1024 * 1024);
  let deadline = Date.now() + 2000;
  context.runtime.setInterruptHandler(() => Date.now() > deadline);
  context.runtime.setModuleLoader(name => {
    if (!Object.hasOwn(sources, name)) throw Error(`Missing source module: ${name}`);
    return sources[name];
  });
  let module;
  try {
    module = context.unwrapResult(context.evalCode(sources[entry], entry, {type:'module'}));
    const invoke = context.unwrapResult(context.evalCode(
      '(exports, name, args) => JSON.stringify(exports[name](...JSON.parse(args)))'
    ));
    function call(name, args) {
      deadline = Date.now() + 2000;
      return context.newString(name).consume(key => context.newString(JSON.stringify(args)).consume(input =>
        context.unwrapResult(context.callFunction(invoke, context.undefined, module, key, input))
          .consume(value => JSON.parse(context.getString(value)))));
    }
    return {
      type: name => context.getProp(module, name).consume(value => context.typeof(value)),
      data: name => context.getProp(module, name).consume(value => context.dump(value)),
      call,
      dispose() { invoke.dispose(); module.dispose(); context.dispose(); },
    };
  } catch (error) {
    module?.dispose();
    context.dispose();
    throw error;
  }
}
