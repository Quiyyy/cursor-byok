import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

test("plugin catalog refresh loads context controls for newly synchronized or enabled models", async () => {
  const originalFetch = globalThis.fetch;
  const originalWindow = globalThis.window;
  globalThis.window = { location: {protocol:"http:",hostname:"127.0.0.1"} };
  const id = "plugin:google/antigravity/gemini-4-carbon";
  let enabled = false;
  const requests = [];
  globalThis.fetch = async (url) => {
    const path = new URL(String(url), "http://127.0.0.1").pathname.replace("/__byok-api__/api", "");
    requests.push(path);
    if (path === "/plugins") return Response.json([{id:"google",providers:[{id:"antigravity",models:enabled?[{id,enabled:true}]:[]}]}]);
    if (path === "/model-settings") return Response.json(enabled ? {[id]:{context_window_tokens:null,default_context_window_tokens:1048576}} : {});
    throw new Error(`Unexpected request: ${path}`);
  };
  const server = await createServer({root:fileURLToPath(new URL("../",import.meta.url)),configFile:false,server:{middlewareMode:true,watch:null},appType:"custom"});
  try {
    const {pluginsStore} = await server.ssrLoadModule("/src/features/plugins/state.ts");
    const {modelsStore} = await server.ssrLoadModule("/src/features/models/state.ts");
    await pluginsStore.refreshPlugins();
    assert.equal(modelsStore.getSnapshot().modelSettings[id], undefined);
    enabled = true;
    await pluginsStore.refreshPlugins();
    assert.equal(pluginsStore.getSnapshot().plugins[0].providers[0].models[0].id,id);
    assert.equal(modelsStore.getSnapshot().modelSettings[id]?.default_context_window_tokens,1048576);
    enabled = false;
    await pluginsStore.refreshPlugins();
    assert.equal(modelsStore.getSnapshot().modelSettings[id],undefined);
    assert(requests.every(path=>["/plugins","/model-settings"].includes(path)));
  } finally {
    globalThis.fetch = originalFetch;
    globalThis.window = originalWindow;
    await server.close();
  }
});

test("feature failures are isolated and model mutations never query takeover", async () => {
  const originals = Object.fromEntries(["fetch","localStorage","window","document","t"].map(key=>[key,globalThis[key]]));
  const timers = new Set();
  const saved = new Map();
  globalThis.localStorage = { getItem: key => saved.get(key) ?? null, setItem: (key,value) => saved.set(key,value) };
  globalThis.window = { location: {protocol:"http:",hostname:"127.0.0.1"}, setTimeout: (callback,delay) => { const timer=setTimeout(callback,delay); timers.add(timer); return timer; }, clearTimeout };
  globalThis.document = { documentElement: {dataset:{}}, currentScript:null };
  globalThis.t = text => text;
  let models = [{model_hash:"one",model_id:"model-one",display_name:"One"}];
  const requests = [];
  globalThis.fetch = async (url, options = {}) => {
    const path = new URL(String(url),"http://127.0.0.1").pathname.replace("/__byok-api__/api","");
    requests.push(path);
    let body;
    if (path === "/plugins") return Response.json({message:"Synthetic plugin failure"},{status:500});
    if (path === "/models") {
      if (options.method === "POST") models = [...models,{model_hash:"two",model_id:"model-two",display_name:"Two"}];
      body = models;
    } else if (path === "/plugins/runtime") body = {state:"ready"};
    else if (path === "/model-settings") body = {};
    else if (path === "/settings/cursor-model") body = {model_id:"",updated_at_ms:0};
    else if (path === "/harness/cursor/status") body = {ca:"ready",integration:"disabled"};
    else body = {};
    return Response.json(body);
  };
  const server = await createServer({root:fileURLToPath(new URL("../",import.meta.url)),configFile:false,server:{middlewareMode:true,watch:null},appType:"custom"});
  try {
    const {initializeApp,refreshPage} = await server.ssrLoadModule("/src/shell/refresh.ts");
    const {modelsStore} = await server.ssrLoadModule("/src/features/models/state.ts");
    const {pluginsStore} = await server.ssrLoadModule("/src/features/plugins/state.ts");
    const {cursorStore} = await server.ssrLoadModule("/src/features/cursor/state.ts");
    await initializeApp();
    assert.deepEqual(requests,["/harness/cursor/status"]);
    await refreshPage("/models");
    assert.equal(modelsStore.getSnapshot().models.length,1);
    assert.equal(modelsStore.getSnapshot().error,null);
    assert.equal(cursorStore.getSnapshot().cursorHarness.integration,"disabled");
    assert(!requests.includes("/plugins"));
    await refreshPage("/providers");
    assert.match(pluginsStore.getSnapshot().error,/Synthetic plugin failure/);
    requests.length = 0;
    await modelsStore.createModels([]);
    assert.equal(modelsStore.getSnapshot().models.length,2);
    assert.equal(requests.filter(path=>path==="/model-options").length,1);
    assert(requests.every(path=>["/models","/model-options","/model-settings","/settings/cursor-model"].includes(path)),requests.join(","));
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis,originals);
    await server.close();
  }
});

