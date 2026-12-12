import type {
  CallDetail,
  CommitSettings,
  TokenPricingSettings,
  CursorHarnessStatus,
  CursorUpdateStatus,
  ExternalApiSettings,
  LlmCall,
  Model,
  ModelInput,
  ModelSettings,
  Overview,
  OverviewTokenUsageBucket,
  ProxySettings,
  StatisticsStorage,
  TabSettings,
} from "../shared/api";
import { demoPlugins } from "./plugins";
import { modelProviderName } from "../shared/utils/modelProvider";

const API_ROOT = "/__byok-api__/api";
const FIXED_NOW = Date.now();
const DAY_MS = 86_400_000;
// Each pair marks a work period, in UTC days before the demo was opened.
const DEMO_WORK_PERIODS = [[0, 32], [58, 76], [118, 144], [202, 213], [280, 295]] as const;
const DEMO_DAILY_LOAD = [0.55, 0.22, 0, 0.84, 0.41, 0.15, 0, 1, 0.3, 0, 0.68, 0.19, 0.4];
let commitSettings: CommitSettings = { model_id: "", prompt: "", prompt_locale: "zh-CN" };
let pricing: TokenPricingSettings = { input_per_million: 5, output_per_million: 25, cache_read_per_million: 0.5, cache_write_per_million: 6.25 };
const modelSettings: Record<string, Pick<ModelSettings, "context_window_tokens">> = {};

function demoModelSettings(id: string): ModelSettings {
  const model = models.find(model => model.model_hash === id);
  const plugin = demoPlugins.flatMap(plugin => plugin.providers.flatMap(provider => provider.models)).find(model => model.id === id);
  const name = (model?.model_id ?? plugin?.modelId ?? "").toLowerCase();
  return {
    context_window_tokens: modelSettings[id]?.context_window_tokens ?? model?.context_window_tokens ?? null,
    default_context_window_tokens: name.startsWith("gpt-") ? 1000000 : name.startsWith("grok") ? 500000 : plugin?.contextWindowTokens ?? 200000,
  };
}

