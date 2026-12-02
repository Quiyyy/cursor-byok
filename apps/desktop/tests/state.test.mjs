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
    const {initializeApp} = await server.ssrLoadModule("/src/shell/refresh.ts");
    const {modelsStore} = await server.ssrLoadModule("/src/features/models/state.ts");
    const {pluginsStore} = await server.ssrLoadModule("/src/features/plugins/state.ts");
    const {cursorStore} = await server.ssrLoadModule("/src/features/cursor/state.ts");
    await initializeApp();
    assert.equal(modelsStore.getSnapshot().models.length,1);
    assert.equal(modelsStore.getSnapshot().error,null);
    assert.equal(cursorStore.getSnapshot().cursorHarness.integration,"disabled");
    assert.match(pluginsStore.getSnapshot().error,/Synthetic plugin failure/);
    requests.length = 0;
    await modelsStore.createModels([]);
    assert.equal(modelsStore.getSnapshot().models.length,2);
    assert(requests.length > 0);
    assert(requests.every(path=>["/models","/model-settings","/settings/cursor-model"].includes(path)),requests.join(","));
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

test("settings refresh recovers model choices without querying takeover", async () => {
  const originals = Object.fromEntries(["fetch","localStorage","window","document","t"].map(key=>[key,globalThis[key]]));
  const timers = new Set();
  globalThis.localStorage = {getItem:()=>null};
  globalThis.window = {location:{protocol:"http:",hostname:"127.0.0.1"},setTimeout:(callback,delay)=>{const timer=setTimeout(callback,delay);timers.add(timer);return timer;},clearTimeout};
  globalThis.document = {documentElement:{dataset:{}},currentScript:null};
  globalThis.t = text=>text;
  const requests = [];
  const model = {model_hash:"saved-model",model_id:"model",display_name:"Saved model"};
  const plugin = {id:"saved-plugin",providers:[]};
  let failing = true;
  globalThis.fetch = async (url, options = {}) => {
    const path = new URL(String(url),"http://127.0.0.1").pathname.replace("/__byok-api__/api","");
    requests.push({path,method:options.method??"GET"});
    if (failing && ["/models","/plugins"].includes(path)) return Response.json({message:"Temporary catalog failure"},{status:503});
    const body = path === "/models" ? [model] : path === "/plugins" ? [plugin]
      : path === "/plugins/runtime" ? {state:"ready"}
      : path === "/settings/cursor-model" ? {model_id:"",updated_at_ms:0}
      : path === "/harness/cursor/status" ? {ca:"ready",integration:"disabled"} : {};
    return Response.json(body);
  };
  const server = await createServer({root:fileURLToPath(new URL("../",import.meta.url)),configFile:false,server:{middlewareMode:true,watch:null},appType:"custom"});
  try {
    const {initializeApp,refreshPage} = await server.ssrLoadModule("/src/shell/refresh.ts");
    const {modelsStore} = await server.ssrLoadModule("/src/features/models/state.ts");
    const {pluginsStore} = await server.ssrLoadModule("/src/features/plugins/state.ts");
    await initializeApp();
    assert.equal(modelsStore.getSnapshot().models.length,0);
    assert.equal(pluginsStore.getSnapshot().plugins.length,0);
    failing = false;
    requests.length = 0;
    await refreshPage("/settings");
    assert.deepEqual(modelsStore.getSnapshot().models,[model]);
    assert.deepEqual(pluginsStore.getSnapshot().plugins,[plugin]);
    assert.equal(modelsStore.getSnapshot().error,null);
    assert.equal(pluginsStore.getSnapshot().error,null);
    assert(requests.some(request=>request.path==="/settings/ports"));
    assert(requests.every(request=>request.method==="GET" && !request.path.startsWith("/harness/")));
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis,originals);
    await server.close();
  }
});

test("callsStore ignores stale out-of-order refresh responses", async () => {
  const originals = Object.fromEntries(["fetch", "window", "t"].map(key => [key, globalThis[key]]));
  const timers = new Set();
  globalThis.window = {
    location: { protocol: "http:", hostname: "127.0.0.1" },
    setTimeout: (callback, delay) => { const timer = setTimeout(callback, delay); timers.add(timer); return timer; },
    clearTimeout,
  };
  globalThis.t = text => text;
  const queue = [];
  globalThis.fetch = async () => {
    const entry = queue.shift();
    assert(entry, "unexpected extra fetch call");
    return entry.promise;
  };
  const enqueue = () => {
    const deferred = Promise.withResolvers();
    queue.push(deferred);
    return deferred;
  };
  const server = await createServer({ root: fileURLToPath(new URL("../", import.meta.url)), configFile: false, server: { middlewareMode: true, watch: null }, appType: "custom" });
  try {
    const { callsStore } = await server.ssrLoadModule("/src/features/calls/state.ts");

    // 1. Stale success arriving after fresh success must be ignored.
    const staleSuccess = enqueue();
    const freshSuccess = enqueue();
    const req1 = callsStore.refreshCalls();
    const req2 = callsStore.refreshCalls();
    freshSuccess.resolve(Response.json([{ call_id: "newer", status: "completed" }]));
    await req2;
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["newer"]);
    assert.equal(callsStore.getSnapshot().error, null);
    staleSuccess.resolve(Response.json([{ call_id: "stale", status: "running" }]));
    await req1;
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["newer"]);
    assert.equal(callsStore.getSnapshot().error, null);

    // 2. Stale error arriving after fresh success must not clobber calls or set error.
    const staleError = enqueue();
    const freshAfterError = enqueue();
    const req3 = callsStore.refreshCalls();
    const req4 = callsStore.refreshCalls();
    freshAfterError.resolve(Response.json([{ call_id: "latest-ok", status: "completed" }]));
    await req4;
    staleError.resolve(Response.json({ message: "Stale failure" }, { status: 503 }));
    await req3;
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["latest-ok"]);
    assert.equal(callsStore.getSnapshot().error, null);

    // 3. Stale success arriving after fresh error must not overwrite the newer error or calls.
    const staleSuccessAfterError = enqueue();
    const freshError = enqueue();
    const req5 = callsStore.refreshCalls();
    const req6 = callsStore.refreshCalls();
    freshError.resolve(Response.json({ message: "Fresh failure" }, { status: 503 }));
    await req6;
    assert.equal(callsStore.getSnapshot().error, "Fresh failure");
    staleSuccessAfterError.resolve(Response.json([{ call_id: "stale-after-error", status: "running" }]));
    await req5;
    assert.equal(callsStore.getSnapshot().error, "Fresh failure");
    assert.deepEqual(callsStore.getSnapshot().calls.map(call => call.call_id), ["latest-ok"]);
  } finally {
    timers.forEach(clearTimeout);
    Object.assign(globalThis, originals);
    await server.close();
  }
});
