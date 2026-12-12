import {generatorModule as gm, builtin} from './vendor.bundle.mjs';
// Reuse the installed Host's action conversion, mailbox, injection ledger and UI messages.
const generate = gm.default ?? gm;
const code = node => generate(node, {compact:true}).code;
const unsupported = () => { throw Error('Unsupported Cursor native turn control boundary'); };

export function hostControlChunks(patch, chunkId) {
  const chunks = new Set();
  patch.visitNodes('CallExpression', n => {
    if (n.callee.type !== 'MemberExpression' || n.callee.object.name !== 'Promise' || n.callee.property.name !== 'all') return;
    const entries = n.arguments[0];
    if (entries?.type !== 'ArrayExpression') return;
    const ids = entries.elements.map(e => e?.type === 'CallExpression' && e.callee.type === 'MemberExpression' && e.callee.property.name === 'e' && e.arguments.length === 1 && e.arguments[0].type === 'NumericLiteral' ? e.arguments[0].value : undefined);
    if (!ids.includes(chunkId)) return;
    if (ids.some(id => id === undefined)) unsupported();
    for (const id of ids) chunks.add(id);
  });
  if (!chunks.size) unsupported();
  return [...chunks];
}

export function patchHostControl(patch, spec = builtin.structureFeatures.host) {
  const property = (object, names) => {
    if (object?.type !== 'ObjectExpression') return;
    const keys = names.map(entry => typeof entry === 'string' ? entry : entry.name);
    const candidates = object.properties.filter(p => p.key && (!p.computed || p.key.type==='StringLiteral') && keys.includes(p.key.name ?? p.key.value));
    if (candidates.length === 1) return candidates[0];
  };
  const matches = [];
  patch.visit({noScope: true, NewExpression(p) {
    const options = p.node.arguments[3];
    const injection = property(options, spec.turnContexts);
    const notify = property(injection?.value, spec.stateNotifications);
    if (!notify) return;
    const method = p.findParent(v => v.isClassMethod() && v.node.key.name === 'run');
    const module = p.findParent(v => v.isObjectMethod() && v.node.key.type === 'NumericLiteral')?.node;
    if (!method || !module) return;
    const receiver = p.parentPath.isVariableDeclarator() ? p.parentPath.node.id.name : undefined;
    const mailbox = p.node.arguments[1];
    let convert, update;
    method.traverse({noScope: true, CallExpression(call) {
      const n = call.node;
      if (n.callee.type === 'MemberExpression' && n.callee.object.name === receiver && n.callee.property.name === 'push') {
        if (convert || n.arguments[0]?.type !== 'CallExpression' || n.arguments[0].arguments.length !== 2) unsupported();
        convert = n.arguments[0].callee;
      }
      if (n.callee.type === 'MemberExpression' && n.callee.property.name === 'contextInjectionState') {
        if (update || n.arguments.length !== 3) unsupported();
        update = n.callee;
      }
    }});
    if (!receiver || mailbox?.type !== 'NewExpression' || !convert || !update || module.params.length !== 3 || module.params.some(v => v.type !== 'Identifier')) unsupported();
    const contextKey = injection.key.name ?? injection.key.value, notifyKey = notify.key.name ?? notify.key.value;
    matches.push({module, receiver:p.node.callee, mailbox, convert, update, contextKey, notifyKey});
  }});
  if (matches.length !== 1) unsupported();
  const {module, receiver, mailbox, convert, update, contextKey, notifyKey} = matches[0];
  const [, exports, require] = module.params.map(v => v.name);
  const factory = `(ctx,cancel,runId,privacy,send)=>{const receiver=new (${code(receiver)})(ctx,${code(mailbox)},()=>cancel('cancel_action'),{[${JSON.stringify(contextKey)}]:{activeRunId:runId,[${JSON.stringify(notifyKey)}]:(id,state)=>send(${code(update)}(privacy,id,state))}});return {receiver,push:action=>receiver.push((${code(convert)})(action,privacy))}}`;
  const position = module.body.directives.at(-1)?.end ?? module.body.start + 1;
  patch.replace(position, position, `${require}.d(${exports},{__byokControl:()=>${factory}});`);
  return module.key.value;
}

export function patchLocalControl(patch) {
  const matches = [];
  patch.visit({Class(p) {
    const body = patch.source.slice(p.node.start,p.node.end);
    if (!body.includes('this.reasoningReplayLatch') || !body.includes('this.resolveModel(')) return;
    const run = p.get('body.body').find(v => v.isClassMethod() && v.node.key.name === 'run');
    run?.traverse({NewExpression(expr) {
      if (expr.node.arguments.length !== 7) return;
      const empty = expr.node.arguments[6];
      if (empty?.type !== 'NewExpression' || empty.arguments.length || empty.callee.type !== 'Identifier') return;
      const binding = expr.scope.getBinding(empty.callee.name)?.path.node;
      if (binding?.type !== 'ClassDeclaration') return;
      const methods = binding.body.body;
      if (methods.length !== 2 || !['peek','pop'].every(name => methods.some(m => m.key?.name === name && m.async && m.body.body.length === 0))) return;
      matches.push(empty);
    }});
  }});
  if (matches.length !== 1) unsupported();
  const empty = matches[0];
  patch.replace(empty.start, empty.end, `(this.options.__byokConversationActionReceiver??${code(empty)})`);
}