test("takeover has an accessible retry after an initial status failure", async () => {
  const originals = Object.fromEntries(["fetch","window","t"].map(key=>[key,globalThis[key]]));
  const timers = new Set();
  globalThis.window = { location: {protocol:"http:",hostname:"127.0.0.1"}, setTimeout: (callback,delay) => { const timer=setTimeout(callback,delay); timers.add(timer); return timer; }, clearTimeout };
  globalThis.t = text => text;
  const requests = [];
  let failing = true;
  globalThis.fetch = async (url, options = {}) => {
    requests.push({url:String(url),method:options.method ?? "GET"});
    return failing
      ? Response.json({message:"Synthetic status failure"},{status:500})
      : Response.json({ca:"ready",integration:"disabled",settings_applied:false});
  };
  const server = await createServer({root:fileURLToPath(new URL("../",import.meta.url)),configFile:false,server:{middlewareMode:true,watch:null},appType:"custom"});
  try {
    const {cursorStore} = await server.ssrLoadModule("/src/features/cursor/state.ts");
    const {CursorTakeover} = await server.ssrLoadModule("/src/features/cursor/CursorTakeover.tsx");
    const {TooltipProvider} = await server.ssrLoadModule("/src/shared/ui/Tooltip.tsx");
    const render = () => renderToStaticMarkup(createElement(TooltipProvider,null,createElement(CursorTakeover)));
    await cursorStore.refresh();
    assert.equal(cursorStore.getSnapshot().cursorHarness,null);
    for (let attempt = 0; attempt < 2; attempt++) {
      const retry = render().match(/<button\b[^>]*aria-label="刷新接入状态"[^>]*>/)?.[0];
      assert(retry,"failed status must expose a retry outside the disabled takeover switch");
      assert(!retry.includes("disabled"),"retry must remain enabled after a failed read");
      await cursorStore.refresh();
    }
    failing = false;
    await cursorStore.refresh();
    assert.equal(cursorStore.getSnapshot().error,null);
    const markup = render();
    const toggle = markup.match(/<button\b[^>]*role="switch"[^>]*>/)?.[0];
    assert(toggle,"healthy status restores the takeover switch");
    assert(!toggle.includes("disabled"));
    assert(!markup.includes('aria-label="刷新接入状态"'));
    assert(requests.every(request => request.method === "GET" && request.url.endsWith("/harness/cursor/status")));
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis,originals);
    await server.close();
  }
});

test("API model writes leave an unused picker idle and supersede an in-flight catalog read", async () => {
  const originalFetch = globalThis.fetch;
  const originalWindow = globalThis.window;
  globalThis.window = { location: { protocol: "http:", hostname: "127.0.0.1" } };
  const firstRead = Promise.withResolvers();
  const model = { model_hash: "one", model_id: "one", display_name: "Original" };
  let saved = model;
  let catalogReads = 0;
  globalThis.fetch = async (url, options = {}) => {
    const path = new URL(String(url), "http://127.0.0.1").pathname.replace("/__byok-api__/api", "");
    if (path === "/model-options") {
      const snapshot = Response.json({ models: [saved], providers: [] });
      if (++catalogReads === 1) await firstRead.promise;
      return snapshot;
    }
    if (path === "/models/one" && options.method === "PUT") {
      saved = JSON.parse(options.body);
      return Response.json(saved);
    }
    if (path === "/models") return Response.json([saved]);
    if (path === "/model-settings" || path === "/settings/cursor-model") return Response.json({});
    throw new Error(`Unexpected request: ${path}`);
  };
  const server = await createServer({ root: fileURLToPath(new URL("../", import.meta.url)), configFile: false, server: { middlewareMode: true, watch: null }, appType: "custom" });
  try {
    const { modelsStore } = await server.ssrLoadModule("/src/features/models/state.ts");
    const { modelChoices, refreshModelChoices } = await server.ssrLoadModule("/src/features/models/choices.ts");
    await modelsStore.createModels([model]);
    assert.equal(catalogReads, 0);

    const pending = refreshModelChoices();
    const renamed = { ...model, display_name: "Renamed" };
    await modelsStore.updateCursorModel(model.model_hash, renamed);
    assert.equal(catalogReads, 2);
    assert.deepEqual(modelChoices.getSnapshot().catalog.models, [renamed]);
    firstRead.resolve();
    await pending;
    assert.deepEqual(modelChoices.getSnapshot().catalog.models, [renamed]);
  } finally {
    firstRead.resolve();
    globalThis.fetch = originalFetch;
    globalThis.window = originalWindow;
    await server.close();
  }
});

