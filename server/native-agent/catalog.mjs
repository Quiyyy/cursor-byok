import {BinaryReader, BinaryWriter, WireType, builtin} from './vendor.bundle.mjs';

export function catalogEntry(entry, model, adapter = builtin) {
  return entry.constructor.fromJson(adapter.decorateModel(entry.toJson(), model));
}

// Validate only the outer wire message; payloads of length-delimited fields
// remain opaque, as the target Cursor build owns their schema.
export function validateWireMessage(bytes) {
  const reader = new BinaryReader(bytes);
  function varint() {
    const start = reader.pos;
    const value = reader.uint64();
    if (reader.pos - start === 10 && bytes[reader.pos - 1] > 1) throw Error('protobuf varint overflows 64 bits');
    return value;
  }
  function uint32() {
    const value = varint();
    if (value.hi !== 0) throw Error('protobuf tag or length overflows 32 bits');
    return value.lo >>> 0;
  }
  const groups = [];
  while (reader.pos < reader.len) {
    const key = uint32(), tag = key >>> 3, type = key & 7;
    if (!tag) throw Error('invalid protobuf field zero');
    if (type === WireType.StartGroup) groups.push(tag);
    else if (type === WireType.EndGroup) {
      if (groups.pop() !== tag) throw Error('unmatched protobuf end group');
    } else if (type === WireType.Varint) {
      varint();
    } else if (type === WireType.LengthDelimited) {
      const size = uint32();
      if (size > reader.len - reader.pos) throw Error('truncated protobuf field');
      reader.pos += size;
    } else reader.skip(type);
  }
  if (groups.length) throw Error('unterminated protobuf group');
}

function catalogReply(method, rows, messageField, nameField, adapter, pickerExport) {
  const writer = new BinaryWriter();
  if (nameField !== undefined) {
    for (const row of rows) writer.tag(nameField, WireType.LengthDelimited).string(row.cursorId);
  }
  for (const row of rows) writer.tag(messageField, WireType.LengthDelimited).bytes(row.message);
  const original = writer.finish();
  if (!adapter.encodeCatalogReply) return Buffer.from(original).toString('base64');
  try {
    const entries = rows.map(({cursorId, message}) => ({cursorId, message:Array.from(message)}));
    const reply = adapter.encodeCatalogReply({method, pickerExport, entries, original:Array.from(original)});
    if (!Array.isArray(reply) || !reply.every(n => Number.isInteger(n) && n >= 0 && n <= 255)) {
      throw Error('expected an array of protobuf bytes');
    }
    if (rows.length && !reply.length) throw Error('empty reply for configured models');
    const bytes = Buffer.from(reply);
    validateWireMessage(bytes);
    return bytes.toString('base64');
  } catch (error) {
    throw Error(`encodeCatalogReply for ${method}: ${error.message}`);
  }
}

export function buildCatalog(native, models, adapter = builtin) {
  const fields = adapter.catalogFields;
  for (const key of ['availableNames', 'availableModels', 'usableModels']) {
    const n = fields?.[key];
    if (!Number.isInteger(n) || n < 1 || n > 0x1fffffff || (n >= 19000 && n <= 19999)) {
      throw Error(`Invalid protobuf field number: catalogFields.${key}`);
    }
  }
  if (fields.availableNames === fields.availableModels) throw Error('AvailableModels fields must have distinct numbers');
  const available = [], usable = [];
  for (const {cursorId, source, ...model} of models) {
    const context = {pickerExport:native.__byokPickerExport};
    const args = adapter.pickerArguments(model, context);
    if (!Array.isArray(args)) throw Error('pickerArguments must return an argument array');
    let entry = native.__byokModelCatalog(...args);
    const entryPath = adapter.pickerResultPath ? adapter.pickerResultPath(model,context) : adapter.pickerEntryPath;
    if (!Array.isArray(entryPath)) throw Error('Picker result path must be an array of property names or indices');
    for (const key of entryPath) {
      if (!(typeof key === 'string' || Number.isSafeInteger(key)) || !entry || !Object.hasOwn(entry, key)) {
        throw Error(`Native model result does not match pickerEntryPath for ${model.id}`);
      }
      entry = entry[key];
    }
    if (!entry) throw Error(`Native Cursor cannot describe ${model.id}`);
    const enriched = catalogEntry(entry, {...model, cursorId, source}, adapter);
    const details = native.__byokCreateModelDetails(cursorId);
    const selectable = details.constructor.fromJson(adapter.modelDetails({...model, cursorId, source}));
    available.push({cursorId, message:enriched.toBinary()});
    usable.push({cursorId, message:selectable.toBinary()});
  }
  return {
    fields,
    available:available.map(row => Buffer.from(row.message).toString('base64')),
    usable:usable.map(row => Buffer.from(row.message).toString('base64')),
    replies:{
      available:catalogReply('AvailableModels', available, fields.availableModels, fields.availableNames, adapter, native.__byokPickerExport),
      usable:catalogReply('GetUsableModels', usable, fields.usableModels, undefined, adapter, native.__byokPickerExport),
    },
  };
}
