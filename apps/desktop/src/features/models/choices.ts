import { api, type AccountModelRow, type ModelChoices } from "../../shared/api";
import { createStore } from "../../shared/store/createStore";

export const modelChoices = createStore<{ catalog: ModelChoices | null; error: string | null }>({
  catalog: null, error: null,
});
let pending: Promise<void> | null = null;

export function accountModelRows(catalog: ModelChoices | null): AccountModelRow[] {
  return catalog?.providers.flatMap(({ pluginId, providerId, pluginName, icon, models }) =>
    models.map(({ id, modelId, label }) => ({ id, modelId, displayName: label, pluginId, providerId, pluginName, icon }))) ?? [];
}

export function refreshModelChoices(afterMutation = false): Promise<void> {
  if (afterMutation && !pending && !modelChoices.getSnapshot().catalog) return Promise.resolve();
  if (!pending || afterMutation) {
    const current = api.modelChoices().then(catalog => {
      if (pending === current) modelChoices.update({ catalog, error: null });
    }).catch(cause => {
      if (pending === current) modelChoices.update({ error: cause instanceof Error ? cause.message : String(cause) });
    }).finally(() => { if (pending === current) pending = null; });
    pending = current;
  }
  return pending;
}