test("settings retry recovers model choices without requesting account details or takeover", async () => {
  const originals = Object.fromEntries(["fetch","localStorage","window","document","t"].map(key=>[key,globalThis[key]]));
  const timers = new Set();
  globalThis.localStorage = {getItem:()=>null};
  globalThis.window = {location:{protocol:"http:",hostname:"127.0.0.1"},setTimeout:(callback,delay)=>{const timer=setTimeout(callback,delay);timers.add(timer);return timer;},clearTimeout};
  globalThis.document = {documentElement:{dataset:{}},currentScript:null};
  globalThis.t = text=>text;
  const requests = [];
  const model = {model_hash:"saved-model",model_id:"model",display_name:"Saved model"};
  let failing = true;
  globalThis.fetch = async (url, options = {}) => {
    const path = new URL(String(url),"http://127.0.0.1").pathname.replace("/__byok-api__/api","");
    requests.push({path,method:options.method??"GET"});
    if (failing && path === "/model-options") return Response.json({message:"Temporary catalog failure"},{status:503});
    const body = path === "/model-options" ? {models:[model],providers:[]}
      : path === "/plugins/runtime" ? {state:"ready"}
      : path === "/settings/cursor-model" ? {model_id:"",updated_at_ms:0}
      : path === "/harness/cursor/status" ? {ca:"ready",integration:"disabled"} : {};
    return Response.json(body);
  };
  const server = await createServer({root:fileURLToPath(new URL("../",import.meta.url)),configFile:false,server:{middlewareMode:true,watch:null},appType:"custom"});
  try {
    const {initializeApp,refreshPage} = await server.ssrLoadModule("/src/shell/refresh.ts");
    const {modelChoices,refreshModelChoices} = await server.ssrLoadModule("/src/features/models/choices.ts");
    await initializeApp();
    await refreshModelChoices();
    assert.match(modelChoices.getSnapshot().error,/Temporary catalog failure/);
    failing = false;
    requests.length = 0;
    await refreshPage("/settings");
    assert.deepEqual(modelChoices.getSnapshot().catalog.models,[model]);
    assert.equal(modelChoices.getSnapshot().error,null);
    assert(!requests.some(request=>["/models","/plugins","/model-settings"].includes(request.path)));
    assert(requests.some(request=>request.path==="/settings/ports"));
    assert(requests.every(request=>request.method==="GET" && !request.path.startsWith("/harness/")));
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis,originals);
    await server.close();
  }
});

