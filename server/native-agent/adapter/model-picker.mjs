// Public model metadata in, native menu data out. See AGENTS.md.
export const pickerExports = ['buildGatewayPickerModels', 'buildBottlerocketPickerModels'];
export const modelDiscoveryExports = ['fetchLocalProviderModels'];
// Paths into public model discovery data; id is relative to each list item.
export const modelDiscoveryLists = [{path:['allModelIds'],id:[]}];
export const catalogFields = {availableNames: 1, availableModels: 2, usableModels: 1};

export function pickerArguments(model) {
  return [[model]];
}

// Path from the native factory result to its protobuf entry.
export const pickerEntryPath = [0];

// Public provider metadata consumed by Cursor before each Run.
export function providerCatalog(models) {
  return {object:'list',data:models};
}

export function modelDetails(model) {
  return {modelId:model.cursorId, displayModelId:model.cursorId, displayName:model.displayName, displayNameShort:model.displayName};
}

// Decorate native menu messages with provider metadata; model-family prompts stay native.
export function decorateModel(value, model) {
  Object.assign(value, {
    name: model.cursorId, serverModelName: model.cursorId, defaultOn: true,
    vendorName: model.source, contextTokenLimit: model.contextLength,
    contextTokenLimitForMaxMode: model.contextLength, supportsMaxMode: false,
    legacySlugs: [model.cursorId],
  });
  value.variants ??= [];
  value.parameterDefinitions ??= [];
  if (!value.variants.length) value.variants.push({parameterValues:[],displayName:value.clientDisplayName,isDefaultNonMaxConfig:true,isDefaultMaxConfig:true});
  const scopedSpeed = Array.isArray(model.serviceTiers);
  if (scopedSpeed) {
    const isSpeed = p => p.id === 'fast' || p.id === 'speed' || p.id === 'service_tier';
    value.parameterDefinitions = value.parameterDefinitions.filter(p => !isSpeed(p));
    const bases = new Map();
    for (const variant of value.variants) {
      const parameters = variant.parameterValues ?? [];
      const parameterValues = parameters.filter(p => !isSpeed(p));
      const key = JSON.stringify([parameterValues, !!variant.isMaxMode]);
      const previous = bases.get(key);
      const speed = parameters.find(isSpeed)?.value;
      const standard = !speed || ['false','standard','default'].includes(speed);
      const base = !previous || standard ? {...variant, parameterValues} : previous;
      base.isDefaultNonMaxConfig = !!(previous?.isDefaultNonMaxConfig || variant.isDefaultNonMaxConfig);
      base.isDefaultMaxConfig = !!(previous?.isDefaultMaxConfig || variant.isDefaultMaxConfig);
      bases.set(key, base);
    }
    value.variants = [...bases.values()];
  }
  const efforts = [...new Set(model.reasoningEfforts ?? [])];
  if (efforts.length) {
    const previousDefault = value.variants.find(v=>v.isDefaultNonMaxConfig)?.parameterValues?.find(p=>p.id==='reasoning')?.value;
    const preferred = [model.defaultReasoningEffort, previousDefault, efforts[0]].find(v=>efforts.includes(v));
    const label = s => s === 'xhigh' ? 'Extra High' : s.charAt(0).toUpperCase()+s.slice(1);
    value.parameterDefinitions = value.parameterDefinitions.filter(p=>p.id!=='reasoning');
    value.parameterDefinitions.push({id:'reasoning',name:'Reasoning',isCycleableByHotkey:true,parameterType:{enumParameter:{values:efforts.map(e=>({value:e,displayName:label(e)}))}}});
    const bases = new Map();
    for (const variant of value.variants) {
      const parameters = (variant.parameterValues ?? []).filter(p=>p.id!=='reasoning');
      const key = JSON.stringify([parameters,!!variant.isMaxMode]);
      const base = bases.get(key);
      if (base) {
        base.isDefaultNonMaxConfig ||= variant.isDefaultNonMaxConfig;
        base.isDefaultMaxConfig ||= variant.isDefaultMaxConfig;
      } else bases.set(key,{...variant,parameterValues:parameters});
    }
    value.variants = [...bases.values()].flatMap(base=>efforts.map(e=>({
      ...base, parameterValues:[...base.parameterValues,{id:'reasoning',value:e}],
      displayName:`${value.clientDisplayName} ${label(e)}`,
      displayNameOutsidePicker:`${value.clientDisplayName} ${label(e)}`,
      isDefaultNonMaxConfig:!!base.isDefaultNonMaxConfig && e===preferred,
      isDefaultMaxConfig:!!base.isDefaultMaxConfig && e===preferred,
    })));
    value.supportsThinking = true;
  }
  if (scopedSpeed) {
    // Workbench treats "speed" and "fast" as binary controls when resolving a click.
    // Use the provider's service_tier enum so all advertised values survive reselection.
    const values = [{value:'default', displayName:'Standard'}];
    if (model.serviceTiers.includes('priority')) values.push({value:'priority',displayName:'Fast'});
    if (model.serviceTiers.includes('ultrafast')) values.push({value:'ultrafast',displayName:'Ultrafast'});
    if (values.length > 1) {
      value.parameterDefinitions.push({id:'service_tier',name:'Speed',parameterType:{enumParameter:{values}}});
      value.variants = value.variants.flatMap(base => values.map(speed => {
        const standard = speed.value === 'default';
        const suffix = standard ? '' : ' ' + speed.displayName;
        return {...base, parameterValues:[...(base.parameterValues ?? []),{id:'service_tier',value:speed.value}],
          displayName:(base.displayName ?? value.clientDisplayName) + suffix,
          displayNameOutsidePicker:(base.displayNameOutsidePicker ?? base.displayName ?? value.clientDisplayName) + suffix,
          isDefaultNonMaxConfig:!!base.isDefaultNonMaxConfig && standard,
          isDefaultMaxConfig:!!base.isDefaultMaxConfig && standard};
      }));
    }
  } else if (model.supportsFast && !value.parameterDefinitions.some(p=>p.id==='fast'||p.id==='speed')) {
    value.parameterDefinitions.push({id:'fast',name:'Fast',parameterType:{booleanParameter:{values:[{value:'false',displayName:'Off'},{value:'true',displayName:'On'}]}}});
    value.variants = value.variants.flatMap(base=>[false,true].map(fast=>({
      ...base, parameterValues:[...base.parameterValues,{id:'fast',value:String(fast)}],
      displayName:`${base.displayName}${fast?' Fast':''}`,
      displayNameOutsidePicker:`${base.displayNameOutsidePicker??base.displayName}${fast?' Fast':''}`,
      isDefaultNonMaxConfig:!!base.isDefaultNonMaxConfig&&!fast,
      isDefaultMaxConfig:!!base.isDefaultMaxConfig&&!fast,
    })));
  }
  // The current Workbench derives its modelName from this field when a variant is selected.
  // Without it a BYOK selection can be labelled "default", hiding context token counts.
  for (const variant of value.variants) variant.legacySlug = model.cursorId;
  return value;
}
