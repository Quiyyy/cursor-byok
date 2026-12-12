//! Installs native routing and new-conversation defaults; never owns Agent state or tools.
use crate::{Error, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tokio::sync::Mutex;

mod adapter;
pub(super) mod driver;
use super::cursor_service::{Selection, Sources};

use parking_lot::RwLock;
const WINDOWS_NODE_HELPER: &str = "resources/helpers/node.exe";
#[cfg(test)]
const FILES: [&str; 4] = [
    "extensions/cursor-agent-host/dist/main.js",
    "extensions/cursor-local-agent-runtime/dist/main.js",
    "out/vs/workbench/workbench.desktop.main.js",
    "product.json",
];
type Fingerprint = Vec<(PathBuf, SystemTime, u64)>;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCapabilities {
    pub default_model: bool,
    pub web_search: bool,
}
struct InstalledNative {
    driver_profile: Option<serde_json::Value>,
    check: ActiveFiles,
    observation: Option<(Fingerprint, bool)>,
    catalog: Option<CachedCatalog>,
}
// The product file is covered by its applied digest. A local installation does
// not need the release metadata required for a signed update candidate.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
struct ActiveFiles {
    files: Vec<CheckedFile>,
    capabilities: NativeCapabilities,
}
impl InstalledNative {
    async fn matches<F: std::future::Future<Output = Result<ActiveFiles>>>(
        &mut self,
        fingerprint: impl Fn() -> Result<Fingerprint>,
        recheck: impl FnOnce(&'static str) -> F,
    ) -> bool {
        let Ok(before) = fingerprint() else {
            self.observation = None;
            return false;
        };
        let mut check_layout = true;
        if let Some((previous, valid)) = &self.observation {
            if previous == &before {
                return *valid;
            }
            if *valid {
                let outside_manifest = |entry: &&(PathBuf, SystemTime, u64)| {
                    !self
                        .check
                        .files
                        .iter()
                        .any(|file| Path::new(&file.file) == entry.0)
                };
                check_layout = !previous
                    .iter()
                    .filter(outside_manifest)
                    .eq(before.iter().filter(outside_manifest));
            }
        }
        let mode = if check_layout {
            "recheck"
        } else {
            "verify-active"
        };
        let valid = match recheck(mode).await {
            Ok(found) => found == self.check,
            Err(Error::Protocol(reason)) => {
                tracing::warn!(%reason, "changed Cursor runtime is incompatible");
                false
            }
            Err(error) => {
                tracing::warn!(%error, "Cursor runtime revalidation could not complete");
                self.observation = None;
                self.catalog = None;
                return false;
            }
        };
        if !valid || check_layout {
            self.catalog = None;
        }
        // An updater can replace files while the read-only preflight is running.
        if fingerprint().ok().as_ref() != Some(&before) {
            self.observation = None;
            return false;
        }
        self.observation = Some((before, valid));
        valid
    }
}
#[derive(Clone)]
pub(crate) struct NativeCatalog {
    pub available: bytes::Bytes,
    pub usable: bytes::Bytes,
}
#[derive(serde::Deserialize)]
struct EncodedCatalog {
    available: String,
    usable: String,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct NativeCheck {
    pub version: String,
    pub commit: String,
    pub files: Vec<CheckedFile>,
    // Journals written before capability reporting contain only core preflight evidence.
    pub capabilities: Option<NativeCapabilities>,
}
impl NativeCheck {
    pub(super) fn verify_installation(&self, installed: &Self) -> Result<()> {
        if self.version != installed.version
            || self.commit != installed.commit
            || self.files != installed.files
        {
            return Err(Error::Config(
                "Cursor patch sources differ from the checked package".into(),
            ));
        }
        if self.capabilities.is_some() && self.capabilities != installed.capabilities {
            return Err(Error::Config(
                "Installed Cursor capabilities differ from package preflight".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckedFile {
    pub file: String,
    pub sha256: String,
}
struct CachedCatalog {
    input: String,
    models: NativeCatalog,
}

#[derive(Clone)]
pub struct NativeAgent {
    inner: Arc<Inner>,
}
struct Installation {
    app: PathBuf,
    records: PathBuf,
}

struct Inner {
    app: PathBuf,
    directory: PathBuf,
    key: String,

    adapter: RwLock<LoadedAdapter>,
    installed: Mutex<Option<InstalledNative>>,
}
#[derive(Default)]
struct LoadedAdapter {
    source: Option<Arc<Selection>>,
    driver: driver::Choice,
}

impl LoadedAdapter {
    fn new(source: Option<Selection>) -> Self {
        Self {
            driver: driver::Choice::new(source.as_ref().and_then(|s| s.driver.clone())),
            source: source.map(Arc::new),
        }
    }
}

impl NativeAgent {
    fn snapshot(&self) -> Option<Arc<Selection>> {
        self.inner.adapter.read().source.clone()
    }
    pub(super) fn reload_adapter(&self) -> Result<()> {
        self.set_adapter(Selection::load(&self.service_directory())?);
        Ok(())
    }
    pub(super) fn set_adapter(&self, source: Option<Selection>) {
        *self.inner.adapter.write() = LoadedAdapter::new(source);
    }
    pub(super) fn staged(&self) -> Result<Self> {
        Ok(self.for_activation(Selection::load(&self.service_directory())?))
    }

    pub(super) fn service_directory(&self) -> PathBuf {
        self.inner.directory.join("service")
    }
    pub(super) fn node_executable(app: &Path) -> PathBuf {
        if cfg!(windows) {
            app.join(WINDOWS_NODE_HELPER)
        } else {
            cursor_executable(app)
        }
    }
    pub(crate) fn app_path(&self) -> &Path {
        &self.inner.app
    }
    pub(crate) fn patch_revision(&self) -> String {
        let mut hash = Sha256::new();
        let adapter = self.inner.adapter.read();
        hash.update(
            adapter
                .driver
                .id
                .as_ref()
                .map(|v| v.sha256.clone())
                .unwrap_or_else(|| driver::Driver::bundled().id.clone()),
        );
        hash.update(include_bytes!("../../cursor-service/service.mjs"));
        hash.update(include_bytes!("../../cursor-service/runtime.mjs"));
        hash.update(super::QUICKJS);
        if let Some(source) = &adapter.source {
            for (name, contents) in &source.sources {
                for value in [name, contents] {
                    hash.update((value.len() as u64).to_le_bytes());
                    hash.update(value.as_bytes());
                }
            }
        }
        hex::encode(hash.finalize())
    }
    #[cfg(test)]
    pub(crate) fn in_directory(app: PathBuf, directory: PathBuf) -> Self {
        Self::with_adapter(app, directory, None, uuid::Uuid::new_v4().to_string())
    }
    fn with_adapter(
        app: PathBuf,
        directory: PathBuf,
        adapter_source: Option<Selection>,
        key: String,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                adapter: RwLock::new(LoadedAdapter::new(adapter_source)),
                app,
                directory,
                key,

                installed: Mutex::new(None),
            }),
        }
    }
    // Materialize the candidate separately. The listener and its gateway key
    // belong to the desktop session, so existing clients can continue using both.
    pub(super) fn for_activation(&self, source: Option<Selection>) -> Self {
        Self::with_adapter(
            self.inner.app.clone(),
            self.inner.directory.clone(),
            source,
            self.inner.key.clone(),
        )
    }
    pub(super) async fn adopt(&self, candidate: &Self) {
        let installed = candidate.inner.installed.lock().await.take();
        let mut current = self.inner.installed.lock().await;
        *self.inner.adapter.write() = std::mem::take(&mut *candidate.inner.adapter.write());
        *current = installed;
    }
    pub(crate) async fn invalidate(&self) {
        *self.inner.installed.lock().await = None;
    }
    pub(crate) async fn deactivate(&self) -> Result<()> {
        self.invalidate().await;
        self.write_connection(false, None)
    }
    #[cfg(test)]
    pub(crate) async fn check_candidate(&self, app: &Path) -> Result<NativeCheck> {
        self.check_candidate_with_catalog(app, None).await
    }
    pub(super) async fn check_candidate_with_catalog(
        &self,
        app: &Path,
        catalog: Option<serde_json::Value>,
    ) -> Result<NativeCheck> {
        let input = catalog
            .map(|value| serde_json::to_vec(&json!({"providerCatalog":value})))
            .transpose()?;
        Ok(serde_json::from_value(
            self.run_at("check", input.as_deref(), app).await?,
        )?)
    }
    pub(super) async fn update_request(&self, version: &str) -> Result<serde_json::Value> {
        self.run(
            "update-request",
            Some(&serde_json::to_vec(&json!({"version":version}))?),
        )
        .await
    }
    pub(crate) fn verify_originals(&self, checked: &NativeCheck) -> Result<()> {
        let driver = self.active_driver()?;
        let names: std::collections::BTreeSet<_> =
            checked.files.iter().map(|f| f.file.as_str()).collect();
        if names.len() != checked.files.len()
            || !driver
                .manifest
                .required_files
                .values()
                .all(|name| names.contains(name.as_str()))
        {
            return Err(Error::Config("incomplete Cursor package preflight".into()));
        }
        let root = self.inner.app.canonicalize()?;
        for entry in &checked.files {
            if !driver.manifest.permits(&entry.file) {
                return Err(Error::Config(
                    "unexpected file in Cursor package preflight".into(),
                ));
            }
            let path = Self::installation_path(&root, Path::new(&entry.file))?;
            let actual = hex::encode(Sha256::digest(std::fs::read(path)?));
            if actual != entry.sha256 {
                return Err(Error::Config(format!(
                    "installed Cursor differs from the checked package: {}",
                    entry.file
                )));
            }
        }
        Ok(())
    }
    pub(crate) async fn verify_updated(&self, checked: &NativeCheck) -> Result<()> {
        let actual: NativeCheck = serde_json::from_value(self.run("verify", None).await?)?;
        checked.verify_installation(&actual)
    }
    pub(crate) async fn verify_catalog(&self) -> Result<()> {
        let models = self.picker_models(json!([{"id":"gpt-5.4","cursorId":"byok:check","source":"BYOK check","displayName":"BYOK check","contextLength":200000}])).await?;
        if models.available.is_empty() || models.usable.is_empty() {
            return Err(Error::Config(
                "native Cursor catalog validation failed".into(),
            ));
        }
        Ok(())
    }
    pub(crate) async fn ensure_managed_runtime(&self, store: &crate::store::Store) -> Result<()> {
        if store.cursor_update_settings().await?.enabled {
            if !self.is_current().await {
                return Err(Error::Config("Cursor installation changed; restart managed takeover before using native models".into()));
            }
            super::update::ensure_managed_installation(&self.inner.app)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn for_test(root: &Path) -> Self {
        Self {
            inner: Arc::new(Inner {
                app: root.join("unused-cursor"),
                directory: root.join("native"),
                key: "native-test-key".into(),

                adapter: Default::default(),
                installed: Mutex::new(None),
            }),
        }
    }

    pub fn managed() -> Result<Self> {
        let native = Self::unloaded()?;
        native.reload_adapter()?;
        Ok(native)
    }
    pub(super) fn unloaded() -> Result<Self> {
        Ok(Self::with_adapter(
            installed_app_path()?,
            crate::config::managed_data_dir()?.join("native-agent"),
            None,
            uuid::Uuid::new_v4().to_string(),
        ))
    }
    pub(crate) fn authorized(&self, key: &str) -> bool {
        key.len() == self.inner.key.len()
            && key
                .bytes()
                .zip(self.inner.key.bytes())
                .fold(0, |v, (a, b)| v | (a ^ b))
                == 0
    }
    pub(crate) async fn picker_models(&self, models: serde_json::Value) -> Result<NativeCatalog> {
        use base64::Engine;
        let input = serde_json::to_string(&models)?;
        let mut guard = self.inner.installed.lock().await;
        let installed = guard
            .as_mut()
            .ok_or_else(|| Error::Config("Cursor native takeover is not ready".into()))?;
        if !self.check_current(installed).await {
            return Err(Error::Config(
                "Cursor native integration failed revalidation; reopen managed takeover".into(),
            ));
        }
        if let Some(previous) = &installed.catalog {
            if previous.input == input {
                return Ok(previous.models.clone());
            }
        }
        let value = self.run("catalog-replies", Some(input.as_bytes())).await?;
        let encoded: EncodedCatalog = serde_json::from_value(value)?;
        let decode = |encoded: String| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map(bytes::Bytes::from)
                .map_err(|e| Error::Protocol(format!("invalid native catalog: {e}")))
        };
        let models = NativeCatalog {
            available: decode(encoded.available)?,
            usable: decode(encoded.usable)?,
        };
        installed.catalog = Some(CachedCatalog {
            input,
            models: models.clone(),
        });
        Ok(models)
    }
    fn installation_path(root: &Path, relative: &Path) -> Result<PathBuf> {
        let path = root.join(relative).canonicalize()?;
        if !path.starts_with(root) {
            return Err(Error::Config(
                "Driver inventory escapes Cursor installation".into(),
            ));
        }
        Ok(path)
    }
    pub(super) fn active_driver(&self) -> Result<Arc<driver::Driver>> {
        self.inner.adapter.read().driver.get(&self.inner.directory)
    }
    pub(super) fn driver_data(&self) -> &Path {
        &self.inner.directory
    }
    fn fingerprint(&self) -> Result<Fingerprint> {
        let driver = self.active_driver()?;
        let root = self.inner.app.canonicalize()?;
        let mut files: Vec<PathBuf> = driver
            .manifest
            .required_files
            .values()
            .map(PathBuf::from)
            .collect();
        for directory in &driver.manifest.numbered_chunks {
            let host = PathBuf::from(directory);
            for entry in std::fs::read_dir(Self::installation_path(&root, &host)?)? {
                let name = entry?.file_name();
                if name.to_str().is_some_and(driver::numbered) {
                    files.push(host.join(name));
                }
            }
        }
        files.sort();
        files.dedup();
        files
            .into_iter()
            .map(|file| {
                let m = std::fs::metadata(Self::installation_path(&root, &file)?)?;
                Ok((file, m.modified()?, m.len()))
            })
            .collect()
    }
    pub async fn is_current(&self) -> bool {
        self.current_capabilities().await.is_some()
    }

    pub(super) async fn current_capabilities(&self) -> Option<NativeCapabilities> {
        let mut guard = self.inner.installed.lock().await;
        let installed = guard.as_mut()?;
        if self.check_current(installed).await {
            Some(installed.check.capabilities)
        } else {
            None
        }
    }

    async fn check_current(&self, installed: &mut InstalledNative) -> bool {
        installed
            .matches(
                || self.fingerprint(),
                |mode| async move { Ok(serde_json::from_value(self.run(mode, None).await?)?) },
            )
            .await
    }

    pub async fn enable(&self, address: std::net::SocketAddr) -> Result<bool> {
        let mut installed = self.inner.installed.lock().await;
        if let Some(previous) = installed.as_mut() {
            if self.check_current(previous).await {
                self.write_driver_connection(
                    true,
                    Some(address),
                    previous.driver_profile.as_ref(),
                )?;
                return Ok(false);
            }
        }
        let result = async {
            let driver = self.active_driver()?;
            if self.has_restore_record()? {
                let owner = self.install_owner()?;
                if owner.as_ref().map(|o| o.sha256.as_str()) != Some(driver.id.as_str()) {
                    self.restore_installation().await?;
                }
            }
            super::cursor_service::atomic_file(
                &self.installation()?.records.join("driver-owner.json"),
                &serde_json::to_vec(&driver.identity())?,
            )?;
            let result = self.run("install", None).await?;
            let check: ActiveFiles = serde_json::from_value(result["activeCheck"].clone())?;
            let fingerprint = self.fingerprint()?;
            let applied = serde_json::from_value(self.run("verify-active", None).await?)?;
            if check != applied || fingerprint != self.fingerprint()? {
                return Err(Error::Config(
                    "Cursor changed during native installation; retry takeover".into(),
                ));
            }
            let driver_profile = result.get("bridgeProfile").cloned();
            self.write_driver_connection(true, Some(address), driver_profile.as_ref())?;
            *installed = Some(InstalledNative {
                driver_profile,
                observation: Some((fingerprint, true)),
                check,
                catalog: None,
            });
            Ok(result["changed"].as_bool().unwrap_or(false))
        }
        .await;
        match result {
            Ok(changed) => Ok(changed),
            Err(error) => {
                *installed = None;
                self.write_connection(false, None)?;
                Err(error)
            }
        }
    }
    pub async fn disable(&self) -> Result<()> {
        let mut installed = self.inner.installed.lock().await;
        self.write_connection(false, None)?;
        if self.has_restore_record()? {
            self.restore_installation().await?;
        }
        *installed = None;
        Ok(())
    }
    // Pass this exact spelling to Node: fs.realpathSync preserves the spelling
    // supplied by the caller on Windows, while canonicalize uses the disk case.
    fn installation(&self) -> Result<Installation> {
        let app = self.inner.app.canonicalize()?;
        #[cfg(windows)]
        let app = {
            let path = app.to_string_lossy();
            if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
                PathBuf::from(format!(r"\\{unc}"))
            } else {
                PathBuf::from(path.trim_start_matches(r"\\?\"))
            }
        };
        let records = |path: &Path| {
            let id = hex::encode(Sha256::digest(path.to_string_lossy().as_bytes()));
            self.inner.directory.join("installations").join(id)
        };
        let dir = records(&app);
        #[cfg(windows)]
        {
            // Finish restoring backups created by the previous JS installer.
            let supplied = std::path::absolute(&self.inner.app)?;
            if supplied != app && !dir.join("manifest.json").try_exists()? {
                let old = records(&supplied);
                if old.join("manifest.json").try_exists()? {
                    return Ok(Installation {
                        app: supplied,
                        records: old,
                    });
                }
            }
        }
        Ok(Installation { app, records: dir })
    }
    pub(super) fn has_restore_record(&self) -> Result<bool> {
        if !self.inner.directory.join("installations").is_dir() || !self.inner.app.exists() {
            return Ok(false);
        }
        Ok(self
            .installation()?
            .records
            .join("manifest.json")
            .try_exists()?)
    }
    fn install_owner(&self) -> Result<Option<driver::ReleaseRef>> {
        match std::fs::read(self.installation()?.records.join("driver-owner.json")) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    async fn restore_installation(&self) -> Result<()> {
        // Restore is ABI 1's stable backup operation. Use the installation's
        // verified owner when available, including after a desktop restart.
        let seed = driver::Driver::bundled();
        let owner = match self.install_owner() {
            Ok(Some(old)) if old.sha256 != seed.id => {
                driver::Driver::cached(&self.inner.directory, &old.sha256).unwrap_or_else(|e| {
                    tracing::warn!(%e,"using bundled ABI 1 backup reader");
                    seed
                })
            }
            Ok(_) => seed,
            Err(e) => {
                tracing::warn!(%e,"using bundled ABI 1 backup reader");
                seed
            }
        };
        let directory = self.installation()?.records;
        self.run_with_driver("restore", None, self.app_path(), None, &owner)
            .await?;
        if directory.join("manifest.json").try_exists()? {
            return Err(Error::Config(
                "The native driver did not complete Cursor restoration".into(),
            ));
        }
        match std::fs::remove_file(directory.join("driver-owner.json")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    fn write_connection(&self, enabled: bool, address: Option<std::net::SocketAddr>) -> Result<()> {
        self.write_driver_connection(enabled, address, None)
    }
    fn write_driver_connection(
        &self,
        enabled: bool,
        address: Option<std::net::SocketAddr>,
        profile: Option<&serde_json::Value>,
    ) -> Result<()> {
        std::fs::create_dir_all(&self.inner.directory)?;
        let file = self.inner.directory.join("connection.json");
        // A cooperative client reads this descriptor from the user's private
        // data directory. NamedTempFile uses owner-only permissions on Unix.
        let mut temporary = tempfile::NamedTempFile::new_in(&self.inner.directory)?;
        serde_json::to_writer(
            temporary.as_file_mut(),
            &json!({"enabled":enabled,"baseUrl":address.map(|a|format!("http://{a}/__byok-native__")),"apiKey":self.inner.key,"driverProfile":profile}),
        )?;
        temporary.persist(file).map_err(|e| e.error)?;
        Ok(())
    }
    async fn run(&self, mode: &str, input: Option<&[u8]>) -> Result<serde_json::Value> {
        self.run_at(mode, input, &self.inner.app).await
    }
    async fn run_at(
        &self,
        mode: &str,
        input: Option<&[u8]>,
        app: &Path,
    ) -> Result<serde_json::Value> {
        let (driver, source) = {
            let loaded = self.inner.adapter.read();
            (
                loaded.driver.get(&self.inner.directory)?,
                loaded.source.clone(),
            )
        };
        self.run_with_driver(
            mode,
            input,
            app,
            source.as_ref().map(|s| &s.sources),
            &driver,
        )
        .await
    }
    async fn run_draft_driver(
        &self,
        mode: &str,
        input: Option<&[u8]>,
        source: &Sources,
        driver: &driver::Driver,
    ) -> Result<serde_json::Value> {
        // Draft diagnostics may fail or be cancelled. Only an installed bridge
        // needs its scripts to outlive the driver process.
        let scratch = tempfile::tempdir()?;
        let script = driver.executable_in(scratch.path(), false)?;
        self.run_script(mode, input, self.app_path(), Some(source), &script)
            .await
    }
    async fn run_with_driver(
        &self,
        mode: &str,
        input: Option<&[u8]>,
        app: &Path,
        source: Option<&Sources>,
        driver: &driver::Driver,
    ) -> Result<serde_json::Value> {
        let script = driver.executable(
            &self.inner.directory,
            matches!(mode, "recheck" | "verify-active"),
        )?;
        self.run_script(mode, input, app, source, &script).await
    }
    async fn run_script(
        &self,
        mode: &str,
        input: Option<&[u8]>,
        app: &Path,
        source: Option<&Sources>,
        script: &Path,
    ) -> Result<serde_json::Value> {
        let resolved;
        let app = if app == self.app_path() && app.is_dir() {
            resolved = self.installation()?.app;
            resolved.as_path()
        } else {
            app
        };
        let helper = Self::node_executable(app);
        let executable = if helper.is_file() {
            helper
        } else {
            super::node_on_path().unwrap_or(helper)
        };
        let mut command = tokio::process::Command::new(&executable);
        command
            .arg(script)
            .arg(app)
            .arg(&self.inner.directory)
            .arg(mode)
            .env("ELECTRON_RUN_AS_NODE", "1")
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if mode == "install" {
            command.arg(self.patch_revision()).arg("--driver-assets");
        } else if mode == "check" && source.is_none() && input.is_some() {
            command.arg("--catalog-stdin");
        }
        if matches!(mode, "check" | "check-adapter") {
            command.arg("--package-preflight");
        }
        let envelope;
        let input = if let Some(source) =
            source.filter(|_| !matches!(mode, "verify" | "verify-active" | "restore"))
        {
            command.arg("--adapter-stdin");
            let payload: Option<serde_json::Value> =
                input.map(serde_json::from_slice).transpose()?;
            envelope = serde_json::to_vec(&json!({"source":source, "payload":payload}))?;
            Some(envelope.as_slice())
        } else {
            input
        };
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::Config(format!(
                    "Managed Cursor runtime not found: {}",
                    executable.display()
                ))
            } else {
                Error::Io(error)
            }
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            if let Some(input) = input {
                use tokio::io::AsyncWriteExt;
                stdin.write_all(input).await?;
            }
        }
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            child.wait_with_output(),
        )
        .await
        .map_err(|_| Error::Config("Cursor native entry installation timed out".into()))??;
        if !output.status.success() {
            let message = format!(
                "Cursor native entry: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return Err(
                if matches!(mode, "recheck" | "verify-active") && output.status.code() == Some(2) {
                    Error::Protocol(message)
                } else {
                    Error::Config(message)
                },
            );
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }
}

pub(super) fn installed_app_path() -> Result<PathBuf> {
    resolve_installed_app_path(
        std::env::var_os("CURSOR_APP_DIR"),
        #[cfg(windows)]
        detect_windows_app_path,
        #[cfg(not(windows))]
        || None,
        default_installed_app_path,
    )
}

fn resolve_installed_app_path(
    override_dir: Option<std::ffi::OsString>,
    detected: impl FnOnce() -> Option<PathBuf>,
    default_dir: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    if let Some(path) = override_dir.filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = detected() {
        return Ok(path);
    }
    default_dir()
}

fn default_installed_app_path() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| Error::Config("LOCALAPPDATA is unavailable".into()))?,
        )
        .join("Programs")
        .join("cursor")
        .join("resources")
        .join("app"))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(PathBuf::from(
            "/Applications/Cursor.app/Contents/Resources/app",
        ))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Ok(PathBuf::from("/opt/Cursor/resources/app"))
    }
}

#[cfg(any(windows, test))]
const CURSOR_USER_APP_IDS: [&str; 2] = if cfg!(target_arch = "aarch64") {
    [
        "{DBDBDBDB-BDBD-BDBD-BDBD-BDBDBDBDBDBD}}_is1",
        "{DADADADA-ADAD-ADAD-ADAD-ADADADADADAD}}_is1",
    ]
} else {
    [
        "{DADADADA-ADAD-ADAD-ADAD-ADADADADADAD}}_is1",
        "{DBDBDBDB-BDBD-BDBD-BDBD-BDBDBDBDBDBD}}_is1",
    ]
};

#[cfg(any(windows, test))]
const CURSOR_SYSTEM_APP_IDS: [&str; 2] = if cfg!(target_arch = "aarch64") {
    [
        "{D8D8D8D8-8D8D-8D8D-8D8D-8D8D8D8D8D8D}}_is1",
        "{D7D7D7D7-7D7D-7D7D-7D7D-7D7D7D7D7D7D}}_is1",
    ]
} else {
    [
        "{D7D7D7D7-7D7D-7D7D-7D7D-7D7D7D7D7D7D}}_is1",
        "{D8D8D8D8-8D8D-8D8D-8D8D-8D8D8D8D8D8D}}_is1",
    ]
};

#[cfg(any(windows, test))]
fn verified_app_dir_from_install_location(raw: &str) -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    struct ProductIdentity {
        #[serde(rename = "nameShort")]
        name: String,
    }

    let root = Path::new(raw.trim().trim_matches('"').trim());
    if !root.is_absolute() || !root.join("Cursor.exe").is_file() {
        return None;
    }
    let app = root.join("resources").join("app");
    if !app.join(WINDOWS_NODE_HELPER).is_file() {
        return None;
    }
    let metadata = std::fs::read(app.join("product.json")).ok()?;
    let product: ProductIdentity = serde_json::from_slice(&metadata).ok()?;
    (product.name == "Cursor").then_some(app)
}

#[cfg(any(windows, test))]
fn is_known_cursor_uninstall_key(key_name: &str) -> bool {
    let upper = key_name.trim().to_ascii_uppercase();
    let without_suffix = upper.strip_suffix("_IS1").unwrap_or(&upper);
    let guid = without_suffix.trim_matches(|ch| matches!(ch, '{' | '}'));
    matches!(
        guid,
        "DADADADA-ADAD-ADAD-ADAD-ADADADADADAD"
            | "DBDBDBDB-BDBD-BDBD-BDBD-BDBDBDBDBDBD"
            | "D7D7D7D7-7D7D-7D7D-7D7D-7D7D7D7D7D7D"
            | "D8D8D8D8-8D8D-8D8D-8D8D-8D8D8D8D8D8D"
    )
}

#[cfg(any(windows, test))]
fn icon_is_cursor_exe(raw: &str) -> bool {
    let trimmed = raw.trim();
    let path = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or_default()
    } else {
        match trimmed.rsplit_once(',') {
            Some((prefix, index))
                if !index.trim().is_empty()
                    && index
                        .trim()
                        .trim_start_matches('-')
                        .bytes()
                        .all(|b| b.is_ascii_digit()) =>
            {
                prefix
            }
            _ => trimmed,
        }
    };
    path.trim()
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("cursor.exe"))
}

