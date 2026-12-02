import { useEffect, useMemo } from "react";
import type { Locale } from "../../i18n/runtime";
import { pluginText } from "../api";
import { modelChoices, refreshModelChoices } from "../../features/models/choices";
import type { ModelSelectOption } from "../ui/ModelSelect";
import { claudeIcon, flatColorOrganizationIcon, openAiIcon } from "../ui/icons";

export function useConfiguredModelOptions(locale: Locale, revision = 0, enabled = true) {
  const { catalog, error } = modelChoices.useSnapshot();
  useEffect(() => {
    if (enabled) void refreshModelChoices();
  }, [revision, enabled]);
  const options = useMemo(() => {
    if (!catalog) return [];
    const result: ModelSelectOption[] = catalog.models.map(model => ({
      value: model.model_hash,
      label: model.display_name && model.display_name !== model.model_id
        ? `${model.display_name}（${model.model_id}）` : model.display_name || model.model_id,
      group: model.group,
      icon: model.type === "anthropic" ? claudeIcon : openAiIcon,
    }));
    for (const provider of catalog.providers) {
      const group = pluginText(provider.displayName, locale) || provider.pluginName;
      for (const model of provider.models) {
        result.push({ value: model.id, label: model.label, group, iconSrc: provider.icon || undefined,
          icon: provider.icon ? undefined : flatColorOrganizationIcon });
      }
    }
    return result;
  }, [catalog, locale]);
  return { options, loaded: catalog !== null, error };
}
