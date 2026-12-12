// Only external libraries, the isolated module loader and packaged defaults are bundled.
// The driver modules themselves run directly from the selected source snapshot.
export {parse, parseExpression} from '../../apps/desktop/node_modules/@babel/parser/lib/index.js';
export {default as traverseModule} from '../../apps/desktop/node_modules/@babel/traverse/lib/index.js';
export {default as generatorModule} from '../../apps/desktop/node_modules/@babel/generator/lib/index.js';
export {BinaryReader} from '../../apps/desktop/node_modules/@protobuf-ts/runtime/build/commonjs/binary-reader.js';
export {BinaryWriter} from '../../apps/desktop/node_modules/@protobuf-ts/runtime/build/commonjs/binary-writer.js';
export {WireType} from '../../apps/desktop/node_modules/@protobuf-ts/runtime/build/commonjs/binary-format-contract.js';
export {loadJsonModule} from '../cursor-service/isolate.mjs';
export * as builtin from './adapter/cursor-adapter.mjs';
