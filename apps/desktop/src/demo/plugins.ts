import type { PluginDescriptor } from "../shared/api";
import codexIcon from "../../../../server/plugins/build-in/codex-auth/assets/codex.svg";
import grokIcon from "../../../../server/plugins/build-in/grok-auth/assets/grok.svg";
import googleIcon from "../../../../server/plugins/build-in/antigravity-auth/assets/antigravity.svg";

const provider = (id: string, name: string, icon: string, modelIds: string[], invalid = false): PluginDescriptor => ({
  id, name, version: "demo", author: "Demo",
  icon,
  providers: [{
    id: "models", pluginId: id, displayName: name, description: null, providerType: "openai-responses",
    resourceType: "account", hasModels: true, configured: true,
    models: modelIds.map((modelId) => ({
      id: `plugin:${id}/${modelId}`, pluginId: id, pluginName: name, providerId: "models", modelId, displayName: modelId,
      description: null, icon: "", providerType: "openai-responses", maxOutputTokens: 16384, images: true, enabled: true,
      contextWindowTokens: null, reasoningEfforts: [], defaultReasoningEffort: null,
    })),
  }],
  resources: [{
    type: "account", displayName: name, add: [], import: null, canRefresh: true, canRemove: false, actions: [],
    resources: [{
      id: "demo-account", displayName: "Demo account", description: "Demo only",
      state: invalid ? { status: "invalid", message: "Demo: authorization expired" } : { status: "ready" },
      metrics: [], createdAtMs: Date.UTC(2026, 9, 20),
    }],
  }],
});

export const demoPlugins = [
  provider("demo.codex", "Codex", codexIcon, ["GPT-6.1-Sol", "GPT-6-Astra", "GPT-6-Luna"]),
  provider("demo.grok", "Grok", grokIcon, ["Grok 4.7", "Grok 4.6"], true),
  provider("demo.google", "Google", googleIcon, ["Gemini Preview"]),
];
