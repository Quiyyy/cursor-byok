use super::{NativeAgent, Sources};
use crate::local_app::cursor_service::ModelAdapter;
use crate::{
    cursor::model_rpc::{ModelRpc, ModelRpcAliases},
    Error, Result,
};
use std::path::PathBuf;

const DEFAULT_SOURCE: &str = include_str!("../../../native-agent/adapter/cursor-adapter.mjs");
const GUIDE: &str = include_str!("../../../native-agent/adapter/AGENTS.md");

fn builtin_sources() -> Sources {
    [
        ("cursor-adapter.mjs", DEFAULT_SOURCE),
        (
            "structure.mjs",
            include_str!("../../../native-agent/adapter/structure.mjs"),
        ),
        (
            "model-picker.mjs",
            include_str!("../../../native-agent/adapter/model-picker.mjs"),
        ),
    ]
    .into_iter()
    .map(|(name, source)| (name.to_owned(), source.to_owned()))
    .collect()
}

fn validate_default_samples(samples: &serde_json::Value) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Reply {
        request: SampleRequest,
        encoded: Vec<u8>,
    }
    #[derive(serde::Deserialize)]
    struct SampleRequest {
        path: String,
    }
    for reply in serde_json::from_value::<Vec<Reply>>(samples.clone())? {
        crate::cursor::services::default_model::validate_reply(
            &reply.request.path,
            &reply.encoded,
        )?;
    }
    Ok(())
}

impl NativeAgent {
    pub(in crate::local_app) fn default_service_adapter_sources() -> Sources {
        builtin_sources()
    }
    pub(in crate::local_app) async fn verify_service_adapter(
        &self,
        source: &Sources,
        driver: &super::driver::Driver,
        provider_catalog: serde_json::Value,
    ) -> Result<(ModelRpcAliases, serde_json::Value)> {
        let checked = self
            .run_draft_driver(
                "check-adapter",
                Some(&serde_json::to_vec(
                    &serde_json::json!({"providerCatalog":provider_catalog}),
                )?),
                source,
                driver,
            )
            .await?;
        super::super::update::DiscoveryRequest::parse(checked["updateRequest"].clone())?;
        serde_json::from_value::<crate::cursor::model_request::RequestFields>(
            checked["defaultModelRequestFields"].clone(),
        )?;
        let aliases = serde_json::from_value(checked["modelRpcAliases"].clone())?;
        Ok((
            aliases,
            serde_json::json!({"version":checked["version"],"commit":checked["commit"],"layouts":checked["layouts"],"capabilities":checked["capabilities"],"modelRpcAliases":checked["modelRpcAliases"]}),
        ))
    }

    pub(crate) fn model_rpc_alias(&self, path: &str) -> Option<ModelRpc> {
        self.snapshot()?.native_aliases.as_ref()?.get(path)
    }

    pub(crate) async fn inspect_draft_structure(&self) -> Result<serde_json::Value> {
        let sources = self.draft_source()?;
        let result = self
            .run_draft("inspect-draft-structure", None, &sources)
            .await?;
        serde_json::from_value::<ModelRpcAliases>(result["modelRpcAliases"].clone())?;
        Ok(result)
    }
    async fn run_draft(
        &self,
        mode: &str,
        input: Option<&[u8]>,
        sources: &Sources,
    ) -> Result<serde_json::Value> {
        let driver = self.draft_driver()?;
        self.run_draft_driver(mode, input, sources, &driver).await
    }

    pub(crate) async fn inspect_adapter_structure(&self) -> Result<serde_json::Value> {
        let driver = self.active_driver()?;
        self.run_with_driver("inspect-structure", None, self.app_path(), None, &driver)
            .await
    }
    pub(crate) fn builtin_adapter_reference() -> serde_json::Value {
        serde_json::json!({"sources":builtin_sources(),"guide":GUIDE})
    }

    pub(crate) async fn draft_default_model_samples(
        &self,
        example: Option<crate::cursor::model_request::RequestExample>,
    ) -> Result<serde_json::Value> {
        let source = self.draft_source()?;
        let mut samples = crate::cursor::services::default_model::diagnostic_samples();
        let driver = self.draft_driver()?;
        if let Some(example) = example {
            samples.retain(|row| row["method"] == example.method);
            if example.payload.len() > 64 * 1024 || samples.is_empty() {
                return Err(Error::Config("Expected a supported default-model RPC and a protobuf payload of at most 64 KiB".into()));
            }
            let schema = self
                .run_draft_driver("default-model-request-fields", None, &source, &driver)
                .await?;
            let fields: crate::cursor::model_request::RequestFields =
                serde_json::from_value(schema)?;
            for row in &mut samples {
                let path = row["request"]["path"]
                    .as_str()
                    .expect("diagnostic RPC path");
                row["request"] = serde_json::to_value(fields.project(
                    &example.method,
                    path,
                    &example.payload,
                )?)?;
            }
        }
        let samples = serde_json::to_vec(&samples)?;
        let result = self
            .run_draft_driver("default-model-samples", Some(&samples), &source, &driver)
            .await?;
        validate_default_samples(&result)?;
        Ok(result)
    }