#[cfg(any(windows, test))]
fn is_cursor_uninstall_entry(
    key_name: &str,
    display_name: Option<&str>,
    publisher: Option<&str>,
    display_icon: Option<&str>,
) -> bool {
    if is_known_cursor_uninstall_key(key_name) {
        return true;
    }
    if display_icon.is_some_and(icon_is_cursor_exe) {
        return true;
    }
    let normalized_name = display_name.map(|name| name.trim().to_ascii_lowercase());
    if normalized_name
        .as_deref()
        .is_some_and(|name| name.contains("byok"))
    {
        return false;
    }
    if normalized_name
        .as_deref()
        .is_some_and(|name| matches!(name, "cursor" | "cursor (user)" | "cursor (system)"))
    {
        return true;
    }
    publisher.is_some_and(|pub_name| pub_name.to_ascii_lowercase().contains("anysphere"))
}

#[cfg(windows)]
fn detect_windows_app_path() -> Option<PathBuf> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
        RegKey,
    };

    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const WOW64_UNINSTALL_KEY: &str =
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

    let roots = [
        (
            RegKey::predef(HKEY_CURRENT_USER),
            UNINSTALL_KEY,
            &CURSOR_USER_APP_IDS[..],
        ),
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            UNINSTALL_KEY,
            &CURSOR_SYSTEM_APP_IDS[..],
        ),
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            WOW64_UNINSTALL_KEY,
            &CURSOR_SYSTEM_APP_IDS[..],
        ),
    ];

    for (hive, subkey_path, known_ids) in roots {
        let Ok(uninstall) = hive.open_subkey(subkey_path) else {
            continue;
        };
        if let Some(app) = find_cursor_app_in_uninstall_key(&uninstall, known_ids) {
            tracing::debug!(
                path = %app.display(),
                "detected Cursor installation from Windows uninstall registry"
            );
            return Some(app);
        }
    }
    None
}

