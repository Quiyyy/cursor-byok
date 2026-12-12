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
const MANIFEST: &str = "byok-package.json";
const DEFAULT_MANIFEST: &str = include_str!("../../../cursor-service/byok-package.json");
const BUILTIN: &str = include_str!("../../../cursor-service/service.mjs");
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Binding {
    Native,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum HostResource {
    ManagedInstallation,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Plan {
    version: u32,
    binding: Binding,
    host_resources: Vec<HostResource>,
}
impl Plan {
    fn validate(&self) -> Result<()> {
        if self.version != 2 || self.host_resources.len() > 1 {
            return Err(Error::Config("Unsupported Cursor service protocol".into()));
        }
        Ok(())
    }

    fn needs_installation(&self) -> bool {
        self.host_resources
            .contains(&HostResource::ManagedInstallation)
    }

    fn authorized(self, sources: &Sources) -> Result<Self> {
        self.validate()?;
        if self.needs_installation() {
            let declaration = sources
                .get(MANIFEST)
                .ok_or_else(|| Error::Config("Missing byok-package.json".into()))?;
            let declared: Plan = serde_json::from_str(declaration)?;
            declared.validate()?;
            if !declared.needs_installation() {
                return Err(Error::Config(
                    "Package requested managedInstallation outside its resource declaration".into(),
                ));
            }
        }
        Ok(self)
    }
}

const SELECTED: &str = "selected.json";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Selection {
    pub sources: Sources,
    plan: Plan,
    pub native_aliases: Option<crate::cursor::model_rpc::ModelRpcAliases>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<ReleaseRef>,
}

impl Selection {
    fn load(root: &std::path::Path) -> Result<Option<Self>> {
        let Some(raw) = read(&root.join(SELECTED))? else {
            return Ok(None);
        };
        let saved: Self = serde_json::from_str(&raw)?;
        saved.plan.validate()?;
        Ok(Some(saved))
    }

    pub(super) fn load_native(root: &std::path::Path) -> Result<Option<Self>> {
        Ok(Self::load(root)?.filter(Self::has_native_adapter))
    }

    pub(super) fn has_native_adapter(&self) -> bool {
        self.plan.needs_installation() && self.native_aliases.is_some()
    }

    fn is_default(&self) -> bool {
        self.driver.is_none() && self.sources == default_sources()
    }
}

fn builtin() -> Selection {
    Selection {
        driver: None,
        sources: default_sources(),
        native_aliases: None,
        plan: serde_json::from_str(DEFAULT_MANIFEST).expect("shipped service declaration"),
    }
}
fn default_sources() -> Sources {
    let mut sources = NativeAgent::default_service_adapter_sources();
    sources.insert(ENTRY.into(), BUILTIN.into());
    sources.insert(MANIFEST.into(), DEFAULT_MANIFEST.into());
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
    /// Both activation and draft checks negotiate the installed version
    /// before opening a session. A preview never becomes the active process.
    async fn begin(&self, plan: &Plan, preview: bool) -> Result<Value> {
        let version = plan.version;
        let result = self
            .event(json!({"type":"check","version":version,"dryRun":true}))
            .await?;
        ack(&result)?;
        let report = result.get("report").cloned().unwrap_or(Value::Null);
        let mut start = json!({"type":"start","version":version});
        if preview {
            start["dryRun"] = json!(true);
        }
        ack(&self.event(start).await?)?;
        Ok(report)
    }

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
        let selection: crate::api::byok::ExchangeReply = serde_json::from_value(reply)?;
        if selection.select.as_deref() != Some(id) {
            return Err(Error::Protocol(
                "Managed model selection must return the requested model id".into(),
            ));
        }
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
    fn selected(&self) -> Result<Selection> {
        Ok(Selection::load(&self.root)?.unwrap_or_else(builtin))
    }
    pub fn running(&self) -> bool {
        self.active
            .read()
            .as_ref()
            .is_some_and(|v| !v.process.exited.is_cancelled())
    }
    pub(super) fn needs_installation(&self) -> Result<bool> {
        if let Some(running) = self.active.read().as_ref() {
            return Ok(running.selection.plan.needs_installation());
        }
        Ok(self.selected()?.plan.needs_installation())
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
    pub(super) fn supports_update_management(&self) -> Result<bool> {
        let next = self.selected()?.plan;
        Ok(next.needs_installation()
            && self
                .active
                .read()
                .as_ref()
                .is_none_or(|r| r.selection.plan.needs_installation()))
    }
    fn restore_default(&self, native: &NativeAgent) -> Result<()> {
        // If this profile has only a saved selection, expose its source before
        // deselecting it. Keeping an existing workspace takes precedence.
        if self.selection_file().is_file() && !self.workspace().is_dir() {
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
        atomic_file(&self.selection_file(), &serde_json::to_vec(choice)?)
    }
    async fn preflight_package(
        &self,
        app: &std::path::Path,
        sources: &Sources,
    ) -> Result<(Plan, Value, Option<Value>)> {
        let (process, plan) =
            Process::open(&self.root, app, &NativeAgent::node_executable(app), sources).await?;
        let checked = async {
            let report = process.begin(&plan, true).await?;
            let catalog = if plan.needs_installation() {
                Some(process.check_managed_binding().await?)
            } else {
                None
            };
            ack(&process
                .event(json!({"type":"stop","version":plan.version,"dryRun":true}))
                .await?)?;
            Ok((plan, report, catalog))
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
        let (process, plan) = Process::open(
            &self.root,
            app,
            &NativeAgent::node_executable(app),
            &selection.sources,
        )
        .await?;
        if plan != selection.plan {
            process.close().await;
            return Err(Error::Config(
                "Service plan changed since validation".into(),
            ));
        }
        if let Err(error) = process.begin(&plan, false).await {
            process.close().await;
            return Err(error);
        }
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
                self.process
                    .event(json!({"type":"stop","version":self.selection.plan.version})),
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
    pub(crate) fn aliases(&self) -> Option<&crate::cursor::model_rpc::ModelRpcAliases> {
        self.0.selection.native_aliases.as_ref()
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
        let saved = Selection::load(&service.root)?;
        let customized = saved.is_some();
        let selected = saved.unwrap_or_else(builtin);
        let pending_activation = service.pending_activation(&selected);
        let managed_driver = selected.plan.needs_installation().then(|| {
            selected
                .driver
                .unwrap_or_else(|| Driver::bundled().identity())
        });
        Ok(json!({
            "customized":customized, "pendingActivation":pending_activation,
            "managedDriver":managed_driver, "workspace":service.workspace(),
            "hasWorkspace":service.workspace().join(ENTRY).is_file(),
            "binding":"native", "pid":service.pid(), "activation": *service.activation.read(),
            "recoveryPending":(!service.running() && self.inner.native.has_restore_record()?)
        }))
    }
    /// Applying persists the next selection. A healthy live process continues
    /// with the source and resource plan with which it was launched.
    async fn ensure_selection_can_be_saved(&self, plan: &Plan) -> Result<()> {
        let service = self.service();
        if self.inner.update.pending() {
            return Err(Error::Busy(
                "Complete the interrupted recovery before changing the adapter".into(),
            ));
        }
        if service.running()
            && matches!(
                self.status_for_package().await?.integration,
                super::IntegrationState::Enabled
            )
        {
            if plan.needs_installation() && !service.needs_installation()? {
                return Err(Error::Busy(
                    "Stop Cursor takeover before adding managed installation access".into(),
                ));
            }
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
                self.ensure_selection_can_be_saved(&builtin().plan).await?;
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
        let sources = service.draft()?;
        let (plan, report, catalog) = service
            .preflight_package(native.app_path(), &sources)
            .await?;
        let save = action != "check";
        let live = service.running();
        let activate = action == "activate" && self.inner.store.cursor_takeover_enabled().await?;
        if activate {
            // A broken old adapter may leave the original takeover intent on.
            // A repair may replace it within its existing resource declaration.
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
            if plan.needs_installation() != service.needs_installation()? {
                return Err(Error::Busy(
                    "Stop takeover before changing the package's installation access".into(),
                ));
            }
            if !live && plan.needs_installation() {
                self.ensure_native_prerequisites(
                    self.inner.store.cursor_update_settings().await?.enabled,
                )?;
            }
        } else if save {
            self.ensure_selection_can_be_saved(&plan).await?;
        }
        let (driver, aliases, checked) = if let Some(catalog) = catalog {
            let driver = native.draft_driver()?;
            let (aliases, checked) = native
                .verify_service_adapter(&sources, &driver, catalog)
                .await?;
            (Some(driver), Some(aliases), checked)
        } else {
            if save && self.inner.store.cursor_update_settings().await?.enabled {
                return Err(Error::Config("Turn off BYOK management of Cursor updates before applying a package without managedInstallation".into()));
            }
            (None, None, report.clone())
        };
        let mut result = json!({
            "version":plan.version,"binding":plan.binding,"hostResources":plan.host_resources,
            "driver":driver.as_ref().map(|d|d.identity()),"report":report,"cursor":checked
        });
        if !save {
            return Ok(result);
        }
        if live && !service.running() {
            return Err(Error::Busy(
                "The running adapter stopped during validation; retry after recovery".into(),
            ));
        }
        let choice = Selection {
            driver: driver.as_ref().and_then(|d| d.selection_id()),
            sources,
            plan,
            native_aliases: aliases,
        };
        if activate {
            self.queue_activation(choice, driver);
        } else {
            if let Some(driver) = driver {
                driver.retain(native.driver_data())?;
            }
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
