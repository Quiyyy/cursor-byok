//! Process lifecycle and the narrow host operations exposed to a selected integration service.
mod activation;
mod installation;
mod process;
mod traffic;
mod update;
mod workspace;
use super::native_agent::driver::{Driver, ReleaseRef};
use super::{CursorHarness, NativeAgent};
use crate::{Error, Result};
use parking_lot::{Mutex, RwLock};
use process::Process;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;
pub(super) use workspace::{atomic_file, read_sources};
use workspace::{default_workspace, read};

pub(super) type Sources = std::collections::BTreeMap<String, String>;

const ENTRY: &str = "service.mjs";
const BUILTIN: &str = include_str!("../../../cursor-service/service.mjs");
const SELECTED: &str = "selected.json";

enum Snapshot {
    Builtin,
    Native(Selection),
    RetiredGateway,
}

impl Snapshot {
    fn read(root: &std::path::Path) -> Result<Self> {
        let path = root.join(SELECTED);
        let load = || -> Result<Self> {
            let Some(raw) = read(&path)? else {
                return Ok(Self::Builtin);
            };
            let value: Value = serde_json::from_str(&raw)?;
            if value["plan"]["hostResources"] == json!([]) {
                return Ok(Self::RetiredGateway);
            }
            let mut selected: Selection = serde_json::from_value(value)?;
            if !selected.sources.contains_key(ENTRY) {
                return Err(Error::Config(format!("missing {ENTRY}")));
            }
            selected.sources.remove("byok-package.json");
            Ok(Self::Native(selected))
        };
        load().map_err(|e| Error::Config(format!("Cannot load {}: {e}", path.display())))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Selection {
    pub sources: Sources,
    pub native_aliases: crate::cursor::model_rpc::ModelRpcAliases,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<ReleaseRef>,
}

impl Selection {
    pub(super) fn load(root: &std::path::Path) -> Result<Option<Self>> {
        match Snapshot::read(root)? {
            Snapshot::Native(selection) => Ok(Some(selection)),
            Snapshot::Builtin | Snapshot::RetiredGateway => Ok(None),
        }
    }

    fn is_default(&self) -> bool {
        self.driver.is_none() && self.sources == default_sources()
    }
}

fn builtin() -> Selection {
    Selection {
        driver: None,
        sources: default_sources(),
        native_aliases: Default::default(),
    }
}
pub(super) fn default_sources() -> Sources {
    let mut sources = NativeAgent::default_service_adapter_sources();
    sources.insert(ENTRY.into(), BUILTIN.into());
    sources
}

struct Running {
    process: Process,
    selection: Selection,
    cancel: CancellationToken,
    catalog_merge: tokio::sync::OnceCell<bool>,
}
pub(super) struct ServiceHost {
    root: PathBuf,
    active: RwLock<Option<Arc<Running>>>,
    workspace_edit: Mutex<()>,
    traffic: Arc<tokio::sync::RwLock<()>>,
    activation: RwLock<Option<activation::Activation>>,
}
impl Process {
    async fn check_managed_binding(&self) -> Result<Value> {
        let id = "byok:check";
        let model = json!({
            "id":id, "modelId":"gpt-5.4", "displayName":"BYOK check",
            "contextWindowTokens":200000, "reasoningEfforts":[],
            "supportsFast":false, "serviceTiers":null
        });
        let reply = self
            .event(json!({
                "type":"exchange","message":{"method":"select","id":id}, "models":[model]
            }))
            .await?;
        crate::api::byok::validate_selection(reply, id)?;
        self.event(json!({"type":"providerCatalog","models":[{
            "id":"gpt-5.4","object":"model","api_types":["openai_responses"],"capabilities":{
                "context_length":200000, "supports_tool_use":true, "supports_streaming":true,
                "supports_vision":false, "supports_fast":false, "output_modalities":["text"]
            }
        }]}))
        .await
    }
}
impl ServiceHost {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            active: Default::default(),
            workspace_edit: Mutex::new(()),
            traffic: Default::default(),
            activation: Default::default(),
        }
    }
    fn selection_file(&self) -> PathBuf {
        self.root.join(SELECTED)
    }
    // A bad adapter must not prevent management and external API startup.
    pub(super) async fn load_on_startup(
        &self,
        store: &crate::store::Store,
    ) -> Result<Option<Selection>> {
        match Snapshot::read(&self.root) {
            Ok(Snapshot::Builtin) => return Ok(None),
            Ok(Snapshot::Native(selection)) => return Ok(Some(selection)),
            Ok(Snapshot::RetiredGateway) => {
                // Disable before archiving a selection that declined installation.
                store.set_cursor_takeover_enabled(false).await?;
                let archive = self
                    .root
                    .join(format!("retired-gateway-{}.json", uuid::Uuid::new_v4()));
                if let Err(error) = fs::rename(self.selection_file(), archive) {
                    tracing::warn!(%error, "Could not archive gateway-only selection; Cursor takeover remains disabled");
                }
            }
            Err(error) => {
                store.set_cursor_takeover_enabled(false).await?;
                tracing::warn!(%error, "Cursor takeover disabled; saved adapter left untouched");
            }
        }
        Ok(None)
    }
    fn selected(&self) -> Result<Selection> {
        Ok(self.native_snapshot()?.unwrap_or_else(builtin))
    }
    // A broken selection or pending archive may not be used or overwritten.
    fn native_snapshot(&self) -> Result<Option<Selection>> {
        match Snapshot::read(&self.root)? {
            Snapshot::Builtin => Ok(None),
            Snapshot::Native(selection) => Ok(Some(selection)),
            Snapshot::RetiredGateway => Err(Error::Busy(
                "Release selected.json and restart BYOK to archive the old gateway selection"
                    .into(),
            )),
        }
    }
    pub fn running(&self) -> bool {
        self.active
            .read()
            .as_ref()
            .is_some_and(|v| !v.process.exited.is_cancelled())
    }
    pub fn pid(&self) -> Option<u32> {
        self.active
            .read()
            .as_ref()
            .filter(|v| !v.process.exited.is_cancelled())
            .map(|v| v.process.pid)
    }
    fn pending_activation(&self, selected: &Selection) -> bool {
        self.active.read().as_ref().is_some_and(|running| {
            !running.process.exited.is_cancelled() && &running.selection != selected
        })
    }
    pub(super) fn saved_change_waiting(&self) -> Result<bool> {
        Ok(self.running() && self.pending_activation(&self.selected()?))
    }
    fn restore_default(&self, native: &NativeAgent) -> Result<()> {
        // If this profile has only a saved selection, expose its source before
        // deselecting it. Keeping an existing workspace takes precedence.
        if self.native_snapshot()?.is_some() && !self.workspace().is_dir() {
            self.materialize_draft(native, true)?;
        }
        match fs::remove_file(self.selection_file()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    fn save_verified(&self, native: &NativeAgent, choice: &Selection) -> Result<()> {
        if choice.is_default() {
            return self.restore_default(native);
        }
        self.native_snapshot()?;
        atomic_file(&self.selection_file(), &serde_json::to_vec(choice)?)
    }
    async fn preflight_package(
        &self,
        app: &std::path::Path,
        sources: &Sources,
    ) -> Result<(Value, Value)> {
        let (process, report) = Process::open(
            &self.root,
            app,
            &NativeAgent::node_executable(app),
            sources,
            true,
        )
        .await?;
        let checked = async {
            let catalog = process.check_managed_binding().await?;
            ack(&process
                .event(json!({"type":"stop","version":2,"dryRun":true}))
                .await?)?;
            Ok((report, catalog))
        }
        .await;
        process.close().await;
        checked
    }
    pub async fn start(&self, native: &NativeAgent) -> Result<()> {
        if self.running() {
            return Ok(());
        }
        self.stop().await?;
        let session = self.launch(native, self.selected()?).await?;
        *self.active.write() = Some(session);
        Ok(())
    }
    async fn launch(&self, native: &NativeAgent, selection: Selection) -> Result<Arc<Running>> {
        let app = native.app_path();
        let (process, _) = Process::open(
            &self.root,
            app,
            &NativeAgent::node_executable(app),
            &selection.sources,
            false,
        )
        .await?;
        Ok(Arc::new(Running {
            process,
            selection,
            cancel: CancellationToken::new(),
            catalog_merge: Default::default(),
        }))
    }
    pub async fn stop(&self) -> Result<()> {
        *self.activation.write() = None;
        let active = self.active.write().take();
        if let Some(running) = active {
            running.close().await
        } else {
            Ok(())
        }
    }
}
impl Running {
    async fn close(&self) -> Result<()> {
        self.cancel.cancel();
        let result = if self.process.exited.is_cancelled() {
            Ok(())
        } else {
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                self.process.event(json!({"type":"stop","version":2})),
            )
            .await
            .unwrap_or_else(|_| Err(Error::Config("Cursor service stop timed out".into())))
            .and_then(|value| ack(&value))
        };
        self.process.close().await;
        result
    }
}
fn ack(value: &Value) -> Result<()> {
    if value["ok"] != true {
        return Err(Error::Protocol(
            "Cursor service did not acknowledge the lifecycle event".into(),
        ));
    }
    Ok(())
}
#[derive(Clone)]
pub(crate) struct ModelAdapter(Arc<Running>);
impl ModelAdapter {
    pub(crate) async fn event(&self, event: Value) -> Result<Value> {
        self.0.process.event(event).await
    }
    pub(crate) async fn has_catalog_merge(&self) -> Result<bool> {
        self.0
            .catalog_merge
            .get_or_try_init(|| async {
                let supported = self
                    .event(json!({"type":"modelAdapter","operation":"has-catalog-merge"}))
                    .await?;
                Ok(supported == true)
            })
            .await
            .copied()
    }
    pub(crate) fn aliases(&self) -> &crate::cursor::model_rpc::ModelRpcAliases {
        &self.0.selection.native_aliases
    }
}
impl CursorHarness {
    pub(crate) fn model_adapter(&self) -> Option<ModelAdapter> {
        self.service().active.read().clone().map(ModelAdapter)
    }
    pub(crate) async fn model_exchange(&self, message: Value, models: Value) -> Result<Value> {
        self.model_adapter()
            .ok_or_else(|| Error::Config("Native service is not running".into()))?
            .event(json!({"type":"exchange","message":message,"models":models}))
            .await
    }
    pub(crate) async fn native_provider_catalog(&self, metadata: Value) -> Result<Value> {
        self.model_adapter()
            .ok_or_else(|| Error::Config("Native service is not running".into()))?
            .event(json!({"type":"providerCatalog","models":[metadata]}))
            .await
    }

