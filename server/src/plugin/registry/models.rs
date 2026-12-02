//! Owns provider model discovery, selection and metadata.
use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginModelChoices {
    plugin_id: String,
    provider_id: String,
    plugin_name: String,
    display_name: serde_json::Value,
    icon: String,
    models: Vec<ModelChoice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelChoice {
    id: String,
    model_id: String,
    label: String,
}

impl PluginRegistry {
    pub async fn model_choices(&self) -> Vec<PluginModelChoices> {
        let Some(executable) = self.inner.runtime.executable() else {
            return Vec::new();
        };
        let mut groups = Vec::new();
        for entry in self.catalog_entries(&executable).await {
            for provider in &entry.definition.providers {
                let stored = self
                    .inner
                    .state
                    .models(&entry.manifest.id, &provider.id)
                    .await
                    .unwrap_or_default();
                if stored.is_empty() || !self.provider_configured(&entry, provider, &stored).await {
                    continue;
                }
                let models: Vec<_> = stored
                    .into_iter()
                    .filter(|m| m.enabled)
                    .map(|m| ModelChoice {
                        id: super::super::descriptor::model_id(
                            &entry.manifest.id,
                            &provider.id,
                            &m.id,
                        ),
                        model_id: m.id,
                        label: m.display_name,
                    })
                    .collect();
                if !models.is_empty() {
                    groups.push(PluginModelChoices {
                        plugin_id: entry.manifest.id.clone(),
                        provider_id: provider.id.clone(),
                        plugin_name: entry.manifest.name.clone(),
                        display_name: provider.display_name.clone(),
                        icon: entry.icon.clone(),
                        models,
                    });
                }
            }
        }
        groups
    }

    pub(super) async fn provider_models(
        &self,
        plugin_id: &str,
        provider: &ProviderDefinition,
    ) -> Result<Vec<StoredModel>> {
        let mut models = self.inner.state.models(plugin_id, &provider.id).await?;
        if let Some(kind) = &provider.resource_type {
            if models.iter().any(|model| model.service_tiers.is_some()) {
                let account = self.select_resource(plugin_id, kind).await.ok();
                for model in &mut models {
                    model.restrict_service_tiers(account.as_ref().map(|r| r.id.as_str()));
                }
            }
        }
        Ok(models)
    }

    pub async fn configured_models(&self) -> Vec<PluginModelDescriptor> {
        let Some(executable) = self.inner.runtime.executable() else {
            return Vec::new();
        };
        self.configured_models_in(self.entries(&executable).await)
            .await
    }

    pub(crate) async fn catalog_models(&self) -> Vec<PluginModelDescriptor> {
        let Some(executable) = self.inner.runtime.executable() else {
            return Vec::new();
        };
        self.configured_models_in(self.catalog_entries(&executable).await)
            .await
    }

    async fn configured_models_in(&self, entries: Vec<PluginEntry>) -> Vec<PluginModelDescriptor> {
        let mut models = Vec::new();
        for entry in entries {
            for provider in &entry.definition.providers {
                let stored = self
                    .provider_models(&entry.manifest.id, provider)
                    .await
                    .unwrap_or_default();
                if stored.is_empty() || !self.provider_configured(&entry, provider, &stored).await {
                    continue;
                }
                models.extend(stored.iter().filter(|model| model.enabled).map(|model| {
                    PluginModelDescriptor::new(
                        &entry.manifest.id,
                        &entry.manifest.name,
                        &entry.icon,
                        provider,
                        model,
                    )
                }));
            }
        }
        models
    }

    pub async fn model_descriptor(&self, model_id: &str) -> Result<PluginModelDescriptor> {
        let (plugin_id, provider_id, upstream_id) = parse_model_id(model_id)
            .ok_or_else(|| Error::Provider(format!("invalid plugin model ID: {model_id}")))?;
        let executable = self.executable()?;
        let entry = self.find_entry(&executable, plugin_id).await?;
        let provider = find_provider(&entry, provider_id)?;
        let stored = self
            .provider_models(plugin_id, provider)
            .await?
            .into_iter()
            .find(|model| model.id == upstream_id)
            .ok_or_else(|| Error::RunNotFound(format!("plugin model {model_id}")))?;
        Ok(PluginModelDescriptor::new(
            plugin_id,
            &entry.manifest.name,
            &entry.icon,
            provider,
            &stored,
        ))
    }

    pub async fn plan_model(&self, model_id: &str) -> Result<PluginInvocationPlan> {
        let model = self.model_descriptor(model_id).await?;
        let request_url = format!("plugin://{}/{}", model.plugin_id, model.provider_id);
        Ok(PluginInvocationPlan { model, request_url })
    }

    pub async fn supports_native_responses(&self, model_id: &str) -> Result<bool> {
        let (plugin_id, provider_id, _) = parse_model_id(model_id)
            .ok_or_else(|| Error::Protocol("invalid plugin model ID".into()))?;
        let entry = self.find_entry(&self.executable()?, plugin_id).await?;
        Ok(find_provider(&entry, provider_id)?
            .native_responses
            .supported())
    }

    pub async fn preserves_responses(&self, model_id: &str) -> Result<bool> {
        let (plugin_id, provider_id, _) = parse_model_id(model_id)
            .ok_or_else(|| Error::Protocol("invalid plugin model ID".into()))?;
        let entry = self.find_entry(&self.executable()?, plugin_id).await?;
        Ok(find_provider(&entry, provider_id)?
            .native_responses
            .always())
    }

    pub async fn sync_models(&self, plugin_id: &str, provider_id: &str) -> Result<usize> {
        let executable = self.executable()?;
        let entry = self.find_entry(&executable, plugin_id).await?;
        let provider = find_provider(&entry, provider_id)?.clone();
        self.sync_provider_models(&entry, &executable, &provider)
            .await
    }

    pub async fn set_model_enabled(
        &self,
        plugin_id: &str,
        provider_id: &str,
        model_id: &str,
        enabled: bool,
    ) -> Result<()> {
        let executable = self.executable()?;
        let entry = self.find_entry(&executable, plugin_id).await?;
        let provider = find_provider(&entry, provider_id)?;
        if !provider.has_models {
            return Err(Error::Config(format!(
                "plugin provider '{provider_id}' does not enumerate models"
            )));
        }
        self.inner
            .state
            .set_model_enabled(plugin_id, provider_id, model_id, enabled)
            .await
    }

    pub(super) async fn sync_provider_models_for_resource(
        &self,
        entry: &PluginEntry,
        executable: &Path,
        resource_type: &str,
    ) -> Option<String> {
        let mut errors = Vec::new();
        for provider in entry.definition.providers.clone() {
            if provider.resource_type.as_deref() != Some(resource_type) || !provider.has_models {
                continue;
            }
            if let Err(error) = self
                .sync_provider_models(entry, executable, &provider)
                .await
            {
                errors.push(format!("{}: {error}", provider.id));
            }
        }
        (!errors.is_empty()).then(|| errors.join("; "))
    }

    pub(super) async fn sync_provider_models(
        &self,
        entry: &PluginEntry,
        executable: &Path,
        provider: &ProviderDefinition,
    ) -> Result<usize> {
        if !provider.has_models {
            return Err(Error::Config(format!(
                "plugin provider '{}' does not enumerate models",
                provider.id
            )));
        }
        let plugin_id = &entry.manifest.id;
        let resource = match &provider.resource_type {
            Some(resource_type) => {
                let record = self.select_resource(plugin_id, resource_type).await?;
                let record = self
                    .prepare_resource(entry, executable, resource_type, record, None)
                    .await?;
                Some(record)
            }
            None => None,
        };
        let resource_id = resource.as_ref().map(|r| r.id.clone());
        let worker = self.worker(entry, executable).await;
        let list = |record: Option<&ResourceRecord>| {
            let snapshot = record
                .zip(provider.resource_type.as_deref())
                .map(|(r, kind)| r.snapshot(kind));
            worker.invoke(
                "models.list",
                serde_json::json!({ "providerId": provider.id, "resource": snapshot }),
                CancellationToken::new(),
            )
        };
        let mut value = list(resource.as_ref()).await?;
        if value.get("status").and_then(|s| s.as_str()) == Some("auth-error") {
            if let (Some(record), Some(kind)) = (resource, provider.resource_type.as_deref()) {
                if find_resource(entry, kind)?.can_prepare {
                    let renewed = self
                        .prepare_resource(entry, executable, kind, record.clone(), Some(record))
                        .await?;
                    value = list(Some(&renewed)).await?;
                }
            }
            if value.get("status").and_then(|s| s.as_str()) == Some("auth-error") {
                return Err(Error::Provider(
                    value["message"]
                        .as_str()
                        .unwrap_or("Model catalog authentication failed")
                        .into(),
                ));
            }
        }
        let definitions = value
            .as_array()
            .ok_or_else(|| Error::Protocol("plugin models.list must return an array".into()))?;
        let mut models = Vec::with_capacity(definitions.len());
        let mut seen = std::collections::HashSet::new();
        for definition in definitions {
            let mut model = StoredModel::from_definition(definition)?;
            if model.service_tiers.is_some() {
                model.tier_resource_id.clone_from(&resource_id);
            }
            if seen.insert(model.id.clone()) {
                models.push(model);
            }
        }
        self.inner
            .state
            .replace_models(plugin_id, &provider.id, &models)
            .await?;
        Ok(models.len())
    }
}
