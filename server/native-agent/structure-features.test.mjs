import test from 'node:test';
import assert from 'node:assert/strict';
import {structureFeatures} from './adapter/structure.mjs';
import {compileStructureFeatures} from './structure-features.mjs';

test('workspaces can combine literal bracket, quoted and bare property spellings', () => {
  const observed = compileStructureFeatures({
    host: {
      turnContexts: ['pickerOrigin', {name:'pickerOrigin', notation:'quoted'}],
      stateNotifications: [{name:'picker.event', notation:'bracket'}],
    },
    workbench: {
      combinedAssignments: ['modelMenu', {name:'modelMenu', notation:'bracket'}],
      topologyAssignments: [{name:'model.index', notation:'bracket'}],
      hostQueries: [{name:'getRows', notation:'quoted'}, {name:'getRows', notation:'bracket'}],
    },
  });
  assert.deepEqual(observed.host('let data = {"pickerOrigin": 1}; data["picker.event"];'), [true, true]);
  assert.deepEqual(observed.host("let data = {pickerOrigin: 1}; data['pickerXevent'];"), [true, false]);
  const facts = observed.workbench(`
    this.modelMenu = 1; this [ 'modelMenu' ] = 2; this[\"model.index\"] = 3;
    this.modelMenu === 1; other['modelMenu'] = 4; this[modelMenu] = 5;
    class Menu { 'getRows'(){ return 1; } ["getRows"](){return 2;} getRows(x){return x;} }
  `);
  assert.deepEqual(facts, {combinedAssignments:2, topologyAssignments:1, hostQueries:2});
});

test('named workspace counts are additive, match exact literal names and keep zero counts', () => {
  const workbench = {
    ...structureFeatures.workbench,
    observations: {
      modelMenuKeys: {kind:'objectKey', names:[{name:'catalog.v2+', notation:'quoted'}]},
      modelMenuWrites: {kind:'thisAssignment', names:['modelMenu', {name:'modelMenu', notation:'bracket'}]},
      missingMethod: {kind:'returnMethod', names:['modelDefaults']},
    },
  };
  const source = `this._agentHostEnabled = true; this["modelMenu"] = 1; this.modelMenu = 2;
    const model = {'catalog.v2+':1, 'catalogXv22':2};`;
  const builtin = compileStructureFeatures().workbench(source);
  assert.deepEqual(builtin, {combinedAssignments:1, topologyAssignments:0, hostQueries:0});
  const observed = compileStructureFeatures({...structureFeatures, workbench});
  assert.deepEqual(observed.workbench(source), {
    ...builtin, observations:{modelMenuKeys:1, modelMenuWrites:2, missingMethod:0},
  });
});

test('unknown or ill-formed named observation definitions fail with the offending label', () => {
  const compile = def => compileStructureFeatures({
    ...structureFeatures, workbench:{...structureFeatures.workbench, observations:{menu:def}},
  });
  assert.throws(() => compile({kind:'expression', names:['modelMenu']}), /observations\.menu.*unknown observation kind/);
  assert.throws(() => compile({kind:'thisAssignment', names:[{name:'modelMenu', notation:'quoted'}]}), /observations\.menu.*bracket/);
  assert.throws(() => compile({kind:'objectKey', names:[{name:'modelMenu', notation:'pattern'}]}), /observations\.menu.*notation/);
  assert.throws(() => compile({kind:'objectKey', names:['.*']}), /observations\.menu.*exact/);
});
