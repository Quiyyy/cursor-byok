// Executed inside Cursor's Agent Host. Cursor owns the entire Agent lifecycle.
const fs = require('node:fs');
const path = require('node:path');
const {randomUUID} = require('node:crypto');

// Only compare the selected public model identifier. Neither the discovery
// object nor the endpoint/credentials are passed to editable JavaScript.
function hasDiscoveredModel(discovery, modelId, lists = [{path:['allModelIds'],id:[]}]) {
  const validPath = p => Array.isArray(p) && p.every(k => typeof k === 'string' && k.length > 0);
  if (!Array.isArray(lists) || !lists.length || !lists.every(v => v && validPath(v.path) && validPath(v.id))) {
    throw Error('modelDiscoveryLists must describe list and model ID paths');
  }
  function at(value, keys) {
    for (const key of keys) {
      if (value === null || typeof value !== 'object') return undefined;
      value = Object.getOwnPropertyDescriptor(value,key)?.value;
    }
    return value;
  }
  return lists.some(({path,id}) => {
    const items = at(discovery,path);
    if (!Array.isArray(items)) return false;
    for (let i=0; i<items.length; i++) {
      if (at(Object.getOwnPropertyDescriptor(items,i)?.value,id) === modelId) return true;
    }
    return false;
  });
}
exports.hasDiscoveredModel = hasDiscoveredModel;

// Deployed drivers live in native-agent/driver-code/<snapshot>/.
const descriptor = path.basename(path.dirname(__dirname)) === 'driver-code'
  ? path.resolve(__dirname, '../../connection.json') : path.join(__dirname, 'connection.json');
function readConnection(configPath = descriptor) {
  const config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
  if (!config.enabled) throw new Error('Cursor BYOK 接管未开启');
  return config;
}

// The Host owns the action stream; this Run owns its receiver and cancellation scope.
async function run(turn, loadNative, getPrivacyMode, createWebSearch, loadControl, invoke) {
  const [ctx, cancel] = turn.ctx.withCancel();
  const manager = turn.conversationActionManager;
  const stop = () => cancel(manager.signal.reason);
  const privacy = getPrivacyMode();
  const controlled = {...turn, ctx, runOptions:{...turn.runOptions, generationUUID:turn.runOptions.generationUUID ?? randomUUID()}};
  const updates = [];
  let control;
  manager.signal.addEventListener('abort', stop, {once:true});
  try {
    if (manager.signal.aborted) stop();
    ctx.signal.throwIfAborted();
    // Restoring takeover files must not make a running Host cache an unpatched chunk.
    readConnection();
    const createControl = await loadControl();
    ctx.signal.throwIfAborted();
    if (typeof createControl !== 'function') throw new Error('Cursor 原生接入已变更，请重启 Cursor 后重试');
    control = createControl(ctx, cancel, controlled.runOptions.generationUUID, privacy, update => {
      updates.push(Promise.resolve().then(() => turn.interactionListener.sendUpdate(turn.ctx, update)).catch(error => {
        console.warn('[Cursor BYOK] Context injection state update failed', error);
      }));
    });
    // Host closes this stream during turn handoff. Do not close it early or await it here.
    manager.run(ctx, {write:async action => control.push(action)}).catch(error => cancel(error));
    const routed = await route(controlled, loadNative, () => privacy, createWebSearch, undefined, control.receiver);
    ctx.signal.throwIfAborted();
    return await invoke(routed, controlled);
  } finally {
    control?.receiver.endRun();
    manager.signal.removeEventListener('abort', stop);
    cancel('BYOK run finished');
    await Promise.all(updates);
  }
}
exports.run = run;