#[cfg(windows)]
fn find_cursor_app_in_uninstall_key(
    uninstall: &winreg::RegKey,
    known_ids: &[&str],
) -> Option<PathBuf> {
    for id in known_ids {
        let Ok(entry) = uninstall.open_subkey(id) else {
            continue;
        };
        if let Some(app) = read_verified_install_location(&entry) {
            return Some(app);
        }
    }

    for key_name in uninstall.enum_keys().flatten() {
        if known_ids
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&key_name))
        {
            continue;
        }
        let Ok(entry) = uninstall.open_subkey(&key_name) else {
            continue;
        };
        let Ok(location) = entry.get_value::<String, _>("InstallLocation") else {
            continue;
        };
        let display_name = entry.get_value::<String, _>("DisplayName").ok();
        let publisher = entry.get_value::<String, _>("Publisher").ok();
        let display_icon = entry.get_value::<String, _>("DisplayIcon").ok();
        if !is_cursor_uninstall_entry(
            &key_name,
            display_name.as_deref(),
            publisher.as_deref(),
            display_icon.as_deref(),
        ) {
            continue;
        }
        if let Some(app) = verified_app_dir_from_install_location(&location) {
            return Some(app);
        }
    }
    None
}

#[cfg(windows)]
fn read_verified_install_location(entry: &winreg::RegKey) -> Option<PathBuf> {
    let location = entry.get_value::<String, _>("InstallLocation").ok()?;
    verified_app_dir_from_install_location(&location)
}
pub(super) fn cursor_executable(app: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        app.join("../../Cursor.exe")
    }
    #[cfg(target_os = "macos")]
    {
        app.join("../../MacOS/Cursor")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        app.join("../../cursor")
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::local_app::{
        ca::CaManager, proxy::ProxyRuntime, CaState, CursorHarness, IntegrationState,
    };
    use parking_lot::RwLock;

    #[tokio::test]
    async fn runtime_status_distinguishes_metadata_and_unrelated_files_from_required_changes() {
        let directory = tempfile::tempdir().unwrap();
        let native = NativeAgent::for_test(directory.path());
        for file in FILES {
            let file = native.inner.app.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "original").unwrap();
        }
        let chunk = native
            .inner
            .app
            .join("extensions/cursor-agent-host/dist/900.js");
        std::fs::write(&chunk, "control").unwrap();
        let peer = chunk.with_file_name("11.js");
        let unrelated = chunk.with_file_name("12.js");
        std::fs::write(&peer, "dependency").unwrap();
        std::fs::write(&unrelated, "initial contents").unwrap();
        let capabilities = NativeCapabilities {
            default_model: false,
            web_search: true,
        };
        let check = ActiveFiles {
            capabilities,
            files: FILES
                .into_iter()
                .chain([
                    "extensions/cursor-agent-host/dist/900.js",
                    "extensions/cursor-agent-host/dist/11.js",
                ])
                .map(|file| CheckedFile {
                    file: file.into(),
                    sha256: hex::encode(Sha256::digest(
                        std::fs::read(native.inner.app.join(file)).unwrap(),
                    )),
                })
                .collect(),
        };
        let mut installed = InstalledNative {
            driver_profile: None,
            check: check.clone(),
            observation: Some((native.fingerprint().unwrap(), true)),
            catalog: None,
        };
        let count = std::cell::Cell::new(0);
        let last_mode = std::cell::Cell::new("");
        let observe = async |installed: &mut InstalledNative| {
            installed
                .matches(
                    || native.fingerprint(),
                    |mode| {
                        last_mode.set(mode);
                        async {
                            count.set(count.get() + 1);
                            let mut found = check.clone();
                            for file in &mut found.files {
                                file.sha256 = hex::encode(Sha256::digest(std::fs::read(
                                    native.inner.app.join(&file.file),
                                )?));
                            }
                            Ok(found)
                        }
                    },
                )
                .await
        };
        assert!(observe(&mut installed).await);
        assert_eq!(count.get(), 0);
        std::fs::write(&unrelated, "maintenance changed another feature").unwrap();
        assert!(
            observe(&mut installed).await,
            "an unrelated chunk cannot invalidate the active route"
        );
        assert_eq!(last_mode.get(), "recheck");
        let touch = |path: &Path, seconds| {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                .unwrap();
        };
        touch(&chunk, 100);
        assert!(
            observe(&mut installed).await,
            "unchanged control bytes must remain usable"
        );
        assert_eq!(last_mode.get(), "verify-active");
        std::fs::write(&peer, "DEPENDENCY").unwrap();
        touch(&peer, 200);
        assert!(
            !observe(&mut installed).await,
            "a changed dependency cannot be accepted"
        );
        std::fs::write(&peer, "dependency").unwrap();
        touch(&peer, 300);
        assert!(observe(&mut installed).await);
        std::fs::write(&chunk, "CONTROL").unwrap();
        touch(&chunk, 400);
        assert!(!observe(&mut installed).await);
        let after_failure = count.get();
        assert!(!observe(&mut installed).await);
        assert_eq!(count.get(), after_failure);
        std::fs::write(&chunk, "control").unwrap();
        touch(&chunk, 500);
        assert!(observe(&mut installed).await);
        touch(&chunk, 600);
        let in_flight = installed
            .matches(
                || native.fingerprint(),
                |_| async {
                    touch(&chunk, 700);
                    Ok(check.clone())
                },
            )
            .await;
        assert!(
            !in_flight,
            "a changing installation cannot reuse an in-flight result"
        );
        assert!(
            !installed
                .matches(
                    || native.fingerprint(),
                    |_| async { Err(Error::Config("temporary helper failure".into())) }
                )
                .await
        );
        assert!(
            observe(&mut installed).await,
            "a transient failure must be retryable"
        );
        std::fs::rename(&chunk, chunk.with_file_name("901.js")).unwrap();
        assert!(!observe(&mut installed).await);
    }

    #[tokio::test]
    async fn reading_ready_status_never_installs_or_writes_connection() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();
        assert!(
            !store.cursor_takeover_enabled().await.unwrap(),
            "fresh installations require explicit takeover"
        );
        store.set_cursor_takeover_enabled(true).await.unwrap();
        let native_dir = directory.path().join("native");
        let native = NativeAgent {
            inner: Arc::new(Inner {
                app: directory.path().join("missing-installation"),
                directory: native_dir.clone(),
                key: "test-key".into(),

                adapter: Default::default(),
                installed: Mutex::new(None),
            }),
        };
        let harness = CursorHarness {
            inner: Arc::new(crate::local_app::Inner {
                service: Default::default(),
                native,
                store: store.clone(),
                ca: CaManager::in_directory(directory.path().join("ca")),
                ca_initialization: Mutex::new(()),
                lifecycle: Arc::new(Mutex::new(())),
                update: crate::local_app::update::Runtime::new(directory.path().join("updates")),
                backend_addr: RwLock::new(Some("127.0.0.1:1".parse().unwrap())),
                tab_mode: Arc::new(RwLock::new(Default::default())),
                proxy: Mutex::new(ProxyRuntime::default()),
                clients: crate::network::NetworkClients::new(store.clone()),
            }),
        };
        for _ in 0..2 {
            let status = harness.status_with_ca(CaState::Ready).await.unwrap();
            assert!(matches!(status.integration, IntegrationState::Degraded));
            assert!(!native_dir.exists());
            assert!(store.cursor_takeover_enabled().await.unwrap());
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn restores_a_manifest_written_with_the_configured_windows_path() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Editor");
        std::fs::create_dir(&app).unwrap();
        let configured = temp.path().join("editor");
        let native = NativeAgent::in_directory(configured.clone(), temp.path().join("data"));

        // Older JS installers hashed the supplied casing, even on NTFS.
        let hash = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
        let backup = native
            .driver_data()
            .join("installations")
            .join(hash(configured.to_str().unwrap().as_bytes()));
        std::fs::create_dir_all(&backup).unwrap();
        let file = app.join("product.json");
        std::fs::write(&file, "patched").unwrap();
        std::fs::write(backup.join("original-0.js"), "original").unwrap();
        let manifest = backup.join("manifest.json");
        std::fs::write(
            &manifest,
            json!({"files":[{
                "file":"product.json","original":hash(b"original"),"patched":hash(b"patched")
            }]})
            .to_string(),
        )
        .unwrap();

        assert!(native.has_restore_record().unwrap());
        native.disable().await.unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "original");
        assert!(!manifest.exists());
    }

    #[test]
    fn installed_app_path_prefers_override_then_detected_then_default() {
        let mut detected_called = false;
        let resolved = resolve_installed_app_path(
            Some(std::ffi::OsString::from("override/cursor/resources/app")),
            || {
                detected_called = true;
                Some(PathBuf::from("detected/resources/app"))
            },
            || Ok(PathBuf::from("default/resources/app")),
        )
        .unwrap();
        assert_eq!(resolved, PathBuf::from("override/cursor/resources/app"));
        assert!(!detected_called);

        let resolved = resolve_installed_app_path(
            Some(std::ffi::OsString::new()),
            || Some(PathBuf::from("detected/resources/app")),
            || Ok(PathBuf::from("default/resources/app")),
        )
        .unwrap();
        assert_eq!(resolved, PathBuf::from("detected/resources/app"));

        let resolved = resolve_installed_app_path(
            None,
            || None,
            || Ok(PathBuf::from("default/resources/app")),
        )
        .unwrap();
        assert_eq!(resolved, PathBuf::from("default/resources/app"));
    }

    fn write_windows_node_helper(app: &Path) {
        let helpers = app.join("resources/helpers");
        std::fs::create_dir_all(&helpers).unwrap();
        std::fs::write(helpers.join("node.exe"), []).unwrap();
    }

    #[test]
    fn install_location_requires_cursor_executable_node_helper_and_product_identity() {
        let dir = tempfile::tempdir().unwrap();
        let install_root = dir.path().join("custom-cursor");
        let app_dir = install_root.join("resources").join("app");
        std::fs::create_dir_all(&app_dir).unwrap();

        assert!(verified_app_dir_from_install_location("").is_none());
        assert!(verified_app_dir_from_install_location("relative/cursor").is_none());
        assert!(verified_app_dir_from_install_location(&install_root.to_string_lossy()).is_none());

        let metadata = app_dir.join("product.json");
        let raw = format!(
            "  \"{}{}\"  ",
            install_root.display(),
            std::path::MAIN_SEPARATOR
        );
        std::fs::write(install_root.join("Cursor.exe"), []).unwrap();
        write_windows_node_helper(&app_dir);
        for invalid in ["{", "{}", r#"{"nameShort":"Another editor"}"#] {
            std::fs::write(&metadata, invalid).unwrap();
            assert!(
                verified_app_dir_from_install_location(&raw).is_none(),
                "{invalid}"
            );
        }
        std::fs::write(&metadata, r#"{"nameShort":"Cursor","target":"system"}"#).unwrap();
        assert_eq!(verified_app_dir_from_install_location(&raw), Some(app_dir));
        std::fs::remove_file(install_root.join("Cursor.exe")).unwrap();
        assert!(verified_app_dir_from_install_location(&raw).is_none());
    }

    #[test]
    fn cursor_uninstall_entry_matching_handles_brands_and_excludes_other_apps() {
        for id in CURSOR_USER_APP_IDS.into_iter().chain(CURSOR_SYSTEM_APP_IDS) {
            assert!(is_known_cursor_uninstall_key(id));
            assert!(is_cursor_uninstall_entry(id, None, None, None));
        }
        assert!(is_known_cursor_uninstall_key(
            "{dadadada-adad-adad-adad-adadadadadad}_is1"
        ));
        assert!(is_cursor_uninstall_entry(
            "OtherId_is1",
            Some("Grok Build (User)"),
            Some("Anysphere"),
            Some(r"D:\Program\cursor\Cursor.exe"),
        ));
        assert!(is_cursor_uninstall_entry(
            "CustomKey",
            Some("Cursor (User)"),
            None,
            None,
        ));
        assert!(is_cursor_uninstall_entry(
            "CustomKey",
            Some("Custom Brand"),
            None,
            Some(r#""D:\Program, Apps\cursor\Cursor.exe",0"#),
        ));
        assert!(icon_is_cursor_exe(r"D:\Program\cursor\Cursor.exe,-1"));
        assert!(!is_cursor_uninstall_entry(
            "Cursor BYOK",
            Some("Cursor BYOK"),
            Some("cursorbyok"),
            Some(r#""C:\Users\me\AppData\Local\Cursor BYOK\cursor-byok-desktop.exe""#),
        ));
        assert!(!is_cursor_uninstall_entry(
            "{771FD6B0-FA20-440A-A002-3B3BAC16DC50}_is1",
            Some("Microsoft Visual Studio Code (User)"),
            Some("Microsoft Corporation"),
            Some(r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe"),
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_uninstall_registry_detects_custom_install_location() {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};

        struct TempRegKey(String);
        impl Drop for TempRegKey {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
            }
        }

        let reg_path = format!(
            r"Software\CursorBYOK\TestUninstall\{}",
            uuid::Uuid::new_v4()
        );
        let _cleanup = TempRegKey(reg_path.clone());
        let (uninstall, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(&reg_path)
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let custom_root = dir.path().join("Program").join("cursor");
        let custom_app = custom_root.join("resources").join("app");
        write_windows_node_helper(&custom_app);
        std::fs::write(
            custom_app.join("product.json"),
            json!({
                "nameShort": "Cursor",
                "target": "user",
                "quality": "stable",
                "version": "3.32.24",
                "commit": "35373c21b6adbc9abeeaff77fdc78e2c008ba8a0",
            })
            .to_string(),
        )
        .unwrap();
        let mut pe = [0_u8; 70];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64_u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664_u16.to_le_bytes());
        std::fs::write(custom_root.join("Cursor.exe"), pe).unwrap();

        // Unrelated VS Code-like entry with its own product.json must be ignored.
        let vscode_root = dir.path().join("VSCode");
        std::fs::create_dir_all(vscode_root.join("resources").join("app")).unwrap();
        std::fs::write(
            vscode_root
                .join("resources")
                .join("app")
                .join("product.json"),
            "{}",
        )
        .unwrap();
        let (vscode_key, _) = uninstall.create_subkey("VSCode_is1").unwrap();
        vscode_key
            .set_value("DisplayName", &"Microsoft Visual Studio Code (User)")
            .unwrap();
        vscode_key
            .set_value("Publisher", &"Microsoft Corporation")
            .unwrap();
        vscode_key
            .set_value("InstallLocation", &format!(r"{}\", vscode_root.display()))
            .unwrap();

        // Cursor BYOK's own uninstall entry must be ignored.
        let (byok_key, _) = uninstall.create_subkey("Cursor BYOK").unwrap();
        byok_key.set_value("DisplayName", &"Cursor BYOK").unwrap();
        byok_key.set_value("Publisher", &"cursorbyok").unwrap();
        byok_key
            .set_value("InstallLocation", &format!(r#""{}""#, dir.path().display()))
            .unwrap();

        // Exact official User AppId pointing at custom directory with trailing backslash.
        let (cursor_key, _) = uninstall
            .create_subkey("{DADADADA-ADAD-ADAD-ADAD-ADADADADADAD}}_is1")
            .unwrap();
        cursor_key
            .set_value("DisplayName", &"Grok Build (User)")
            .unwrap();
        cursor_key.set_value("Publisher", &"Anysphere").unwrap();
        cursor_key
            .set_value("InstallLocation", &format!(r"{}\", custom_root.display()))
            .unwrap();

        let detected = find_cursor_app_in_uninstall_key(&uninstall, &CURSOR_USER_APP_IDS).unwrap();
        assert_eq!(detected, custom_app);

        // Verify CursorHarness update status reads version 3.32.24 from the detected path.
        let store = crate::store::Store::connect(&format!(
            "sqlite://{}",
            dir.path().join("test.db").display()
        ))
        .await
        .unwrap();
        let harness = CursorHarness {
            inner: Arc::new(crate::local_app::Inner {
                service: Default::default(),
                native: NativeAgent::in_directory(detected.clone(), dir.path().join("native")),
                store: store.clone(),
                ca: CaManager::in_directory(dir.path().join("ca")),
                ca_initialization: Mutex::new(()),
                lifecycle: Arc::new(Mutex::new(())),
                update: crate::local_app::update::Runtime::new(dir.path().join("updates")),
                backend_addr: RwLock::new(None),
                tab_mode: Arc::new(RwLock::new(Default::default())),
                proxy: Mutex::new(ProxyRuntime::default()),
                clients: crate::network::NetworkClients::new(store),
            }),
        };
        let status = harness.cursor_update_status().await.unwrap();
        assert!(status.supported, "{status:?}");
        assert_eq!(status.current_version.as_deref(), Some("3.32.24"));

        // If the official AppId entry is stale (missing product.json), fallback enumeration finds another valid entry.
        cursor_key
            .set_value(
                "InstallLocation",
                &format!(r"{}\", dir.path().join("deleted-cursor").display()),
            )
            .unwrap();
        assert!(find_cursor_app_in_uninstall_key(&uninstall, &CURSOR_USER_APP_IDS).is_none());

        let (fallback_key, _) = uninstall.create_subkey("CursorCustom_is1").unwrap();
        fallback_key
            .set_value("DisplayName", &"Grok Build (User)")
            .unwrap();
        fallback_key.set_value("Publisher", &"Anysphere").unwrap();
        fallback_key
            .set_value(
                "DisplayIcon",
                &format!(r#""{}""#, custom_root.join("Cursor.exe").display()),
            )
            .unwrap();
        fallback_key
            .set_value(
                "InstallLocation",
                &format!(r#""{}""#, custom_root.display()),
            )
            .unwrap();
        // The official ID has the main executable and metadata but is missing the Node helper.
        let partial = dir.path().join("partial-cursor");
        let partial_app = partial.join("resources/app");
        std::fs::create_dir_all(&partial_app).unwrap();
        std::fs::write(partial.join("Cursor.exe"), pe).unwrap();
        std::fs::copy(
            custom_app.join("product.json"),
            partial_app.join("product.json"),
        )
        .unwrap();
        cursor_key
            .set_value("InstallLocation", &partial.to_str().unwrap())
            .unwrap();
        assert_eq!(
            find_cursor_app_in_uninstall_key(&uninstall, &CURSOR_USER_APP_IDS),
            Some(custom_app.clone())
        );
        let explicit = resolve_installed_app_path(
            Some(partial_app.clone().into_os_string()),
            || panic!("explicit directory must bypass registry detection"),
            || panic!("explicit directory must bypass defaults"),
        )
        .unwrap();
        assert_eq!(explicit, partial_app);

        // A publisher match and an executable alone must not eclipse the valid default path.
        cursor_key.set_value("InstallLocation", &"").unwrap();
        std::fs::write(vscode_root.join("Cursor.exe"), pe).unwrap();
        write_windows_node_helper(&vscode_root.join("resources/app"));
        std::fs::write(
            vscode_root.join("resources/app/product.json"),
            r#"{"nameShort":"Another editor"}"#,
        )
        .unwrap();
        fallback_key
            .set_value("InstallLocation", &vscode_root.to_str().unwrap())
            .unwrap();
        fallback_key
            .set_value("DisplayName", &"Another editor")
            .unwrap();
        fallback_key
            .set_value("DisplayIcon", &"OtherEditor.exe")
            .unwrap();
        let resolved = resolve_installed_app_path(
            None,
            || find_cursor_app_in_uninstall_key(&uninstall, &CURSOR_USER_APP_IDS),
            || Ok(custom_app.clone()),
        )
        .unwrap();
        assert_eq!(resolved, custom_app);
    }
}