    pub(super) fn watch_cursor_service(&self) {
        let Some(session) = self.service().active.read().clone() else {
            return;
        };
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            tokio::select! {biased; _=session.cancel.cancelled()=>return, _=session.process.exited.cancelled()=>{}}
            let Some(inner) = inner.upgrade() else { return };
            let harness = CursorHarness { inner };
            let _lock = harness.inner.lifecycle.lock().await;
            if !harness
                .service()
                .active
                .read()
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &session))
            {
                return;
            }
            if let Err(e) = harness.inner.store.set_cursor_takeover_enabled(false).await {
                tracing::warn!(%e,"Could not clear service intent");
            }
            if let Err(e) = harness.disable_inner().await {
                tracing::error!(%e,"Cursor service crash recovery requires attention");
            }
        });
    }
    pub(super) fn service(&self) -> &ServiceHost {
        self.inner
            .service
            .get_or_init(|| ServiceHost::new(self.inner.native.service_directory()))
    }
    pub fn service_workspace(&self) -> Result<PathBuf> {
        let path = self.service().materialize(&self.inner.native)?;
        self.publish_management_address()?;
        Ok(path)
    }
    pub(super) fn publish_management_address(&self) -> Result<()> {
        if let Some(address) = *self.inner.backend_addr.read() {
            let endpoint = self.service().root.join("management-port");
            atomic_file(&endpoint, address.port().to_string().as_bytes())?;
        }
        Ok(())
    }
    pub(crate) async fn service_installation(&self) -> Result<Value> {
        let app = self.inner.native.app_path().to_owned();
        tokio::task::spawn_blocking(move || installation::describe(&app))
            .await
            .map_err(|e| Error::Config(e.to_string()))
    }
    pub(crate) fn service_reference() -> std::collections::BTreeMap<String, String> {
        default_workspace()
    }
    pub(crate) fn service_status(&self) -> Result<Value> {
        let service = self.service();
        // Recovery must stay available even if the next selection is unreadable.
        let mut status = json!({
            "workspace":service.workspace(), "hasWorkspace":service.workspace().join(ENTRY).is_file(),
            "pid":service.pid(), "activation": *service.activation.read(),
            "recoveryPending":!service.running() && self.inner.native.has_restore_record()?,
            "customized":null, "managedDriver":null, "pendingActivation":false
        });
        match service.native_snapshot() {
            Ok(saved) => {
                status["customized"] = json!(saved.is_some());
                let selected = saved.unwrap_or_else(builtin);
                status["pendingActivation"] = json!(service.pending_activation(&selected));
                status["managedDriver"] = json!(selected
                    .driver
                    .unwrap_or_else(|| Driver::bundled().identity()));
            }
            Err(error) => status["selectionError"] = json!(error.to_string()),
        }
        Ok(status)
    }
    /// Applying persists the next selection. A healthy live process continues
    /// using its original source until the next start.
    async fn ensure_selection_can_be_saved(&self) -> Result<()> {
        let service = self.service();
        if self.inner.update.pending() {
            return Err(Error::Busy(
                "Complete the interrupted recovery before changing the adapter".into(),
            ));
        }
        if service.running()
            && matches!(
                self.status_with_ca(self.inner.ca.state()?)
                    .await?
                    .integration,
                super::IntegrationState::Enabled
            )
        {
            return Ok(());
        }
        if self.inner.store.cursor_takeover_enabled().await?
            || service.running()
            || self.inner.proxy.lock().await.running()
            || self.inner.native.has_restore_record()?
            || self.inner.native.is_current().await
        {
            return Err(Error::Busy(
                "Restore the previous Cursor integration before applying changes".into(),
            ));
        }
        Ok(())
    }
    pub(crate) async fn configure_service(&self, action: &str) -> Result<Value> {
        let _lock = self
            .inner
            .lifecycle
            .try_lock()
            .map_err(|_| Error::Busy("Cursor integration is busy".into()))?;
        let _update = self
            .inner
            .update
            .gate
            .try_lock()
            .map_err(|_| Error::Busy("A native Cursor update is in progress".into()))?;
        self.inner.update.ensure_accepting()?;
        let service = self.service();
        if service.switch_in_progress() && !matches!(action, "restore" | "sync") {
            return Err(Error::Busy(
                "An adapter activation is already in progress".into(),
            ));
        }
        if action == "sync" {
            return service.sync_workspace();
        }
        if action == "restore" {
            // This also works after the service source or process has failed.
            self.inner.store.set_cursor_takeover_enabled(false).await?;
            self.disable_inner().await?;
            return self.service_status();
        }
        match action {
            "check" | "apply" | "activate" => {
                let result = self.validate_and_apply(action).await;
                if action == "activate" {
                    if let Err(error) = &result {
                        service.activation_failed(error);
                    }
                }
                result
            }
            "builtin" => {
                self.ensure_selection_can_be_saved().await?;
                service.restore_default(&self.inner.native)?;
                *service.activation.write() = None;
                if !service.running() {
                    self.inner.native.reload_adapter()?;
                }
                self.service_status()
            }
            _ => Err(Error::Config("Unknown Cursor service action".into())),
        }
    }

    async fn validate_and_apply(&self, action: &str) -> Result<Value> {
        let service = self.service();
        let native = &self.inner.native;
        let save = action != "check";
        if save {
            service.native_snapshot()?;
        }
        let sources = service.draft()?;
        let (report, catalog) = service
            .preflight_package(native.app_path(), &sources)
            .await?;
        let live = service.running();
        let activate = action == "activate" && self.inner.store.cursor_takeover_enabled().await?;
        if activate {
            // A failed startup may leave takeover enabled without a live service.
            if self.inner.update.pending()
                || (!live
                    && (native.has_restore_record()?
                        || service.active.read().is_some()
                        || self.inner.proxy.lock().await.running()))
            {
                return Err(Error::Busy(
                    "Complete the interrupted recovery before activating the adapter".into(),
                ));
            }
            if !live {
                self.ensure_native_prerequisites(
                    self.inner.store.cursor_update_settings().await?.enabled,
                )?;
            }
        } else if save {
            self.ensure_selection_can_be_saved().await?;
        }
        let driver = native.draft_driver()?;
        let (aliases, checked) = native
            .verify_service_adapter(&sources, &driver, catalog)
            .await?;
        let mut result = json!({"driver":driver.identity(),"report":report,"cursor":checked});
        if !save {
            return Ok(result);
        }
        if live && !service.running() {
            return Err(Error::Busy(
                "The running adapter stopped during validation; retry after recovery".into(),
            ));
        }
        let choice = Selection {
            driver: driver.selection_id(),
            sources,
            native_aliases: aliases,
        };
        if activate {
            self.queue_activation(choice, driver);
        } else {
            driver.retain(native.driver_data())?;
            service.save_verified(native, &choice)?;
            if !live {
                native.reload_adapter()?;
            }
            service.selection_saved(action == "activate");
        }
        if action == "activate" {
            let mut status = self.service_status()?;
            status["cursor"] = result["cursor"].take();
            return Ok(status);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