test("callsStore coalesces concurrent refreshes in single-flight without discarding intermediate results", async () => {
  const originals = Object.fromEntries(["fetch", "window", "t"].map(key => [key, globalThis[key]]));
  const timers = new Set();
  globalThis.window = {
    location: { protocol: "http:", hostname: "127.0.0.1" },
    setTimeout: (callback, delay) => { const timer = setTimeout(callback, delay); timers.add(timer); return timer; },
    clearTimeout,
  };
  globalThis.t = text => text;
  const queue = [];
  let inFlight = 0;
  let maxInFlight = 0;
  let startedFetches = 0;
  globalThis.fetch = async () => {
    const entry = queue.shift();
    assert(entry, "unexpected extra fetch call");
    startedFetches += 1;
    inFlight += 1;
    maxInFlight = Math.max(maxInFlight, inFlight);
    try {
      return await entry.promise;
    } finally {
      inFlight -= 1;
    }
  };
  const enqueue = () => {
    const deferred = Promise.withResolvers();
    queue.push(deferred);
    return deferred;
  };
  const server = await createServer({ root: fileURLToPath(new URL("../", import.meta.url)), configFile: false, server: { middlewareMode: true, watch: null }, appType: "custom" });
  try {
    const { callsStore } = await server.ssrLoadModule("/src/features/calls/state.ts");

    // High-frequency triggers while request #1 is slow must stay single-flight,
    // apply #1's result immediately instead of discarding it, and run one follow-up fetch.
    const batch1 = enqueue();
    const batch2 = enqueue();
    const batch3 = enqueue();
    const p1 = callsStore.refreshCalls();
    const p2 = callsStore.refreshCalls();
    const p3 = callsStore.refreshCalls();
    const p4 = callsStore.refreshCalls();
    assert.equal(p2, p1);
    assert.equal(p3, p1);
    assert.equal(p4, p1);
    assert.equal(startedFetches, 1);
    assert.equal(maxInFlight, 1);

    batch1.resolve(Response.json([{ call_id: "batch-1", status: "running" }]));
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["batch-1"]);
    assert.equal(callsStore.getSnapshot().error, null);
    assert.equal(startedFetches, 2);
    assert.equal(maxInFlight, 1);

    // Another trigger arriving while #2 is in flight queues #3 without overlapping.
    const p5 = callsStore.refreshCalls();
    assert.equal(p5, p1);
    assert.equal(startedFetches, 2);

    batch2.resolve(Response.json([{ call_id: "batch-2", status: "completed" }]));
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["batch-2"]);
    assert.equal(startedFetches, 3);
    assert.equal(maxInFlight, 1);

    batch3.resolve(Response.json([{ call_id: "batch-3", status: "completed" }]));
    await p1;
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["batch-3"]);
    assert.equal(callsStore.getSnapshot().error, null);
    assert.equal(startedFetches, 3);
    assert.equal(maxInFlight, 1);

    // Queued follow-up recovers cleanly from an error without losing sequential ordering.
    const failedFirst = enqueue();
    const recoveredSecond = enqueue();
    const recovery = callsStore.refreshCalls();
    callsStore.refreshCalls();
    failedFirst.resolve(Response.json({ message: "Temporary failure" }, { status: 503 }));
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(callsStore.getSnapshot().error, "Temporary failure");
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["batch-3"]);
    recoveredSecond.resolve(Response.json([{ call_id: "recovered", status: "completed" }]));
    await recovery;
    assert.equal(callsStore.getSnapshot().error, null);
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["recovered"]);
    assert.equal(maxInFlight, 1);
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis, originals);
    await server.close();
  }
});

test("callsStore aborts a hung refresh on timeout, preserves existing calls, and recovers on retry", async () => {
  const originals = Object.fromEntries(["fetch", "window", "t"].map(key => [key, globalThis[key]]));
  const timers = new Set();
  globalThis.window = {
    location: { protocol: "http:", hostname: "127.0.0.1" },
    setTimeout: (callback, delay) => { const timer = setTimeout(callback, delay); timers.add(timer); return timer; },
    clearTimeout,
  };
  globalThis.t = text => text;
  let fetchCount = 0;
  let hungSignal = null;
  globalThis.fetch = async (_url, options = {}) => {
    fetchCount += 1;
    if (fetchCount === 1) {
      return Response.json([{ call_id: "existing-1", status: "completed" }]);
    }
    if (fetchCount === 2) {
      hungSignal = options.signal ?? null;
      return new Promise((_resolve, reject) => {
        options.signal?.addEventListener("abort", () => {
          reject(new DOMException("Aborted", "AbortError"));
        }, { once: true });
      });
    }
    return Response.json([
      { call_id: "recovered-2", status: "completed" },
      { call_id: "existing-1", status: "completed" },
    ]);
  };
  const server = await createServer({ root: fileURLToPath(new URL("../", import.meta.url)), configFile: false, server: { middlewareMode: true, watch: null }, appType: "custom" });
  try {
    const { callsStore } = await server.ssrLoadModule("/src/features/calls/state.ts");

    // 1. Initial refresh populates existing calls.
    await callsStore.refreshCalls({ timeoutMs: 200 });
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["existing-1"]);
    assert.equal(callsStore.getSnapshot().error, null);

    // 2. Second refresh hangs past timeout; another queued trigger must not hot-loop.
    const hung = callsStore.refreshCalls({ timeoutMs: 40 });
    callsStore.refreshCalls({ timeoutMs: 40 });
    await hung;
    assert(hungSignal, "expected AbortSignal to be passed to fetch");
    assert.equal(hungSignal.aborted, true);
    assert.equal(fetchCount, 2);
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["existing-1"]);
    assert.equal(callsStore.getSnapshot().error, "刷新调用记录超时");

    // 3. Subsequent refresh runs cleanly after the lock was released and clears the error.
    await callsStore.refreshCalls({ timeoutMs: 200 });
    assert.equal(fetchCount, 3);
    assert.equal(callsStore.getSnapshot().error, null);
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["recovered-2", "existing-1"]);
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis, originals);
    await server.close();
  }
});