const models: Model[] = [
  createModel({ hash: "mock-claude-sonnet", order: 1, name: "Claude Sonnet 4", type: "anthropic", url: "https://api.anthropic.com", modelId: "claude-sonnet-4-20250514" }),
  createModel({ hash: "mock-claude-opus", order: 2, name: "Claude Opus 4", type: "anthropic", url: "https://api.anthropic.com", modelId: "claude-opus-4-20250514" }),
  createModel({ hash: "mock-gpt", order: 3, name: "GPT-5.2", type: "openai", url: "https://api.openai.com", modelId: "gpt-5.2" }),
  createModel({ hash: "mock-o3", order: 4, name: "o3", type: "openai", url: "https://api.openai.com", modelId: "o3" }),
  createModel({ hash: "mock-deepseek-v3", order: 5, name: "DeepSeek V3.2", type: "openai", url: "https://api.deepseek.com", modelId: "deepseek-chat", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-deepseek-r1", order: 6, name: "DeepSeek R1", type: "openai", url: "https://api.deepseek.com", modelId: "deepseek-reasoner", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-gemini-pro", order: 7, name: "Gemini 2.5 Pro", type: "openai", url: "https://generativelanguage.googleapis.com", modelId: "gemini-2.5-pro", endpoint: "/v1beta/openai/chat/completions" }),
  createModel({ hash: "mock-gemini-flash", order: 8, name: "Gemini 2.5 Flash", type: "openai", url: "https://generativelanguage.googleapis.com", modelId: "gemini-2.5-flash", endpoint: "/v1beta/openai/chat/completions" }),
  createModel({ hash: "mock-qwen-max", order: 9, name: "Qwen3 Max", type: "openai", url: "https://dashscope.aliyuncs.com/compatible-mode", modelId: "qwen3-max", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-qwen-plus", order: 10, name: "Qwen Plus", type: "openai", url: "https://dashscope.aliyuncs.com/compatible-mode", modelId: "qwen-plus", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-kimi-k2", order: 11, name: "Kimi K2", type: "openai", url: "https://api.moonshot.cn", modelId: "kimi-k2-0711-preview", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-kimi-128k", order: 12, name: "Moonshot V1 128K", type: "openai", url: "https://api.moonshot.cn", modelId: "moonshot-v1-128k", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-glm-45", order: 13, name: "GLM-4.5", type: "openai", url: "https://open.bigmodel.cn", modelId: "glm-4.5", endpoint: "/api/paas/v4/chat/completions" }),
  createModel({ hash: "mock-glm-air", order: 14, name: "GLM-4.5-Air", type: "openai", url: "https://open.bigmodel.cn", modelId: "glm-4.5-air", endpoint: "/api/paas/v4/chat/completions" }),
  createModel({ hash: "mock-mistral-large", order: 15, name: "Mistral Large", type: "openai", url: "https://api.mistral.ai", modelId: "mistral-large-latest", endpoint: "/v1/chat/completions" }),
  createModel({ hash: "mock-mistral-small", order: 16, name: "Mistral Small", type: "openai", url: "https://api.mistral.ai", modelId: "mistral-small-latest", endpoint: "/v1/chat/completions" }),
];

const calls: LlmCall[] = Array.from({ length: 24 }, (_, index) => {
  const model = models[index % models.length];
  const failed = index === 7 || index === 19;
  return {
    source: "native_agent",
    call_id: `mock-call-${String(index + 1).padStart(3, "0")}`,
    run_id: `mock-run-${Math.floor(index / 3) + 1}`,
    conversation_id: `mock-conversation-${Math.floor(index / 4) + 1}`,
    model_hash: model.model_hash,
    provider_type: model.type,
    provider_url: model.base_url,
    request_type: model.type === "anthropic" ? "messages" : "responses",
    request_url: model.type === "anthropic" ? `${model.base_url}/v1/messages` : `${model.base_url}${model.openai_endpoint}`,
    model_id: model.model_id,
    display_name: model.display_name,
    reasoning_effort: index % 2 === 0 ? "high" : null,
    fast: index % 3 === 0,
    status: failed ? "failed" : "completed",
    finish_reason: failed ? null : "stop",
    created_at_ms: FIXED_NOW - index * 3 * 60_000,
    ttfb_ms: 210 + index * 13,
    ttfr_ms: 290 + index * 15,
    ttft_ms: 370 + index * 17,
    duration_ms: failed ? 812 : 1_420 + index * 71,
    input_tokens: 4_800 + index * 337,
    output_tokens: failed ? 0 : 820 + index * 43,
    total_tokens: failed ? 4_800 + index * 337 : 5_620 + index * 380,
    cache_read_tokens: 3_100 + index * 251,
    cache_write_tokens: 320 + index * 19,
    reasoning_tokens: index % 2 === 0 ? 420 + index * 11 : null,
    message_count: 14 + (index % 8),
    tool_count: 3 + (index % 5),
    http_status: failed ? 429 : 200,
    error_kind: failed ? "provider_rate_limit" : null,
    error_message: failed ? "Mock provider rate limit" : null,
    detailed: true,
  };
});

let harnessStatus: CursorHarnessStatus = {
  platform: "macos",
  ca: "ready",
  configured_models: models.length,
  enabled_models: models.length,
  integration: "enabled",
  settings_applied: true,
  proxy_url: "http://127.0.0.1:54321",
  ca_install_command: null,
};

let detailed = true;
let portSettings = { proxy_port: 54321, service_port: Number(window.location.port) || (window.location.protocol === "https:" ? 443 : 80) };
let externalApiSettings: ExternalApiSettings = { enabled: false, api_key: "" };
let proxySettings: ProxySettings = {
  mode: "default",
  address: "",
  auth_enabled: false,
  username: "",
  has_password: false,
};
let tabSettings: TabSettings = { mode: "direct", address: "" };
let cursorModelSettings = { model_id: "plugin:demo.grok/Grok 4.7", updated_at_ms: FIXED_NOW };
let storage: StatisticsStorage = { call_count: calls.length };

export function installDemoApi() {
  const nativeFetch = window.fetch.bind(window);

  window.fetch = async (input, init) => {
    const requestUrl = input instanceof Request ? input.url : input instanceof URL ? input.href : input;
    const url = new URL(requestUrl, window.location.href);
    if (!url.pathname.startsWith(API_ROOT)) return nativeFetch(input, init);

    const path = url.pathname.slice(API_ROOT.length) || "/";
    const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
    const body = await readBody(input, init);

    if (path === "/models" && method === "GET") return json(models);
    if (path === "/model-options") return json({
      models: models.map(({ model_hash, model_id, display_name, type, ...model }) =>
        ({ model_hash, model_id, display_name, type, group: modelProviderName(model) })),
      providers: demoPlugins.flatMap(plugin => plugin.providers.filter(p => p.configured).map(p => ({
        pluginId: plugin.id, providerId: p.id, pluginName: plugin.name, displayName: p.displayName, icon: plugin.icon,
        models: p.models.filter(m => m.enabled).map(m => ({ id: m.id, modelId: m.modelId, label: m.displayName })),
      }))),
    });
    if (path === "/settings/cursor-model") {
      if (method === "PUT") cursorModelSettings = { model_id: (body as { model_id: string }).model_id, updated_at_ms: Date.now() };
      return json(cursorModelSettings);
    }
    if (path === "/model-settings") return json(Object.fromEntries([
      ...models.map(model => model.model_hash),
      ...demoPlugins.flatMap(plugin => plugin.providers.flatMap(provider => provider.models.map(model => model.id))),
    ].map(id => [id, demoModelSettings(id)])));
    if (/^\/models\/[^/]+\/settings$/.test(path)) {
      const id = decodeURIComponent(path.split("/")[2]);
      const model = models.find(model => model.model_hash === id);
      if (method === "PUT") {
        modelSettings[id] = body as Pick<ModelSettings, "context_window_tokens">;
        if (model) model.context_window_tokens = modelSettings[id].context_window_tokens;
      }
      return json(demoModelSettings(id));
    }
    if (path === "/models" && method === "POST") {
      const created = (body as { models: ModelInput[] }).models.map((input) => ({ ...input, model_hash: crypto.randomUUID(), created_at_ms: Date.now(), updated_at_ms: Date.now() }));
      models.push(...created);
      return json(created);
    }
    if (path === "/models/order") {
      const hashes = (body as { model_hashes: string[] }).model_hashes;
      models.forEach((model) => { model.sort_order = hashes.indexOf(model.model_hash); });
      models.sort((a, b) => a.sort_order - b.sort_order);
      return json(models);
    }
    if (path === "/models/discover") return json({ models: models.map((model) => model.model_id) });
    if (/^\/models\/[^/]+\/test\/[^/]+$/.test(path) && method === "POST") {
      await demoDelay(init?.signal ?? (input instanceof Request ? input.signal : undefined));
      if (decodeURIComponent(path).includes("demo.grok")) return json({ message: "Demo: authorization expired (401)" }, 502);
      return json({ duration_ms: 1_284, first_valid_response_ms: 418, output_tokens: 42, tokens_per_second: 38.6, tokens_estimated: false, output: "Mock connectivity test passed." });
    }
    if (/^\/models\/[^/]+\/test\/[^/]+$/.test(path)) return empty();
    if (/^\/models\/[^/]+$/.test(path)) {
      const hash = decodeURIComponent(path.slice("/models/".length));
      const index = models.findIndex((model) => model.model_hash === hash);
      if (index < 0) return json({ message: "Demo model not found" }, 404);
      if (method === "DELETE") { models.splice(index, 1); return empty(); }
      models[index] = { ...models[index], ...(body as ModelInput), updated_at_ms: Date.now() };
      return json(models[index]);
    }
    if (path === "/plugins") return json(demoPlugins);
    if (path === "/plugins/runtime") return json({ state: "ready", version: "2.9.6", target: "demo", phase: null, downloaded_bytes: 0, total_bytes: null, error: null });
    if (/^\/plugins\/[^/]+\/providers\/[^/]+\/models\/enabled$/.test(path)) {
      const plugin = demoPlugins.find((entry) => entry.id === decodeURIComponent(path.split("/")[2]));
      const enabled = body as { modelId: string; enabled: boolean };
      const model = plugin?.providers.flatMap((entry) => entry.models).find((entry) => entry.modelId === enabled.modelId);
      if (model) model.enabled = enabled.enabled;
      return empty();
    }
    if (path.startsWith("/plugins/") && path.endsWith("/refresh")) return empty();
    if (path.startsWith("/plugins/") && path.endsWith("/sync")) return json({ models: demoPlugins.find((plugin) => plugin.id === decodeURIComponent(path.split("/")[2]))?.providers[0].models.length ?? 0 });
    if (path === "/settings/pricing") {
      if (method === "PUT") pricing = body as TokenPricingSettings;
      return json(pricing);
    }
    if (path === "/settings/commit") {
      if (method === "PUT") commitSettings = body as CommitSettings;
      const default_prompt = commitSettings.prompt_locale === "zh-CN" ? "根据变更生成简明的提交信息。" : "Write a concise commit message for these changes.";
      return json({ ...commitSettings, default_prompt });
    }
    if (path === "/overview") return json(createOverview(url.searchParams));
    if (path === "/llm-calls") return json(calls);
    if (path.startsWith("/llm-calls/")) return json(createCallDetail(path.slice("/llm-calls/".length)));
    if (path === "/harness/cursor/status") return json(harnessStatus);
    if (path === "/harness/cursor/service" && method === "GET") return json({
      binding: "native", customized: false, local: false, hasWorkspace: false, workspace: "",
      pendingActivation: false, recoveryPending: false, pid: null,
    });
    if (method === "POST" && (path === "/desktop/open-cursor-service"
      || path === "/harness/cursor/service/workspace" || path === "/harness/cursor/service")) {
      return json({ message: t("请在桌面应用中编辑和管理 Cursor 适配源码。") }, 501);
    }
    if (path === "/cursor-update") return json({
      supported:false, unsupported_kind:"platform", unsupported_reason:null, enabled:false, current_version:null, current_commit:null,
      phase:"idle", busy:false,
      can_cancel:false, downloaded_bytes:0, total_bytes:null, candidate:null, error:null, recovery_required:false,
    } satisfies CursorUpdateStatus);
    if (path === "/harness/cursor/ca/initialize") return json(harnessStatus);
    if (path === "/harness/cursor/enabled") {
      const enabled = Boolean((body as { enabled?: unknown } | null)?.enabled);
      harnessStatus = {
        ...harnessStatus,
        integration: enabled ? "enabled" : "disabled",
        settings_applied: enabled,
        proxy_url: enabled ? "http://127.0.0.1:54321" : null,
      };
      return json(harnessStatus);
    }
    if (path === "/settings/observability" && method === "GET") return json({ detailed });
    if (path === "/settings/observability") {
      detailed = Boolean((body as { detailed?: unknown } | null)?.detailed);
      return json({ detailed });
    }
    if (path === "/settings/ports" && method === "GET") return json(portSettings);
    if (path === "/settings/ports") {
      portSettings = body as typeof portSettings;
      return json(portSettings);
    }
    if (path === "/settings/external-api" && method === "GET") return json(externalApiSettings);
    if (path === "/settings/external-api") {
      externalApiSettings = body as ExternalApiSettings;
      return json(externalApiSettings);
    }
    if (path === "/settings/storage/statistics" && method === "GET") return json(storage);
    if (path === "/settings/storage/statistics") {
      const scope = (body as { scope?: string } | null)?.scope ?? "details";
      storage = scope === "all" ? { call_count: 0 } : storage;
      return json(storage);
    }
    if (path === "/settings/proxy" && method === "GET") return json(proxySettings);
    if (path === "/settings/proxy") {
      const next = body as Partial<ProxySettings>;
      proxySettings = { ...proxySettings, ...next, has_password: Boolean(next.has_password) };
      return json(proxySettings);
    }
    if (path === "/settings/tab" && method === "GET") return json(tabSettings);
    if (path === "/settings/tab") {
      tabSettings = body as TabSettings;
      return json(tabSettings);
    }
    if (path === "/settings/desktop" && method === "GET") return json({ silent_start: false, show_dock_icon: true });
    if (path === "/settings/desktop") return json(body);
    if (path === "/desktop/open-external-url") {
      const target = (body as { url?: string } | null)?.url;
      if (target) {
        const next = new URL(target, window.location.href);
        if (next.origin === window.location.origin && next.hash) window.open(next.href, "_blank", "noopener");
      }
      return empty();
    }
    return json({ message: `Unhandled demo endpoint: ${method} ${path}` }, 404);
  };

  const NativeEventSource = window.EventSource;
  if (typeof NativeEventSource === "function") {
    class DemoEventSource extends EventTarget {
      static readonly CONNECTING = NativeEventSource.CONNECTING;
      static readonly OPEN = NativeEventSource.OPEN;
      static readonly CLOSED = NativeEventSource.CLOSED;
      readonly CONNECTING = NativeEventSource.CONNECTING;
      readonly OPEN = NativeEventSource.OPEN;
      readonly CLOSED = NativeEventSource.CLOSED;
      readonly url: string;
      readonly withCredentials: boolean;
      readyState: number = NativeEventSource.CONNECTING;
      onopen: ((this: EventSource, event: Event) => unknown) | null = null;
      onmessage: ((this: EventSource, event: MessageEvent) => unknown) | null = null;
      onerror: ((this: EventSource, event: Event) => unknown) | null = null;
      private openTimer: number | null = null;

      constructor(url: string | URL, init?: EventSourceInit) {
        super();
        const resolved = new URL(String(url), window.location.href);
        this.url = resolved.href;
        this.withCredentials = Boolean(init?.withCredentials);
        if (!resolved.pathname.startsWith(API_ROOT)) {
          return new NativeEventSource(url, init) as unknown as DemoEventSource;
        }
        this.openTimer = window.setTimeout(() => {
          this.openTimer = null;
          if (this.readyState === this.CLOSED) return;
          this.readyState = this.OPEN;
          const event = new Event("open");
          this.onopen?.call(this as unknown as EventSource, event);
          this.dispatchEvent(event);
        }, 0);
      }

      close() {
        if (this.openTimer !== null) {
          window.clearTimeout(this.openTimer);
          this.openTimer = null;
        }
        this.readyState = this.CLOSED;
      }
    }

    window.EventSource = DemoEventSource as unknown as typeof EventSource;
  }
}

function demoDelay(signal?: AbortSignal | null) {
  return new Promise<void>((resolve, reject) => {
    if (signal?.aborted) { reject(new DOMException("Aborted", "AbortError")); return; }
    const abort = () => { clearTimeout(timer); reject(new DOMException("Aborted", "AbortError")); };
    const timer = window.setTimeout(() => { signal?.removeEventListener("abort", abort); resolve(); }, 3000);
    signal?.addEventListener("abort", abort, { once: true });
  });
}

function createModel({ hash, order, name, type, url, modelId, endpoint = "/v1/responses" }: {
  hash: string;
  order: number;
  name: string;
  type: Model["type"];
  url: string;
  modelId: string;
  endpoint?: string;
}): Model {
  return {
    model_hash: hash,
    sort_order: order,
    display_name: name,
    group_name: null,
    type,
    base_url: url,
    use_full_url: false,
    api_key: "demo-key",
    tooltip_data: `${name} Mock 通道`,
    model_id: modelId,
    reasoning_effort: type === "openai" ? "high" : null,
    openai_endpoint: type === "openai" ? endpoint : "",
    openai_extra_params_enabled: false,
    openai_extra_params: {},
    custom_headers_enabled: false,
    custom_headers: {},
    anthropic_extra_params_enabled: false,
    anthropic_extra_params: {},
    context_window_tokens: 200_000,
    max_completion_tokens: type === "openai" ? 32_000 : null,
    anthropic_max_tokens: type === "anthropic" ? 32_000 : null,
    anthropic_thinking_effort: type === "anthropic" ? "high" : null,
    thinking_budget_tokens: null,
    created_at_ms: FIXED_NOW - order * 86_400_000,
    updated_at_ms: FIXED_NOW,
  };
}

function createOverview(params: URLSearchParams): Overview {
  const start = Number(params.get("start_ms"));
  const end = Number(params.get("end_ms"));
  const duration = Number.isFinite(start) && Number.isFinite(end) && end > start ? end - start : 365 * 86_400_000;
  const granularity = duration <= 2 * 60 * 60_000 ? "minute" : duration <= 2 * 86_400_000 ? "hour" : "day";
  const step = granularity === "minute" ? 60_000 : granularity === "hour" ? 3_600_000 : 86_400_000;
  const count = granularity === "minute" ? Math.min(60, Math.max(10, Math.ceil(duration / step))) : granularity === "hour" ? Math.min(24, Math.max(8, Math.ceil(duration / step))) : Math.min(365, Math.max(7, Math.ceil(duration / step)));
  const series = createSeries(count, step, Number.isFinite(end) && end > 0 ? end : FIXED_NOW);
  const totals = series.reduce((sum, bucket) => ({
    input: sum.input + bucket.input_tokens,
    cacheRead: sum.cacheRead + bucket.cache_read_tokens,
    cacheWrite: sum.cacheWrite + bucket.cache_write_tokens,
    output: sum.output + bucket.output_tokens,
  }), { input: 0, cacheRead: 0, cacheWrite: 0, output: 0 });
  const activeBuckets = series.filter((bucket) => bucket.input_tokens > 0).length;
  const llmCalls = Math.round(activeBuckets * 5.4);
  const failedCalls = Math.ceil(llmCalls * 0.008);

  return {
    metrics: {
      llm_calls: llmCalls,
      successful_calls: llmCalls - failedCalls,
      failed_calls: failedCalls,
      token_usage: totals.input + totals.cacheRead + totals.cacheWrite + totals.output,
      prompt_tokens: totals.input + totals.cacheRead + totals.cacheWrite,
      input_tokens: totals.input,
      cache_read_tokens: totals.cacheRead,
      cache_write_tokens: totals.cacheWrite,
      output_tokens: totals.output,
    },
    token_usage_granularity: granularity,
    token_usage_series: series,
  };
}

function createSeries(count: number, step: number, end: number): OverviewTokenUsageBucket[] {
  const lastBucket = Math.floor((end - 1) / step) * step;
  const today = Math.floor(FIXED_NOW / DAY_MS);
  return Array.from({ length: count }, (_, index) => {
    const bucketStart = lastBucket - (count - index - 1) * step;
    const daysAgo = today - Math.floor(bucketStart / DAY_MS);
    const worked = DEMO_WORK_PERIODS.some(([first, last]) => daysAgo >= first && daysAgo <= last);
    const dailyLoad = worked ? DEMO_DAILY_LOAD[daysAgo % DEMO_DAILY_LOAD.length] : 0;
    const wave = step === DAY_MS ? dailyLoad : dailyLoad * (0.72 + (Math.floor(bucketStart / step) % 31) / 50);
    return {
      bucket_start_ms: bucketStart,
      // input : cache_read = 1 : 99，使默认口径缓存命中率恰为 99%
      input_tokens: Math.round(800 * wave),
      cache_read_tokens: Math.round(79_200 * wave),
      cache_write_tokens: Math.round(7_500 * wave),
      output_tokens: Math.round(12_500 * wave),
    };
  });
}

function createCallDetail(id: string): CallDetail {
  const call = calls.find((item) => item.call_id === decodeURIComponent(id)) ?? calls[0];
  return {
    call,
    request: {
      headers: { authorization: "Bearer sk-demo-••••", "content-type": "application/json" },
      body: { model: call.model_id, stream: true, messages: [{ role: "user", content: "Mock Agent request" }] },
      byte_count: 8_426,
    },
    response_chunks: [
      { seq: 1, received_offset_ms: 418, data: "event: response.created", byte_count: 128 },
      { seq: 2, received_offset_ms: 512, data: "event: response.output_text.delta", byte_count: 256 },
    ],
  };
}

async function readBody(input: RequestInfo | URL, init?: RequestInit): Promise<unknown> {
  const raw = init?.body ?? (input instanceof Request ? await input.clone().text() : null);
  if (typeof raw !== "string" || raw.length === 0) return null;
  try { return JSON.parse(raw) as unknown; }
  catch { return raw; }
}

function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function empty() {
  return new Response(null, { status: 204 });
}
