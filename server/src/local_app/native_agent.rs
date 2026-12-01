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

const INSTALLER: &str = include_str!("../../native-agent/install.bundle.mjs");
const BRIDGE: &str = include_str!("../../native-agent/route.cjs");
const SEARCH: &str = include_str!("../../native-agent/search.cjs");
const NOTICES: &str = include_str!("../../native-agent/THIRD_PARTY_LICENSES.txt");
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
#[derive(Clone, Default)]
pub(crate) struct NativeCatalog {
    pub available: Vec<Vec<u8>>,
    pub usable: Vec<Vec<u8>>,
}
#[derive(serde::Deserialize)]
struct EncodedCatalog {
    available: Vec<String>,
    usable: Vec<String>,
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
struct Inner {
    app: PathBuf,
    directory: PathBuf,
    key: String,
    installed: Mutex<Option<InstalledNative>>,
}
impl NativeAgent {
    pub(crate) fn app_path(&self) -> &Path {
        &self.inner.app
    }
    pub(crate) fn patch_revision() -> String {
        let mut hash = Sha256::new();
        for source in [INSTALLER, BRIDGE, SEARCH] {
            hash.update(source);
        }
        hex::encode(hash.finalize())
    }
    pub(crate) fn in_directory(app: PathBuf, directory: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                app,
                directory,
                key: uuid::Uuid::new_v4().to_string(),
                installed: Mutex::new(None),
            }),
        }
    }
    pub(crate) async fn invalidate(&self) {
        *self.inner.installed.lock().await = None;
    }
    pub(crate) async fn deactivate(&self) -> Result<()> {
        self.invalidate().await;
        self.write_connection(false, None)
    }
    pub(crate) async fn check_candidate(&self, app: &Path) -> Result<NativeCheck> {
        Ok(serde_json::from_value(
            self.run_at("check", None, app).await?,
        )?)
    }
    pub(crate) fn verify_originals(&self, checked: &NativeCheck) -> Result<()> {
        let names: std::collections::BTreeSet<_> =
            checked.files.iter().map(|f| f.file.as_str()).collect();
        if names.len() != checked.files.len() || !FILES.iter().all(|name| names.contains(name)) {
            return Err(Error::Config("incomplete Cursor package preflight".into()));
        }
        for entry in &checked.files {
            let chunk = entry
                .file
                .strip_prefix("extensions/cursor-agent-host/dist/")
                .and_then(|file| file.strip_suffix(".js"))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
            if !FILES.contains(&entry.file.as_str()) && !chunk {
                return Err(Error::Config(
                    "unexpected file in Cursor package preflight".into(),
                ));
            }
            let actual = hex::encode(Sha256::digest(std::fs::read(
                self.inner.app.join(&entry.file),
            )?));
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
        if models.available.len() != 1 || models.usable.len() != 1 {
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
                installed: Mutex::new(None),
            }),
        }
    }

    pub fn managed() -> Result<Self> {
        let app = installed_app_path()?;
        Ok(Self::in_directory(
            app,
            crate::config::managed_data_dir()?.join("native-agent"),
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
        let value = self.run("catalog", Some(input.as_bytes())).await?;
        let encoded: EncodedCatalog = serde_json::from_value(value)?;
        let decode = |encoded: Vec<String>| {
            encoded
                .into_iter()
                .map(|v| {
                    base64::engine::general_purpose::STANDARD
                        .decode(v)
                        .map_err(|e| Error::Protocol(format!("invalid native catalog: {e}")))
                })
                .collect::<Result<Vec<_>>>()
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
    fn fingerprint(&self) -> Result<Fingerprint> {
        let mut files: Vec<PathBuf> = FILES.iter().map(PathBuf::from).collect();
        let host = PathBuf::from("extensions/cursor-agent-host/dist");
        for entry in std::fs::read_dir(self.inner.app.join(&host))? {
            let name = entry?.file_name();
            if name.to_str().is_some_and(|name| {
                name.strip_suffix(".js")
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            }) {
                files.push(host.join(name));
            }
        }
        files.sort();
        files
            .into_iter()
            .map(|file| {
                let m = std::fs::metadata(self.inner.app.join(&file))?;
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
        self.write_connection(true, Some(address))?;
        if let Some(previous) = installed.as_mut() {
            if self.check_current(previous).await {
                return Ok(false);
            }
        }
        let result = async {
            let result = self.run("install", None).await?;
            let check: ActiveFiles = serde_json::from_value(result["activeCheck"].clone())?;
            let fingerprint = self.fingerprint()?;
            let applied = serde_json::from_value(self.run("verify-active", None).await?)?;
            if check != applied || fingerprint != self.fingerprint()? {
                return Err(Error::Config(
                    "Cursor changed during native installation; retry takeover".into(),
                ));
            }
            *installed = Some(InstalledNative {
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
        if self.inner.directory.join("installations").exists() && self.inner.app.exists() {
            self.run("restore", None).await?;
        }
        *installed = None;
        Ok(())
    }
    fn write_connection(&self, enabled: bool, address: Option<std::net::SocketAddr>) -> Result<()> {
        std::fs::create_dir_all(&self.inner.directory)?;
        let file = self.inner.directory.join("connection.json");
        let temporary = self.inner.directory.join("connection.tmp");
        std::fs::write(
            &temporary,
            serde_json::to_vec(
                &json!({"enabled":enabled,"baseUrl":address.map(|a|format!("http://{a}/__byok-native__")),"apiKey":self.inner.key}),
            )?,
        )?;
        std::fs::rename(temporary, file)?;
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
        let script = self.inner.directory.join("install.mjs");
        let assets = [
            ("install.mjs", INSTALLER),
            ("route.cjs", BRIDGE),
            ("search.cjs", SEARCH),
        ];
        if matches!(mode, "recheck" | "verify-active") {
            // A status query may verify the existing installation, but must never repair it.
            for (name, expected) in assets {
                if std::fs::read(self.inner.directory.join(name))? != expected.as_bytes() {
                    return Err(Error::Config(format!(
                        "Cursor BYOK integration file changed: {name}"
                    )));
                }
            }
        } else {
            std::fs::create_dir_all(&self.inner.directory)?;
            for (name, content) in assets {
                write_asset(self.inner.directory.join(name), content)?;
            }
            write_asset(
                self.inner.directory.join("THIRD_PARTY_LICENSES.txt"),
                NOTICES,
            )?;
        }
        let executable = if cfg!(windows) {
            app.join("resources/helpers/node.exe")
        } else {
            cursor_executable(app)
        };
        let mut command = tokio::process::Command::new(executable);
        command
            .arg(&script)
            .arg(app)
            .arg(&self.inner.directory)
            .arg(mode)
            .env("ELECTRON_RUN_AS_NODE", "1")
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if mode == "install" {
            command.arg(Self::patch_revision());
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn()?;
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
fn write_asset(path: impl AsRef<Path>, content: &str) -> Result<()> {
    let path = path.as_ref();
    if std::fs::read(path).is_ok_and(|old| old == content.as_bytes()) {
        return Ok(());
    }
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&temporary, content)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}
pub(super) fn installed_app_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("CURSOR_APP_DIR") {
        return Ok(PathBuf::from(path));
    }
    #[cfg(windows)]
    {
        Ok(PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| Error::Config("LOCALAPPDATA is unavailable".into()))?,
        )
        .join("Programs/cursor/resources/app"))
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
                installed: Mutex::new(None),
            }),
        };
        let harness = CursorHarness {
            inner: Arc::new(crate::local_app::Inner {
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
}
