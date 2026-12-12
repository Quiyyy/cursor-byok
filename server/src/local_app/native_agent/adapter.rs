use super::NativeAgent;
use crate::local_app::cursor_service::ModelAdapter;
use crate::{
    cursor::model_rpc::{ModelRpc, ModelRpcAliases},
    Error, Result,
};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

const DEFAULT_SOURCE: &str = include_str!("../../../native-agent/adapter/cursor-adapter.mjs");
const GUIDE: &str = include_str!("../../../native-agent/adapter/AGENTS.md");
const ACTIVE: &str = "cursor-adapter.active.json";
pub(super) type Sources = BTreeMap<String, String>;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(super) struct AdapterSnapshot {
    pub sources: Sources,
    pub model_rpc_aliases: ModelRpcAliases,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<super::driver::ReleaseRef>,
}

fn module_name(name: &str) -> bool {
    name.ends_with(".mjs")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
}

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

#[derive(serde::Serialize)]
pub struct AdapterStatus {
    pub managed_by_service: bool,
    pub reference_url: &'static str,
    pub workspace: PathBuf,
    pub has_working_copy: bool,
    pub local: bool,
    pub next_local: bool,
}

pub(super) fn saved_snapshot(directory: &Path) -> Result<Option<AdapterSnapshot>> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Snapshot(AdapterSnapshot),
        Sources(Sources),
    }
    match fs::read_to_string(directory.join(ACTIVE)) {
        Ok(text) => Ok(Some(match serde_json::from_str(&text)? {
            Saved::Snapshot(snapshot) => snapshot,
            Saved::Sources(sources) => AdapterSnapshot {
                driver: None,
                sources,
                model_rpc_aliases: Default::default(),
            },
        })),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn resolved_snapshot(directory: &Path) -> Result<(Option<AdapterSnapshot>, bool)> {
    use super::super::cursor_service::SelectedAdapter;
    match super::super::cursor_service::native_source(&directory.join("service"))? {
        SelectedAdapter::Managed(sources, model_rpc_aliases, driver) => Ok((
            Some(AdapterSnapshot {
                driver,
                sources,
                model_rpc_aliases,
            }),
            true,
        )),
        SelectedAdapter::PackageOnly => Ok((None, true)),
        SelectedAdapter::Inherit => Ok((saved_snapshot(directory)?, false)),
    }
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
    pub(in crate::local_app) fn has_standalone_adapter(&self) -> bool {
        self.inner.directory.join(ACTIVE).is_file()
    }
    // An explicit return to packaged defaults must not uncover an earlier standalone
    // override. Keep that source on disk for the user, but outside the active path.
    pub(in crate::local_app) fn retire_standalone_adapter(&self) -> Result<()> {
        let old = self.inner.directory.join(ACTIVE);
        let archive = self
            .inner
            .directory
            .join(format!("previous-adapter-{}.json", uuid::Uuid::new_v4()));
        match fs::rename(old, archive) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub(in crate::local_app) fn service_adapter_sources(&self) -> Sources {
        self.snapshot()
            .map(|s| s.sources.clone())
            .unwrap_or_else(builtin_sources)
    }
    pub(in crate::local_app) fn service_draft_seed(&self) -> Result<Sources> {
        if !self.service_owned_adapter() && self.has_legacy_adapter_draft() {
            self.draft_source()
        } else {
            // A running takeover may still be using the previous snapshot.
            let (next, _) = resolved_snapshot(&self.inner.directory)?;
            Ok(next
                .map(|snapshot| snapshot.sources)
                .unwrap_or_else(builtin_sources))
        }
    }
    pub(in crate::local_app) async fn verify_service_adapter(
        &self,
        source: &Sources,
        driver: &super::driver::Driver,
        provider_catalog: serde_json::Value,
    ) -> Result<(ModelRpcAliases, serde_json::Value)> {
        let checked = self.check_sources(source, driver, provider_catalog).await?;
        let aliases = serde_json::from_value(checked["modelRpcAliases"].clone())?;
        Ok((
            aliases,
            serde_json::json!({"version":checked["version"],"commit":checked["commit"],"layouts":checked["layouts"],"capabilities":checked["capabilities"],"modelRpcAliases":checked["modelRpcAliases"]}),
        ))
    }

    pub(crate) fn model_rpc_alias(&self, path: &str) -> Option<ModelRpc> {
        self.snapshot()?.model_rpc_aliases.get(path)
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
        self.run_with_driver(mode, input, self.app_path(), Some(sources), &driver)
            .await
    }

    pub(crate) async fn inspect_adapter_structure(&self) -> Result<serde_json::Value> {
        self.run_with_source("inspect-structure", None, self.app_path(), None)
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
        let mut samples = crate::cursor::services::default_model::preflight_samples();
        let driver = self.draft_driver()?;
        if let Some(example) = example {
            if example.payload.len() > 64 * 1024
                || !samples.iter().any(|row| row["method"] == example.method)
            {
                return Err(Error::Config("Expected a supported default-model RPC and a protobuf payload of at most 64 KiB".into()));
            }
            let schema = self
                .run_with_driver(
                    "default-model-request-fields",
                    None,
                    self.app_path(),
                    Some(&source),
                    &driver,
                )
                .await?;
            let fields: crate::cursor::model_request::RequestFields =
                serde_json::from_value(schema)?;
            for row in samples
                .iter_mut()
                .filter(|row| row["method"] == example.method)
            {
                let path = row["request"]["path"].as_str().expect("preflight RPC path");
                row["request"] = serde_json::to_value(fields.project(
                    &example.method,
                    path,
                    &example.payload,
                )?)?;
            }
        }
        let samples = serde_json::to_vec(&samples)?;
        let result = self
            .run_with_driver(
                "default-model-samples",
                Some(&samples),
                self.app_path(),
                Some(&source),
                &driver,
            )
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
    fn legacy_adapter_dir(&self) -> PathBuf {
        self.inner.directory.join("adapter-workspace")
    }
    pub(in crate::local_app) fn has_legacy_adapter_draft(&self) -> bool {
        self.legacy_adapter_dir()
            .join("cursor-adapter.mjs")
            .is_file()
    }

    fn draft_source(&self) -> Result<Sources> {
        let mut sources = Sources::new();
        let workspace = self.adapter_dir();
        let directory = if workspace.is_dir() {
            workspace
        } else {
            self.legacy_adapter_dir()
        };
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_file() && module_name(&name) {
                sources.insert(name, fs::read_to_string(entry.path())?);
            }
        }
        if !sources.contains_key("cursor-adapter.mjs") {
            return Err(Error::Config(
                "Missing adapter workspace entry cursor-adapter.mjs".into(),
            ));
        }
        Ok(sources)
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

    pub fn adapter_status(&self) -> Result<AdapterStatus> {
        let (saved, owned) = resolved_snapshot(&self.inner.directory)?;
        Ok(AdapterStatus {
            managed_by_service: owned,
            reference_url: "/__byok-api__/api/harness/cursor/adapter/reference",
            has_working_copy: self.adapter_dir().join("cursor-adapter.mjs").is_file(),
            workspace: self.adapter_dir(),
            local: self.snapshot().is_some(),
            next_local: saved.is_some(),
        })
    }

    async fn check_sources(
        &self,
        source: &Sources,
        driver: &super::driver::Driver,
        provider_catalog: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let checked = self
            .run_with_driver(
                "check-adapter",
                Some(&serde_json::to_vec(
                    &serde_json::json!({"samples":crate::cursor::services::default_model::preflight_samples(),"providerCatalog":provider_catalog}),
                )?),
                self.app_path(),
                Some(source),
                driver,
            )
            .await?;
        super::super::update::DiscoveryRequest::parse(checked["updateRequest"].clone())?;
        validate_default_samples(&checked["defaultModelSamples"])?;
        serde_json::from_value::<crate::cursor::model_request::RequestFields>(
            checked["defaultModelRequestFields"].clone(),
        )?;
        Ok(checked)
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
    let snapshot = AdapterSnapshot {
        sources: builtin_sources(),
        model_rpc_aliases: serde_json::from_value(serde_json::json!({
            (alias):"GetDefaultModel", (families):"ModelQuery"
        }))?,
        driver: None,
    };
    fs::write(dir.join(ACTIVE), serde_json::to_vec(&snapshot)?)?;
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
    native.retire_standalone_adapter()?;
    native.reload_adapter()?;
    assert_eq!(query().await.unwrap().status(), StatusCode::BAD_REQUEST);
    Ok(())
}
