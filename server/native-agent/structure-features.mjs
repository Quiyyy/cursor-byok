import {builtin} from './vendor.bundle.mjs';
const {structureFeatures} = builtin;

const identifier = /^[A-Za-z_$][\w$]*$/u;
const wordStart = '(?<![\\w$])';
const assignment = '\\s*=(?!=|>)';
const returnMethod = '\\s*\\(\\s*\\)\\s*\\{\\s*return\\b';
const escape = text => text.replace(/[.*+?^{}$()|[\]\\]/g, '\\$&');

// Workspace values are literal property names. Only these fixed source forms
// supply regex syntax. The resulting counts are observations, not write targets.
export function compileFeature(kind, names, label, flags = '') {
  if (!Array.isArray(names) || !names.length) throw Error(label + ' requires a nonempty list of names');
  const patterns = names.map(entry => {
    const {name, notation = 'bare'} = typeof entry === 'string' ? {name:entry} : entry ?? {};
    if (typeof name !== 'string' || !name || (notation === 'bare' && !identifier.test(name)) || /[\r\n]/.test(name)) {
      throw Error(label + ' requires an exact property name (a JavaScript identifier in bare notation)');
    }
    let property;
    if (notation === 'bare') {
      property = escape(name);
    } else if (notation === 'quoted' || notation === 'bracket') {
      const doubleQuoted = JSON.stringify(name);
      const singleQuoted = "'" + doubleQuoted.slice(1,-1).replace(/\\"/g, '"').replaceAll("'", "\\'") + "'";
      const quoted = '(?:' + escape(doubleQuoted) + '|' + escape(singleQuoted) + ')';
      property = notation === 'quoted' ? quoted : '\\[\\s*' + quoted + '\\s*\\]';
    } else {
      throw Error(label + ': unknown property notation ' + notation);
    }
    if (kind === 'thisAssignment') {
      if (notation === 'quoted') throw Error(label + ': use bare or bracket for thisAssignment');
      return wordStart + (notation === 'bare' ? 'this\\.' : 'this\\s*') + property + assignment;
    }
    const start = notation === 'bare' ? wordStart : '';
    switch (kind) {
      case 'identifier': return start + property + (notation === 'bare' ? '(?![\\w$])' : '');
      case 'objectKey': return start + property + '\\s*:';
      case 'returnMethod': return start + property + returnMethod;
      default: throw Error(label + ': unknown observation kind ' + kind);
    }
  });
  return new RegExp(patterns.join('|'), flags);
}

function countMatches(source, pattern) {
  let count = 0;
  for (const _match of source.matchAll(pattern)) count++;
  return count;
}

export function compileStructureFeatures(spec = structureFeatures) {
  const {host, workbench} = spec;
  const context = compileFeature('objectKey', host?.turnContexts, 'structureFeatures.host.turnContexts');
  const notification = compileFeature('identifier', host?.stateNotifications, 'structureFeatures.host.stateNotifications');
  const counters = [
    ['combinedAssignments', 'thisAssignment'],
    ['topologyAssignments', 'thisAssignment'],
    ['hostQueries', 'returnMethod'],
  ].map(([role, kind]) => [role, compileFeature(kind, workbench?.[role], 'structureFeatures.workbench.' + role, 'g')]);
  const observations = workbench?.observations;
  if (observations !== undefined && (!observations || typeof observations !== 'object' || Array.isArray(observations))) {
    throw Error('structureFeatures.workbench.observations must be a map of named observations');
  }
  const extra = Object.entries(observations ?? {}).map(([label, definition]) => [
    label, compileFeature(definition?.kind, definition?.names, 'structureFeatures.workbench.observations.' + label, 'g'),
  ]);
  const counts = (source, entries) => Object.fromEntries(entries.map(([key, pattern]) => [key, countMatches(source, pattern)]));
  return {
    host(source) { return [context.test(source), notification.test(source)]; },
    workbench(source) {
      const facts = counts(source, counters);
      if (extra.length) facts.observations = counts(source, extra);
      return facts;
    },
  };
}