async function route(turn, loadNative, getPrivacyMode, createWebSearch, configPath = descriptor, receiver) {
  const selected = turn.runOptions.requestedModel?.modelId || turn.modelDetails?.modelId;
  if (!selected?.startsWith('byok:')) return;
  const config = readConnection(configPath);
  const response = await fetch(`${config.baseUrl}/models/${encodeURIComponent(selected)}/exchange`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${config.apiKey}`,
      'Content-Type':'application/json'
    },
    body: JSON.stringify({method:'select',id:selected}),
    signal: turn.ctx.signal
  });
  if (!response.ok) throw new Error(`Cursor BYOK model unavailable (${response.status})`);
  const {model} = await response.json();
  if (!model || model.id !== selected) throw Error('Cursor BYOK could not bind the selected model');
  const context = model.contextWindowTokens;
  if (context != null && (!Number.isSafeInteger(context) || context <= 0)) {
    throw new Error('BYOK 上下文窗口必须是完整 token 数值');
  }
  const library = loadNative();
  const details = turn.modelDetails?.clone() ?? library.__byokCreateModelDetails(model.modelId);
  details.modelId = model.modelId;
  details.displayModelId = model.modelId;
  const options = {
    ...turn.runOptions
  };
  if (options.requestedModel) {
    options.requestedModel = options.requestedModel.clone();
    options.requestedModel.modelId = model.modelId;
    // BYOK owns this setting. Do not let stale per-chat values override a save/reset.
    options.requestedModel.parameters = (options.requestedModel.parameters ?? []).filter(p => p.id !== 'context');
    if (context != null) options.requestedModel.parameters.push({id: 'context', value: String(context)});
  }
  const Client = library.__byokLocalAgentClient();
  const selectedEffort = options.requestedModel?.parameters?.find(p => p.id === 'reasoning')?.value;
  const advertisedEffort = model.reasoningEfforts?.includes(selectedEffort) ? selectedEffort : undefined;
  const parameters = options.requestedModel?.parameters;
  const selectedSpeed = parameters?.find(p => p.id === 'service_tier')
    ?? parameters?.find(p => p.id === 'speed') ?? parameters?.find(p => p.id === 'fast');
  let fast;
  if (selectedSpeed?.value === 'ultrafast') {
    if (!model.serviceTiers?.includes('ultrafast')) throw Error('Ultrafast is unavailable for this account and model');
    fast = 'ultrafast';
  } else if (selectedSpeed) {
    const enabled = ['priority','fast','true'].includes(selectedSpeed.value);
    if (enabled && Array.isArray(model.serviceTiers) && !model.supportsFast) throw Error('Fast is unavailable for this account and model');
    if (model.supportsFast || model.serviceTiers?.length) fast = String(enabled);
  }
  const endpoint = {
    baseUrl: `${config.baseUrl}/models/${encodeURIComponent(selected)}/v1`,
    apiKey: config.apiKey
  };
  const refreshed = await library.__byokRefreshModels({
    ...endpoint,
    fetchImpl: (url, init) => fetch(url, {...init, signal: turn.ctx.signal})
  });
  if (!hasDiscoveredModel(refreshed,model.modelId,config.driverProfile?.modelDiscoveryLists)) throw new Error('Cursor BYOK model metadata unavailable');
  return {
    details,
    options,
    client: new Client({
      __byokConversationActionReceiver: receiver,
      localProvider: {
        kind: 'http',
        endpoints: [endpoint],
        __byokWebSearch: createWebSearch?.(model.modelId)
      },
      defaultModel: details,
      availableModels: () => [details],
      privacyMode: getPrivacyMode(),
      customHeaders: {
        ...(advertisedEffort ? {'x-byok-reasoning-effort':advertisedEffort} : {}),
        ...(fast !== undefined ? {'x-byok-fast':fast} : {}),
        ...(turn.runOptions.conversationId ? {
          'x-byok-conversation-id': turn.runOptions.conversationId
        } : {}),
        ...(turn.runOptions.generationUUID ? {
          'x-byok-generation-id': turn.runOptions.generationUUID
        } : {})
      },
      maxRetries: 10,
      enableSmartModeClassifier: true
    })
  };
}
exports.route = route;

// Only the Task model selection uses the configuration identity. Cursor still
// builds prompts and provider requests from the real model ID in route().
function taskModels(options, nativeFactory) {
  const endpoint = options.localProvider?.kind === 'http' ? options.localProvider.endpoints?.[0]?.baseUrl : undefined;
  const match = endpoint && new URL(endpoint).pathname.match(/^\/__byok-native__\/models\/([^/]+)\/v1\/?$/);
  const routeId = match && decodeURIComponent(match[1]);
  const original = nativeFactory(options);
  if (!routeId?.startsWith('byok:')) return original;
  const routed = nativeFactory({
    ...options,
    modelId: routeId,
    availableModels: options.availableModels?.map(model => model.modelId === options.modelId ? {...model, modelId: routeId} : model),
  });
  return {
    ...routed,
    getTaskToolConfig: modelId => original.getTaskToolConfig(modelId === routeId ? options.modelId : modelId),
  };
}
exports.taskModels = taskModels;
