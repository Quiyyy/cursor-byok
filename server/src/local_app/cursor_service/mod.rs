//! Process lifecycle and the narrow host operations exposed to a selected integration service.
mod activation;
mod installation;
mod process;
mod profile;
mod traffic;
mod update;
use super::native_agent::driver::{Driver, ReleaseRef};
use super::{CursorHarness, NativeAgent};
use crate::{Error, Result};
use parking_lot::{Mutex, RwLock};
use process::{Process, Sources};
pub(super) use profile::atomic as atomic_file;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

const ENTRY: &str = "service.mjs";
const MANIFEST: &str = "byok-package.json";
const DEFAULT_MANIFEST: &str = include_str!("../../../cursor-service/byok-package.json");
const BUILTIN: &str = include_str!("../../../cursor-service/service.mjs");
const GUIDE: &str = include_str!("../../../cursor-service/AGENTS.md");
const CLI: &str = include_str!("../../../cursor-service/byok.cjs");
const WORKSPACE_BASE: &str = ".byok-workspace-defaults.json";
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
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    version: u32,
    pub binding: Binding,
    #[serde(
        default,
        rename = "hostResources",
        skip_serializing_if = "Option::is_none"
    )]
    host_resources: Option<Vec<HostResource>>,
    #[serde(
        default,
        rename = "nativeAdapter",
        skip_serializing_if = "std::ops::Not::not"
    )]
    native_adapter: bool,
}
impl Plan {
    fn validated(self) -> Result<Self> {
        if !matches!(
            (self.version, self.host_resources.as_deref()),
            (1, None) | (2, Some([] | [HostResource::ManagedInstallation]))
        ) {
            return Err(Error::Config("Unsupported Cursor service protocol".into()));
        }
        Ok(self)
    }
    fn needs_installation(&self) -> bool {
        self.host_resources
            .as_ref()
            .is_none_or(|r| r.contains(&HostResource::ManagedInstallation))
    }
    fn authorized(self, sources: &Sources) -> Result<Self> {
        let plan = self.validated()?;
        let allowed = match sources.get(MANIFEST) {
            Some(raw) => serde_json::from_str::<Plan>(raw)?
                .validated()?
                .needs_installation(),
            None => plan.version == 1,
        };
        if plan.needs_installation() && !allowed {
            return Err(Error::Config(
                "Package requested managedInstallation outside its resource declaration".into(),
            ));
        }
        Ok(plan)
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Selection {
    sources: Sources,
    plan: Plan,
    #[serde(default)]
    native_aliases: Option<crate::cursor::model_rpc::ModelRpcAliases>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    driver: Option<ReleaseRef>,
}
/// Only a verified native service package can supply the next process's metadata adapter.
pub(super) enum SelectedAdapter {
    Inherit,
    PackageOnly,
    Managed(
        Sources,
        crate::cursor::model_rpc::ModelRpcAliases,
        Option<ReleaseRef>,
    ),
}
pub(super) fn native_source(dir: &std::path::Path) -> Result<SelectedAdapter> {
    let Some(raw) = profile::read(&dir.join("selected.json"))? else {
        return Ok(SelectedAdapter::Inherit);
    };
    if legacy_mcp_selection(&raw)? {
        return Ok(SelectedAdapter::Inherit);
    }
    let selected: Selection = serde_json::from_str(&raw)?;
    selected.plan.clone().validated()?;
    Ok(selected.into_adapter())
}
impl Selection {
    fn into_adapter(self) -> SelectedAdapter {
        if !self.plan.needs_installation() {
            return SelectedAdapter::PackageOnly;
        }
        match self.native_aliases {
            Some(aliases) => SelectedAdapter::Managed(self.sources, aliases, self.driver),
            None => SelectedAdapter::Inherit,
        }
    }
    fn is_default(&self) -> bool {
        self.driver.is_none() && self.sources == default_sources()
    }
}
fn legacy_mcp_selection(raw: &str) -> Result<bool> {
    Ok(serde_json::from_str::<Value>(raw)?["plan"]["binding"] == "mcp")
}

fn builtin() -> Selection {
    Selection {
        driver: None,
        sources: Sources::from([
            (ENTRY.into(), BUILTIN.into()),
            (MANIFEST.into(), DEFAULT_MANIFEST.into()),
        ]),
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

fn workspace_files(mut sources: Sources) -> Sources {
    sources.insert("AGENTS.md".into(), GUIDE.into());
    sources.insert("byok.cjs".into(), CLI.into());
    sources
}

fn with_driver(mut files: Sources, driver: &Driver) -> Sources {
    files.extend(
        driver
            .sources()
            .iter()
            .map(|(name, text)| (format!("driver/{name}"), text.clone())),
    );
    files
}
fn default_workspace() -> Sources {
    with_driver(workspace_files(default_sources()), &Driver::bundled())
}

fn managed_workspace_file(name: &str) -> bool {
    module_name(name)
        || matches!(name, "AGENTS.md" | "NATIVE.md" | "byok.cjs")
        || name
            .strip_prefix("driver/")
            .is_some_and(Driver::source_name)
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn workspace_stamps(directory: &std::path::Path) -> Result<Option<Sources>> {
    if !fs::symlink_metadata(directory)?.is_dir() {
        return Ok(None);
    }
    let mut files = Sources::new();
    for item in fs::read_dir(directory)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name == "driver" && item.file_type()?.is_dir() {
            for child in fs::read_dir(item.path())? {
                let child = child?;
                let name = child.file_name().to_string_lossy().into_owned();
                if !child.file_type()?.is_file() || !Driver::source_name(&name) {
                    return Ok(None);
                }
                files.insert(format!("driver/{name}"), digest(&fs::read(child.path())?));
            }
            continue;
        }
        if !item.file_type()?.is_file()
            || (!managed_workspace_file(&name) && name != WORKSPACE_BASE)
        {
            return Ok(None);
        }
        if name != WORKSPACE_BASE {
            files.insert(name, digest(&fs::read(item.path())?));
        }
    }
    Ok(Some(files))
}

fn default_stamps(files: &Sources) -> Sources {
    files
        .iter()
        .map(|(n, s)| (n.clone(), digest(s.as_bytes())))
        .collect()
}

struct Running {
    process: Process,
    selection: Selection,
    cancel: CancellationToken,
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
        let report = if version == 2 {
            let result = self
                .event(json!({"type":"check","version":version,"dryRun":true}))
                .await?;
            ack(&result)?;
            result.get("report").cloned().unwrap_or(Value::Null)
        } else {
            Value::Null
        };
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
        self.root.join("selected.json")
    }
    fn selected(&self) -> Result<Selection> {
        match profile::read(&self.selection_file())? {
            Some(s) if !legacy_mcp_selection(&s)? => Ok(serde_json::from_str(&s)?),
            Some(_) => Ok(builtin()),
            None => Ok(builtin()),
        }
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
        Ok(self.selected()?.plan.validated()?.needs_installation())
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
        let next = self.selected()?.plan.validated()?;
        Ok(next.needs_installation()
            && self
                .active
                .read()
                .as_ref()
                .is_none_or(|r| r.selection.plan.needs_installation()))
    }
    pub(super) async fn retire_previous_registration(
        &self,
        store: &crate::store::Store,
    ) -> Result<()> {
        let legacy = profile::read(&self.selection_file())?
            .as_deref()
            .map(legacy_mcp_selection)
            .transpose()?
            .unwrap_or(false);
        if legacy || profile::pending(&self.root) {
            store.set_cursor_takeover_enabled(false).await?;
            if profile::pending(&self.root) {
                profile::restore(&self.root, &profile::user_config()?)?;
            }
            if legacy {
                fs::rename(
                    self.selection_file(),
                    self.root
                        .join(format!("retired-mcp-{}.json", uuid::Uuid::new_v4())),
                )?;
            }
        }
        Ok(())
    }
    fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
    fn pending_workspace(&self) -> PathBuf {
        self.root.join("workspace-before-update")
    }
    // A crash before publication leaves the complete old workspace here. A crash
    // after publication leaves the complete new workspace in its normal location.
    fn recover_workspace(&self) -> Result<()> {
        let pending = self.pending_workspace();
        if pending.is_dir() {
            let destination = if self.workspace().exists() {
                self.root
                    .join(format!("previous-workspace-{}", uuid::Uuid::new_v4()))
            } else {
                self.workspace()
            };
            fs::rename(pending, destination)?;
        }
        Ok(())
    }
    fn stage_workspace(
        &self,
        files: &Sources,
        baseline: Option<&Sources>,
    ) -> Result<tempfile::TempDir> {
        let staged = tempfile::tempdir_in(&self.root)?;
        for (name, contents) in files {
            if !managed_workspace_file(name) {
                return Err(Error::Config("Invalid service source filename".into()));
            }
            if name.starts_with("driver/") {
                fs::create_dir_all(staged.path().join("driver"))?;
            }
            fs::write(staged.path().join(name), contents)?;
        }
        if let Some(baseline) = baseline {
            fs::write(
                staged.path().join(WORKSPACE_BASE),
                serde_json::to_vec(baseline)?,
            )?;
        }
        Ok(staged)
    }
    fn refresh_default_workspace(&self, defaults: &Sources) -> Result<()> {
        let path = self.workspace();
        let marker = path.join(WORKSPACE_BASE);
        let next = default_stamps(defaults);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Ok(());
        }
        let prior = profile::read(&marker)?.and_then(|s| serde_json::from_str::<Sources>(&s).ok());
        if prior.as_ref() == Some(&next) {
            return Ok(());
        }
        let Some(actual) = workspace_stamps(&path)? else {
            return Ok(());
        };
        if actual == next {
            // Adopt a pre-feature workspace only if it matches the entire package.
            return profile::atomic(&marker, &serde_json::to_vec(&next)?);
        }
        if prior.as_ref() != Some(&actual) {
            return Ok(());
        }
        let staged = self.stage_workspace(defaults, Some(&next))?;
        fs::rename(&path, self.pending_workspace())?;
        self.publish_workspace(staged.path(), &actual)
    }
    fn publish_workspace(&self, staged: &std::path::Path, expected: &Sources) -> Result<()> {
        let publish = (|| -> Result<()> {
            // An editor could save after the initial comparison, or create an
            // unrelated file. Check the actual directory now held by the host.
            if self.workspace().exists()
                || workspace_stamps(&self.pending_workspace())?.as_ref() != Some(expected)
            {
                return Err(Error::Busy(
                    "The service workspace was edited during refresh".into(),
                ));
            }
            fs::rename(staged, self.workspace())?;
            Ok(())
        })();
        // An already-open editor can still write its original file handle. Keep
        // the entire old directory on success; if publication failed, restore it.
        self.recover_workspace()?;
        publish
    }
    fn materialize(&self, native: &NativeAgent) -> Result<PathBuf> {
        self.materialize_draft(native, false)
    }
    fn materialize_draft(&self, native: &NativeAgent, restoring_default: bool) -> Result<PathBuf> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        let path = self.workspace();
        let defaults = default_workspace();
        if path.is_dir() {
            self.refresh_default_workspace(&defaults)?;
            // Keep the local command and guide current even when the user's
            // model or driver sources have diverged from the shipped version.
            self.sync_files(false)?;
            if !path.join("driver").exists() && self.selected()?.plan.needs_installation() {
                // Existing drafts predate the editable driver directory.
                let selected = self.selected()?;
                let driver = match selected.driver {
                    Some(id) => Driver::cached(native.driver_data(), &id.sha256)?,
                    None => Driver::bundled(),
                };
                driver.export_to(&path)?;
            }
            return Ok(path);
        }
        fs::create_dir_all(&self.root)?;
        let selected = self.selected()?;
        let mut sources = selected.sources;
        if selected.plan.needs_installation() && !sources.contains_key("cursor-adapter.mjs") {
            for (name, source) in native.service_draft_seed()? {
                sources.entry(name).or_insert(source);
            }
        }
        let mut files = workspace_files(sources);
        if selected.plan.needs_installation() {
            let driver = match selected.driver {
                Some(id) => match Driver::cached(native.driver_data(), &id.sha256) {
                    Ok(saved) => saved,
                    Err(error) if restoring_default => {
                        tracing::warn!(%error, "preserving source while resetting an unavailable local driver");
                        Driver::bundled()
                    }
                    Err(error) => return Err(error),
                },
                None => Driver::bundled(),
            };
            files = with_driver(files, &driver);
        }
        let baseline = default_stamps(&defaults);
        let staged = self.stage_workspace(&files, Some(&baseline))?;
        if let Err(e) = fs::rename(staged.path(), &path) {
            if !path.is_dir() {
                return Err(e.into());
            }
        }
        Ok(path)
    }
    // A three-way, file-level update. Do not claim a conflicting edit as
    // synchronized until it matches the new reference.
    fn sync_workspace(&self) -> Result<Value> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        self.sync_files(true)
    }
    fn sync_files(&self, include_sources: bool) -> Result<Value> {
        let path = self.workspace();
        let marker = path.join(WORKSPACE_BASE);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(Error::Config(
                "Expected a service workspace directory".into(),
            ));
        }
        if let Ok(meta) = fs::symlink_metadata(path.join("driver")) {
            if !meta.is_dir() {
                return Err(Error::Config("Expected a driver directory".into()));
            }
        }
        let mut prior = profile::read(&marker)?
            .and_then(|s| serde_json::from_str::<Sources>(&s).ok())
            .unwrap_or_default();
        let mut updated = vec![];
        let mut conflicts = vec![];
        // Retire only a known, untouched copy. Keep a user-authored guide.
        let old = path.join("NATIVE.md");
        if let Some(stamp) = prior.remove("NATIVE.md") {
            if fs::symlink_metadata(&old).is_ok_and(|v| v.is_file())
                && digest(&fs::read(&old)?) == stamp
            {
                fs::rename(
                    &old,
                    self.root
                        .join(format!("previous-native-guide-{}.md", uuid::Uuid::new_v4())),
                )?;
            }
        }
        for (name, text) in default_workspace() {
            if !include_sources && name != "AGENTS.md" && name != "byok.cjs" {
                continue;
            }
            let target = path.join(&name);
            let next = digest(text.as_bytes());
            let previous = prior.get(&name);
            if previous == Some(&next) {
                continue;
            }
            let actual = match fs::symlink_metadata(&target) {
                Ok(meta) if meta.is_file() => Some(digest(&fs::read(&target)?)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Ok(_) => {
                    conflicts.push(name);
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if actual.as_ref() != Some(&next) {
                if actual.as_ref() != previous {
                    conflicts.push(name);
                    continue;
                }
                profile::atomic(&target, text.as_bytes())?;
                updated.push(name.clone());
            }
            prior.insert(name, next);
        }
        let stamps = serde_json::to_vec(&prior)?;
        if fs::read(&marker).ok().as_ref() != Some(&stamps) {
            profile::atomic(&marker, &stamps)?;
        }
        Ok(json!({"updated":updated,"conflicts":conflicts}))
    }
    fn draft(&self) -> Result<Sources> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        self.refresh_default_workspace(&default_workspace())?;
        let mut sources = Sources::new();
        for file in fs::read_dir(self.workspace())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if file.file_type()?.is_file() && module_name(&name) {
                sources.insert(name, fs::read_to_string(file.path())?);
            }
        }
        if !sources.contains_key(ENTRY) {
            return Err(Error::Config(
                "Missing service.mjs in the service workspace".into(),
            ));
        }
        Ok(sources)
    }
    fn restore_default(&self, native: &NativeAgent) -> Result<()> {
        // If this profile has only a saved selection, expose its source before
        // deselecting it. Keeping an existing workspace takes precedence.
        if (self.selection_file().is_file() || native.has_standalone_adapter())
            && !self.workspace().is_dir()
        {
            self.materialize_draft(native, true)?;
        }
        native.retire_standalone_adapter()?;
        match fs::remove_file(self.selection_file()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    fn save_verified(&self, native: &NativeAgent, choice: Selection) -> Result<()> {
        if choice.is_default() {
            return self.restore_default(native);
        }
        profile::atomic(&self.selection_file(), &serde_json::to_vec(&choice)?)
    }
    fn customized(&self, native: &NativeAgent) -> Result<bool> {
        if let Some(raw) = profile::read(&self.selection_file())? {
            if !legacy_mcp_selection(&raw)? {
                return Ok(true);
            }
        }
        Ok(native.has_standalone_adapter())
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
        let sources = selection.runtime_sources(native);
        let app = native.app_path();
        let (process, plan) = Process::open(
            &self.root,
            app,
            &NativeAgent::node_executable(app),
            &sources,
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
fn module_name(s: &str) -> bool {
    s == MANIFEST
        || s.ends_with(".mjs")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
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
            profile::atomic(&endpoint, address.port().to_string().as_bytes())?;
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
        let customized = service.customized(&self.inner.native)?;
        let selected = service.selected()?;
        let pending_activation = service.pending_activation(&selected);
        let managed_driver = selected.plan.needs_installation().then(|| {
            selected
                .driver
                .unwrap_or_else(|| Driver::bundled().identity())
        });
        Ok(json!({
            "customized":customized, "local":customized, "pendingActivation":pending_activation,
            "managedDriver":managed_driver, "workspace":service.workspace(),
            "hasWorkspace":service.workspace().join(ENTRY).is_file(),
            "binding":"native", "pid":service.pid(), "activation": *service.activation.read(),
            "recoveryPending":profile::pending(&service.root) || (!service.running() && self.inner.native.has_restore_record()?)
        }))
    }
    /// Applying persists the next selection. A healthy live process continues
    /// with the source and resource plan with which it was launched.
    async fn ensure_selection_can_be_saved(&self, plan: &Plan) -> Result<()> {
        let service = self.service();
        if self.inner.update.pending() || profile::pending(&service.root) {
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
        if action != "check" && !service.running() {
            service
                .retire_previous_registration(&self.inner.store)
                .await?;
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
        if !service.workspace().is_dir() && native.has_legacy_adapter_draft() {
            service.materialize(native)?;
        }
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
                || profile::pending(&service.root)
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
        if let Some(d) = &driver {
            d.retain(native.driver_data())?;
        }
        let choice = Selection {
            driver: driver.as_ref().and_then(|d| d.selection_id()),
            sources,
            plan,
            native_aliases: aliases,
        };
        if activate {
            self.queue_activation(choice);
        } else {
            service.save_verified(native, choice)?;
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
mod native_only_tests {
    use super::*;
    #[test]
    fn reopening_an_edited_workspace_refreshes_only_host_tools_and_unchanged_guides() {
        let temp = tempfile::tempdir().unwrap();
        let native = NativeAgent::in_directory(temp.path().join("app"), temp.path().join("data"));
        let host = ServiceHost::new(native.service_directory());
        let mut old = default_workspace();
        old.remove("byok.cjs");
        old.insert("AGENTS.md".into(), "old manual".into());
        old.insert("NATIVE.md".into(), "old reference".into());
        old.insert("service.mjs".into(), "earlier source".into());
        let path = host.materialize(&native).unwrap();
        for (name, text) in &old {
            fs::write(path.join(name), text).unwrap();
        }
        fs::remove_file(path.join("byok.cjs")).unwrap();
        fs::write(
            path.join(WORKSPACE_BASE),
            serde_json::to_vec(&default_stamps(&old)).unwrap(),
        )
        .unwrap();
        fs::write(path.join("driver/patch.mjs"), "user edits").unwrap();
        host.materialize(&native).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("driver/patch.mjs")).unwrap(),
            "user edits"
        );
        assert_eq!(
            fs::read_to_string(path.join("service.mjs")).unwrap(),
            "earlier source"
        );
        assert_eq!(fs::read_to_string(path.join("byok.cjs")).unwrap(), CLI);
        assert_eq!(fs::read_to_string(path.join("AGENTS.md")).unwrap(), GUIDE);
        assert!(!path.join("NATIVE.md").exists());
        fs::write(path.join("NATIVE.md"), "local notes").unwrap();
        host.materialize(&native).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("NATIVE.md")).unwrap(),
            "local notes"
        );
    }
    #[test]
    fn defaults_sync_updates_the_driver_without_overwriting_local_edits() {
        let temp = tempfile::tempdir().unwrap();
        let native = NativeAgent::in_directory(temp.path().join("app"), temp.path().join("data"));
        let service = ServiceHost::new(native.service_directory());
        let dir = service.materialize(&native).unwrap();
        let mut old = default_workspace();
        for name in ["driver/patch.mjs", "driver/route.cjs"] {
            old.insert(name.into(), "old".into());
            fs::write(dir.join(name), "old").unwrap();
        }
        fs::write(
            dir.join(WORKSPACE_BASE),
            serde_json::to_vec(&default_stamps(&old)).unwrap(),
        )
        .unwrap();
        fs::write(dir.join("driver/route.cjs"), "local").unwrap();
        let changes = service.sync_workspace().unwrap();
        assert_eq!(
            changes,
            json!({"updated":["driver/patch.mjs"],"conflicts":["driver/route.cjs"]})
        );
        assert_eq!(
            fs::read_to_string(dir.join("driver/patch.mjs")).unwrap(),
            default_workspace()["driver/patch.mjs"]
        );
        assert_eq!(
            fs::read_to_string(dir.join("driver/route.cjs")).unwrap(),
            "local"
        );
        assert!(!service.selection_file().exists());
    }
    #[tokio::test]
    async fn managed_check_requires_the_actual_model_selection_contract() {
        let temp = tempfile::tempdir().unwrap();
        let service = ServiceHost::new(temp.path().join("service"));
        let mut draft = default_sources();
        let renamed = draft[ENTRY].replace("=== 'select'", "=== 'choose'");
        draft.insert(ENTRY.into(), renamed);
        let error = service
            .preflight_package(temp.path(), &draft)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("Unsupported model negotiation"),
            "{error}"
        );
        assert!(!service.running());
    }
    #[test]
    fn resources_are_explicit_and_legacy_keeps_its_existing_prerequisites() {
        let plan = |v| {
            serde_json::from_value::<Plan>(v)
                .map_err(Error::from)
                .and_then(Plan::validated)
        };
        assert!(plan(json!({"version":1,"binding":"native"}))
            .unwrap()
            .needs_installation());
        assert!(
            !plan(json!({"version":2,"binding":"native","hostResources":[]}))
                .unwrap()
                .needs_installation()
        );
        assert!(plan(json!({"version":2,"binding":"native"})).is_err());
        assert!(plan(json!({"version":1,"binding":"native","hostResources":[]})).is_err());
        assert!(plan(json!({"version":2,"binding":"native","hostResources":["command"]})).is_err());
    }
    #[test]
    fn a_pre_service_adapter_draft_is_adopted_at_the_shared_workspace_path() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("native");
        let native = NativeAgent::in_directory(temp.path().join("app"), data.clone());
        let service = ServiceHost::new(native.service_directory());
        let old = data.join("adapter-workspace");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("cursor-adapter.mjs"), "// existing user edit").unwrap();
        fs::write(old.join("extra.mjs"), "// helper").unwrap();
        assert_eq!(
            native.adapter_status().unwrap().workspace,
            service.workspace()
        );
        let dir = service.materialize(&native).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("cursor-adapter.mjs")).unwrap(),
            "// existing user edit"
        );
        assert_eq!(
            fs::read_to_string(dir.join("extra.mjs")).unwrap(),
            "// helper"
        );
        assert!(dir.join("service.mjs").is_file());
        assert!(native.adapter_status().unwrap().has_working_copy);
        fs::write(old.join("cursor-adapter.mjs"), "// stale directory").unwrap();
        assert_eq!(
            service.draft().unwrap()["cursor-adapter.mjs"],
            "// existing user edit"
        );
        assert!(!data.join("cursor-adapter.active.json").exists());
    }

