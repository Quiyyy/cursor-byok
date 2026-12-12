//! Exposes Cursor services outside the Agent loop.

pub mod account;
pub mod commit_message;
pub mod compatibility;
pub mod default_model;
pub(crate) mod entitlement;
pub mod model_catalog;
pub mod tab;

use crate::{
    cursor::model_rpc::{ModelRpc, BUILTIN},
    local_app::{cursor_service::ModelAdapter, CursorHarness, NativeAgent},
};

/// Dependencies for model catalog, TAB and Commit RPCs; no Agent lifecycle.
#[derive(Clone)]
pub struct CursorServices {
    store: crate::store::Store,
    provider: std::sync::Arc<dyn crate::provider::Provider>,
    plugins: Option<crate::plugin::PluginRegistry>,
    native: Option<NativeAgent>,
    harness: Option<CursorHarness>,
}
impl CursorServices {
    pub fn new(
        store: crate::store::Store,
        provider: std::sync::Arc<dyn crate::provider::Provider>,
        plugins: Option<crate::plugin::PluginRegistry>,
    ) -> Self {
        Self {
            store,
            provider,
            plugins,
            native: None,
            harness: None,
        }
    }
    pub fn with_native(mut self, native: crate::local_app::NativeAgent) -> Self {
        self.native = Some(native);
        self.harness = None;
        self
    }
    pub(crate) fn with_harness(mut self, harness: CursorHarness) -> Self {
        self.native = Some(harness.native_agent());
        self.harness = Some(harness);
        self
    }
    pub(crate) fn native(&self) -> crate::Result<&crate::local_app::NativeAgent> {
        self.native
            .as_ref()
            .ok_or_else(|| crate::Error::Config("native Cursor integration is not ready".into()))
    }
    pub fn store(&self) -> &crate::store::Store {
        &self.store
    }
    pub fn plugins(&self) -> Option<&crate::plugin::PluginRegistry> {
        self.plugins.as_ref()
    }
    pub fn provider(&self) -> &std::sync::Arc<dyn crate::provider::Provider> {
        &self.provider
    }
}

/// Hold the same running adapter from alias resolution through the final reply,
/// even if a user applies a new package while the upstream is responding.
#[derive(Clone)]
pub(crate) struct ModelRoute {
    pub method: ModelRpc,
    services: CursorServices,
    adapter: Option<ModelAdapter>,
    custom_rpc: bool,
}

impl ModelRoute {
    pub(crate) fn resolve(services: CursorServices, path: &str) -> Option<Self> {
        let adapter = services
            .harness
            .as_ref()
            .and_then(CursorHarness::model_adapter);
        let method = BUILTIN
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, rpc)| *rpc)
            .or_else(|| match adapter.as_ref().and_then(ModelAdapter::aliases) {
                Some(aliases) => aliases.get(path),
                None => services.native.as_ref()?.model_rpc_alias(path),
            })?;
        let custom_rpc = services
            .native
            .as_ref()
            .is_some_and(|native| native.uses_custom_model_rpc(method));
        Some(Self {
            method,
            services,
            adapter,
            custom_rpc,
        })
    }
}
