import { api } from "../../shared/api";
import { createStore } from "../../shared/store/createStore";
import type { PluginDescriptor, PluginRuntimeStatus } from "../../shared/api";
import { modelsStore } from "../models/state";
import { refreshModelChoices } from "../models/choices";
type PluginsState = {
  plugins: PluginDescriptor[];
  pluginRuntime: PluginRuntimeStatus | null;
  busy: boolean;
  error: string | null;
};
const state = createStore<PluginsState>({
  plugins: [],
  pluginRuntime: null,
  busy: false,
  error: null
});
const update = state.update;
let listRequest: Promise<void> | null = null;
function loadPlugins(force = false): Promise<void> {
  if (listRequest && !force) return listRequest;
  update({ busy: true, error: null });
  const current = api.plugins().then(plugins => {
    if (current === listRequest) update({ plugins });
  }).catch(cause => {
    if (current === listRequest) update({ error: cause instanceof Error ? cause.message : String(cause) });
  }).finally(() => {
    if (current === listRequest) {
      listRequest = null;
      update({ busy: false });
    }
  });
  listRequest = current;
  return current;
}
async function perform(task: () => Promise<void>) {
  update({
    error: null
  });
  try {
    await task();
  } catch (cause) {
    update({
      error: cause instanceof Error ? cause.message : String(cause)
    });
  }
}
export const pluginsStore = {
  getSnapshot: state.getSnapshot,
  async refresh() {
    await Promise.all([pluginsStore.refreshPluginRuntime(false), loadPlugins()]);
  },
  async initializePluginRuntime() {
    update({
      error: null
    });
    try {
      const pluginRuntime = await api.initializePluginRuntime();
      update({
        pluginRuntime
      });
      return pluginRuntime;
    } catch (cause) {
      update({
        error: cause instanceof Error ? cause.message : String(cause)
      });
      return null;
    }
  },
  async refreshPluginRuntime(refreshOnReady = true) {
    try {
      const wasReady = state.getSnapshot().pluginRuntime?.state === "ready";
      const pluginRuntime = await api.pluginRuntime();
      update({
        pluginRuntime
      });
      if (refreshOnReady && !wasReady && pluginRuntime.state === "ready") {
        await pluginsStore.refreshPlugins();
      }
      return pluginRuntime;
    } catch (cause) {
      update({
        error: cause instanceof Error ? cause.message : String(cause)
      });
      return null;
    }
  },
  async cancelPluginRuntimeInitialization() {
    try {
      const pluginRuntime = await api.cancelPluginRuntimeInitialization();
      update({
        pluginRuntime
      });
      return pluginRuntime;
    } catch (cause) {
      update({
        error: cause instanceof Error ? cause.message : String(cause)
      });
      return null;
    }
  },
  async refreshPlugins() {
    await Promise.all([loadPlugins(true), modelsStore.refreshModelSettings(), refreshModelChoices(true)]);
  },
  async removePluginConfiguration(pluginId: string) {
    await perform(async () => {
      await api.removePluginConfiguration(pluginId);
      await pluginsStore.refreshPlugins();
    });
  }
};
export const usePluginsStore = state.useSnapshot;
