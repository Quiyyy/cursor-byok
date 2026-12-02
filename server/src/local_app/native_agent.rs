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
const WINDOWS_NODE_HELPER: &str = "resources/helpers/node.exe";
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
            app.join(WINDOWS_NODE_HELPER)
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