    /// The entry module defines the default encoder itself. Its optional
    /// catalog merge may instead come from a re-exported workspace module.
    pub(crate) fn uses_custom_model_rpc(&self, method: ModelRpc) -> bool {
        self.snapshot().is_some_and(|s| {
            matches!(
                method,
                ModelRpc::AvailableModels | ModelRpc::GetUsableModels
            ) || s
                .sources
                .get("cursor-adapter.mjs")
                .is_some_and(|entry| entry != DEFAULT_SOURCE)
        })
    }

    pub(crate) async fn run_model_rpc(
        &self,
        active: Option<&ModelAdapter>,
        operation: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value> {
        if let Some(active) = active {
            return active
                .event(serde_json::json!({
                    "type":"modelAdapter", "operation":operation, "payload":payload
                }))
                .await;
        }
        // Offline diagnostics can call these RPCs without a running takeover.
        self.run(operation, Some(&serde_json::to_vec(&payload)?))
            .await
    }

    pub(crate) async fn default_model_request(
        &self,
        active: Option<&ModelAdapter>,
        method: &str,
        path: &str,
        payload: &[u8],
    ) -> Result<crate::cursor::model_request::ModelRequest> {
        if payload.is_empty() {
            return Ok(crate::cursor::model_request::ModelRequest {
                path: path.to_owned(),
                payload: Vec::new(),
                fields: Default::default(),
            });
        }
        let schema = self
            .run_model_rpc(
                active,
                "default-model-request-fields",
                serde_json::Value::Null,
            )
            .await?;
        let fields: crate::cursor::model_request::RequestFields = serde_json::from_value(schema)?;
        fields.project(method, path, payload)
    }
    pub(crate) async fn update_metadata(&self, metadata: &[u8]) -> Result<serde_json::Value> {
        self.run("update-metadata", Some(metadata)).await
    }

    fn adapter_dir(&self) -> PathBuf {
        self.service_directory().join("workspace")
    }
    pub(in crate::local_app) fn draft_driver(
        &self,
    ) -> Result<std::sync::Arc<super::driver::Driver>> {
        super::driver::Driver::draft(&self.adapter_dir())
    }
    fn draft_source(&self) -> Result<Sources> {
        super::super::cursor_service::read_sources(&self.adapter_dir(), "cursor-adapter.mjs")
    }
    pub(crate) async fn draft_update_metadata(
        &self,
        metadata: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let source = self.draft_source()?;
        self.run_draft(
            "update-metadata",
            Some(&serde_json::to_vec(metadata)?),
            &source,
        )
        .await
    }
}

#[cfg(test)]
#[tokio::test]
async fn registered_model_alias_changes_without_rebuilding_http_router() -> Result<()> {
    use crate::{
        api::cursor,
        cursor::services::CursorServices,
        network::NetworkClients,
        plugin::{PluginRegistry, PluginRuntime},
        provider::ProviderRouter,
        store::Store,
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use std::{sync::Arc, time::Duration};
    use tower::ServiceExt;

    let root = tempfile::tempdir()?;
    let dir = root.path();
    let store = Store::connect(&format!("sqlite://{}", dir.join("test.db").display())).await?;
    let clients = NetworkClients::new(store.clone());
    let plugins = PluginRegistry::in_directory(
        clients.clone(),
        PluginRuntime::in_directory(dir.join("runtime"))?,
        "test".into(),
        dir.join("plugins"),
    )?;
    let provider = Arc::new(ProviderRouter::new(
        store.clone(),
        plugins,
        clients.clone(),
        Duration::from_secs(1),
        Duration::from_secs(1),
    ));
    let native = NativeAgent::in_directory(dir.join("app"), dir.into());
    let router = cursor::router(
        CursorServices::new(store, provider, None).with_native(native.clone()),
        clients,
    )?;
    let alias = "/editor.v2beta.ModelIndex/ChooseDefault";
    let families = "/editor.v3.ModelIndex/ListFamilies";
    let query = || {
        router.clone().oneshot(
            Request::post(alias)
                .header("x-cursor-byok-default-only", "1")
                // Unmatched requests are forwarded. This invalid upstream is rejected
                // before any network connection, so the test stays fully offline.
                .header(cursor::proxy::UPSTREAM_URL_HEADER, "http://example.invalid")
                .body(Body::empty())
                .unwrap(),
        )
    };
    assert_eq!(query().await.unwrap().status(), StatusCode::BAD_REQUEST);
    let saved = native.service_directory();
    std::fs::create_dir_all(&saved)?;
    let file = saved.join("selected.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&serde_json::json!({
            "sources":builtin_sources(),
            "plan":{"version":2,"binding":"native","hostResources":["managedInstallation"]},
            "native_aliases":{(alias):"GetDefaultModel", (families):"ModelQuery"}
        }))?,
    )?;
    native.reload_adapter()?;
    assert_eq!(query().await.unwrap().status(), StatusCode::OK);
    // A package-defined query always needs the running takeover, even when
    // the desktop has a saved snapshot and accepts local default diagnostics.
    let closed = router
        .clone()
        .oneshot(
            Request::post(families)
                .header(cursor::proxy::UPSTREAM_URL_HEADER, "http://example.invalid")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(closed.status(), StatusCode::SERVICE_UNAVAILABLE);
    std::fs::remove_file(file)?;
    native.reload_adapter()?;
    assert_eq!(query().await.unwrap().status(), StatusCode::BAD_REQUEST);
    Ok(())
}