    #[test]
    fn resource_free_package_has_no_implicit_managed_adapter_or_extra_sources() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("native");
        let native = NativeAgent::in_directory(temp.path().join("absent"), data.clone());
        let host = ServiceHost::new(native.service_directory());
        let sources = Sources::from([(ENTRY.into(), "export function dispatch() {}".into())]);
        host.save_verified(
            &native,
            Selection {
                sources: sources.clone(),
                driver: None,
                native_aliases: None,
                plan: serde_json::from_value(
                    json!({"version":2,"binding":"native","hostResources":[]}),
                )
                .unwrap(),
            },
        )
        .unwrap();
        fs::write(
            data.join("cursor-adapter.active.json"),
            r#"{"cursor-adapter.mjs":"previous source"}"#,
        )
        .unwrap();
        assert!(matches!(
            native_source(&host.root).unwrap(),
            SelectedAdapter::PackageOnly
        ));
        let dir = host.materialize(&native).unwrap();
        assert!(!dir.join("cursor-adapter.mjs").exists());
        assert_eq!(host.draft().unwrap(), sources);
        assert!(!host.needs_installation().unwrap());
    }
    #[test]
    fn package_cannot_expand_declared_resources_after_reading_the_installation() {
        let managed = builtin().plan;
        let free = serde_json::from_value::<Plan>(
            json!({"version":2,"binding":"native","hostResources":[]}),
        )
        .unwrap();
        let limited = Sources::from([(MANIFEST.into(), serde_json::to_string(&free).unwrap())]);
        assert!(managed.clone().authorized(&limited).is_err());
        assert!(managed.authorized(&Sources::new()).is_err());
        assert!(free.clone().authorized(&default_sources()).is_ok());
        assert!(free.authorized(&Sources::new()).is_ok());
    }
    #[test]
    fn defaults_follow_the_app_but_edits_and_legacy_choices_survive() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("native");
        let native = NativeAgent::in_directory(temp.path().join("app"), data.clone());
        let service = ServiceHost::new(native.service_directory());
        let dir = service.materialize(&native).unwrap();
        assert_eq!(service.draft().unwrap(), default_sources());
        let local_sources = {
            fs::write(dir.join("model-picker.mjs"), "// revised model picker").unwrap();
            service.draft().unwrap()
        };
        let choice = |sources| Selection {
            driver: None,
            sources,
            plan: builtin().plan,
            native_aliases: Some(Default::default()),
        };
        service
            .save_verified(&native, choice(local_sources.clone()))
            .unwrap();
        let reopened = ServiceHost::new(native.service_directory());
        assert!(reopened.customized(&native).unwrap());
        assert!(
            matches!(native_source(&reopened.root).unwrap(), SelectedAdapter::Managed(s,..) if s==local_sources)
        );
        fs::write(dir.join("model-picker.mjs"), "// next draft").unwrap();
        // A pre-service adapter may coexist with the selected package on upgraded installs.
        let legacy = data.join("cursor-adapter.active.json");
        let old = r#"{"cursor-adapter.mjs":"// standalone selection"}"#;
        fs::write(&legacy, old).unwrap();
        reopened.restore_default(&native).unwrap();
        assert!(!reopened.customized(&native).unwrap());
        assert!(matches!(
            native_source(&reopened.root).unwrap(),
            SelectedAdapter::Inherit
        ));
        assert!(!native.adapter_status().unwrap().next_local);
        assert_eq!(
            fs::read_to_string(dir.join("model-picker.mjs")).unwrap(),
            "// next draft"
        );
        let archived = fs::read_dir(&data)
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                entry
                    .file_name()
                    .to_str()?
                    .starts_with("previous-adapter-")
                    .then(|| entry.path())
            })
            .next()
            .unwrap();
        assert_eq!(fs::read_to_string(archived).unwrap(), old);
        // Applying unchanged sources follows this and future packages instead of pinning a snapshot.
        reopened
            .save_verified(&native, choice(local_sources))
            .unwrap();
        fs::write(
            dir.join("model-picker.mjs"),
            &default_sources()["model-picker.mjs"],
        )
        .unwrap();
        reopened
            .save_verified(&native, choice(reopened.draft().unwrap()))
            .unwrap();
        assert!(!reopened.selection_file().exists());
        assert!(!reopened.customized(&native).unwrap());
    }

    #[test]
    fn only_known_pure_workspaces_follow_packaged_updates() {
        let temp = tempfile::tempdir().unwrap();
        let host = ServiceHost::new(temp.path().join("service"));
        let dir = host.workspace();
        fs::create_dir_all(&dir).unwrap();
        let previous = Sources::from([
            (ENTRY.into(), "one".into()),
            ("previous.mjs".into(), "old".into()),
        ]);
        let next = Sources::from([
            (ENTRY.into(), "two".into()),
            ("added.mjs".into(), "new".into()),
        ]);
        for (name, bytes) in &previous {
            fs::write(dir.join(name), bytes).unwrap();
        }
        // An older workspace with no baseline is not overwritten.
        host.refresh_default_workspace(&next).unwrap();
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "one");
        assert!(!dir.join(WORKSPACE_BASE).exists());
        host.refresh_default_workspace(&previous).unwrap();
        fs::write(dir.join("previous.mjs"), "user edit").unwrap();
        host.refresh_default_workspace(&next).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("previous.mjs")).unwrap(),
            "user edit"
        );
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "one");
        assert!(!dir.join("added.mjs").exists());
        // Even a single new helper module marks the workspace as customized.
        fs::write(dir.join("previous.mjs"), "old").unwrap();
        fs::write(dir.join("helper.mjs"), "custom module").unwrap();
        host.refresh_default_workspace(&next).unwrap();
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "one");
        fs::remove_file(dir.join("helper.mjs")).unwrap();
        fs::write(dir.join("notes.txt"), "user notes").unwrap();
        host.refresh_default_workspace(&next).unwrap();
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "one");
        assert_eq!(
            fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "user notes"
        );
        fs::remove_file(dir.join("notes.txt")).unwrap();
        host.refresh_default_workspace(&next).unwrap();
        assert_eq!(fs::read_to_string(dir.join("added.mjs")).unwrap(), "new");
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "two");
        assert!(!dir.join("previous.mjs").exists());
    }
    #[test]
    fn publication_preserves_late_edits_and_a_concurrently_created_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let host = ServiceHost::new(temp.path().join("service"));
        let dir = host.workspace();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(ENTRY), "initial").unwrap();
        let expected = workspace_stamps(&dir).unwrap().unwrap();
        let next = Sources::from([(ENTRY.into(), "new version".into())]);
        let staged = host
            .stage_workspace(&next, Some(&default_stamps(&next)))
            .unwrap();
        // The editor saves between the initial observation and the directory rename.
        fs::write(dir.join(ENTRY), "late edit").unwrap();
        fs::rename(&dir, host.pending_workspace()).unwrap();
        assert!(host.publish_workspace(staged.path(), &expected).is_err());
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "late edit");
        let edited = workspace_stamps(&dir).unwrap().unwrap();
        // A second editor recreates the visible directory after the host held the first one.
        fs::rename(&dir, host.pending_workspace()).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(ENTRY), "another save").unwrap();
        assert!(host.publish_workspace(staged.path(), &edited).is_err());
        assert_eq!(fs::read_to_string(dir.join(ENTRY)).unwrap(), "another save");
        let archive = fs::read_dir(&host.root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("previous-workspace-")
            })
            .unwrap();
        assert_eq!(
            fs::read_to_string(archive.join(ENTRY)).unwrap(),
            "late edit"
        );
    }
    #[test]
    fn an_interrupted_package_refresh_can_roll_back_or_skip_to_a_later_version() {
        let temp = tempfile::tempdir().unwrap();
        let host = ServiceHost::new(temp.path().join("service"));
        fs::create_dir_all(&host.root).unwrap();
        let dir = host.workspace();
        let package = |version: &str| {
            Sources::from([
                (ENTRY.into(), version.into()),
                ("version.mjs".into(), version.into()),
            ])
        };
        let a = package("A");
        let b = package("B");
        let c = package("C");
        let stage = |files: &Sources| {
            host.stage_workspace(files, Some(&default_stamps(files)))
                .unwrap()
        };
        fs::rename(stage(&a).path(), &dir).unwrap();
        fs::rename(&dir, host.pending_workspace()).unwrap(); // interrupted before publishing B
        host.recover_workspace().unwrap();
        assert_eq!(workspace_stamps(&dir).unwrap(), Some(default_stamps(&a)));
        fs::rename(&dir, host.pending_workspace()).unwrap();
        fs::rename(stage(&b).path(), &dir).unwrap(); // interrupted after publishing B
        host.recover_workspace().unwrap();
        host.refresh_default_workspace(&a).unwrap();
        assert_eq!(workspace_stamps(&dir).unwrap(), Some(default_stamps(&a)));
        host.refresh_default_workspace(&c).unwrap();
        assert_eq!(workspace_stamps(&dir).unwrap(), Some(default_stamps(&c)));
    }

    #[test]
    fn restoring_defaults_preserves_a_legacy_selection_that_has_no_working_copy() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("native");
        let native = NativeAgent::in_directory(temp.path().join("app"), data.clone());
        let service = ServiceHost::new(native.service_directory());
        let old = r#"{"cursor-adapter.mjs":"// previous standalone source"}"#;
        profile::atomic(&data.join("cursor-adapter.active.json"), old.as_bytes()).unwrap();
        assert!(service.customized(&native).unwrap());
        assert!(!service.workspace().exists());
        service.restore_default(&native).unwrap();
        assert_eq!(
            fs::read_to_string(service.workspace().join("cursor-adapter.mjs")).unwrap(),
            "// previous standalone source"
        );
        assert!(!service.customized(&native).unwrap());
        assert!(!native.adapter_status().unwrap().next_local);
    }
    #[test]
    fn explicit_reset_preserves_source_even_if_the_driver_cache_is_lost() {
        let temp = tempfile::tempdir().unwrap();
        let native =
            NativeAgent::in_directory(temp.path().join("cursor"), temp.path().join("data"));
        let service = ServiceHost::new(native.service_directory());
        let mut choice = builtin();
        choice.sources = default_sources();
        choice
            .sources
            .insert(ENTRY.into(), "// user's saved service".into());
        choice.native_aliases = Some(Default::default());
        choice.driver = Some(ReleaseRef {
            version: semver::Version::new(1, 2, 3),
            sha256: "1".repeat(64),
        });
        service.save_verified(&native, choice).unwrap();
        assert!(service.materialize(&native).is_err());
        service.restore_default(&native).unwrap();
        assert!(!service.customized(&native).unwrap());
        assert_eq!(
            fs::read_to_string(service.workspace().join(ENTRY)).unwrap(),
            "// user's saved service"
        );
    }

    #[tokio::test]
    async fn retire_preview_without_starting_its_service_or_enabling_native() {
        let temp = tempfile::tempdir().unwrap();
        let host = ServiceHost::new(temp.path().join("service"));
        let store = crate::store::Store::connect(&format!(
            "sqlite://{}",
            temp.path().join("test.db").display()
        ))
        .await
        .unwrap();
        let old = r#"{"plan":{"version":1,"binding":"mcp"},"sources":{"service.mjs":"previous user source"}}"#;
        profile::atomic(&host.selection_file(), old.as_bytes()).unwrap();
        store.set_cursor_takeover_enabled(true).await.unwrap();
        assert!(serde_json::from_value::<Plan>(json!({"version":1,"binding":"mcp"})).is_err());
        assert!(matches!(
            native_source(&host.root).unwrap(),
            SelectedAdapter::Inherit
        ));
        host.retire_previous_registration(&store).await.unwrap();
        host.retire_previous_registration(&store).await.unwrap();
        assert!(!store.cursor_takeover_enabled().await.unwrap());
        assert!(!host.selection_file().exists());
        let files: Vec<_> = fs::read_dir(&host.root)
            .unwrap()
            .map(|v| v.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read_to_string(&files[0]).unwrap(), old);
        assert!(!host.running());
    }
}
