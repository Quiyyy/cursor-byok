//! The editable native driver and its immutable applied copy.
//! Keep the exact dependency bundle with the copy used to install Cursor so a
//! later package update or an edit in the workspace cannot change its restore code.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, OnceLock},
};

type Sources = BTreeMap<String, String>;
const LOADER: &str = "quickjs.bundle.mjs";
const VENDOR: &str = "vendor.bundle.mjs";
const NOTICES: &str = "THIRD_PARTY_LICENSES.txt";

static DEFAULT: LazyLock<Arc<Driver>> = LazyLock::new(|| {
    macro_rules! embedded {
        ($($name:literal),+ $(,)?) => {
            Sources::from([$(($name.to_owned(), include_str!(concat!("../../../native-agent/", $name)).to_owned())),+])
        };
    }
    let sources = embedded!(
        "driver.json",
        "install.mjs",
        "patch.mjs",
        "bundle-patch.mjs",
        "workbench.mjs",
        "control-patch.mjs",
        "search-patch.mjs",
        "catalog.mjs",
        "structure-features.mjs",
        "route.cjs",
        "search.cjs",
        "adapter-runtime.mjs",
    );
    Driver::from_sources(sources).expect("valid bundled native driver")
});

fn invalid(reason: impl std::fmt::Display) -> Error {
    Error::Config(format!("Managed driver: {reason}"))
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::local_app) struct Manifest {
    kind: String,
    abi: u32,
    pub version: semver::Version,
    pub required_files: BTreeMap<String, String>,
    pub numbered_chunks: Vec<String>,
}
fn relative(s: &str) -> bool {
    !s.contains(['\\', ':', '\0']) && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}
impl Manifest {
    fn validate(&self) -> Result<()> {
        if self.kind != "cursor-byok-managed-driver" || self.abi != 1 {
            return Err(invalid("unsupported package kind or ABI"));
        }
        if self.required_files.is_empty()
            || !self
                .required_files
                .values()
                .chain(&self.numbered_chunks)
                .all(|s| relative(s))
        {
            return Err(invalid("invalid installation inventory"));
        }
        Ok(())
    }
    pub fn permits(&self, file: &str) -> bool {
        if !relative(file) {
            return false;
        }
        if self.required_files.values().any(|f| f == file) {
            return true;
        }
        file.rsplit_once('/').is_some_and(|(dir, name)| {
            self.numbered_chunks.iter().any(|d| d == dir) && numbered(name)
        })
    }
}
pub(super) fn numbered(name: &str) -> bool {
    name.strip_suffix(".js")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    sources: Sources,
    vendor: String,
    // Snapshots keep their original dependencies for installation recovery.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    loader: String,
    notices: String,
}

pub(in crate::local_app) struct Driver {
    pub id: String,
    pub manifest: Manifest,
    snapshot: Snapshot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::local_app) struct ReleaseRef {
    pub version: semver::Version,
    pub sha256: String,
}

impl Driver {
    pub fn bundled() -> Arc<Self> {
        DEFAULT.clone()
    }
    pub fn identity(&self) -> ReleaseRef {
        ReleaseRef {
            version: self.manifest.version.clone(),
            sha256: self.id.clone(),
        }
    }
    pub fn selection_id(&self) -> Option<ReleaseRef> {
        (self.id != DEFAULT.id).then(|| self.identity())
    }
    pub fn sources(&self) -> &Sources {
        &self.snapshot.sources
    }
    pub fn source_name(name: &str) -> bool {
        name == "driver.json"
            || ((name.ends_with(".mjs") || name.ends_with(".cjs"))
                && !name.eq_ignore_ascii_case(VENDOR)
                && !name.eq_ignore_ascii_case(LOADER)
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)))
    }

    fn from_sources(sources: Sources) -> Result<Arc<Self>> {
        Self::from_snapshot(Snapshot {
            sources,
            loader: super::super::QUICKJS.to_owned(),
            vendor: include_str!("../../../native-agent/vendor.bundle.mjs").to_owned(),
            notices: include_str!("../../../native-agent/THIRD_PARTY_LICENSES.txt").to_owned(),
        })
    }
    fn from_snapshot(snapshot: Snapshot) -> Result<Arc<Self>> {
        for name in snapshot.sources.keys() {
            if !Self::source_name(name) {
                return Err(invalid(format!("invalid driver filename: {name}")));
            }
        }
        for name in ["driver.json", "install.mjs", "route.cjs", "search.cjs"] {
            if !snapshot.sources.contains_key(name) {
                return Err(invalid(format!("missing driver/{name}")));
            }
        }
        let manifest: Manifest = serde_json::from_str(&snapshot.sources["driver.json"])
            .map_err(|e| invalid(format!("driver/driver.json: {e}")))?;
        manifest.validate()?;
        let id = hex::encode(Sha256::digest(serde_json::to_vec(&snapshot)?));
        Ok(Arc::new(Self {
            id,
            manifest,
            snapshot,
        }))
    }

    pub fn draft(work: &Path) -> Result<Arc<Self>> {
        let dir = work.join("driver");
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::bundled()),
            Ok(meta) if !meta.is_dir() => return Err(invalid("driver must be a directory")),
            meta => {
                meta?;
            }
        }
        let mut sources = Sources::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !Self::source_name(&name) {
                if name.ends_with(".mjs") || name.ends_with(".cjs") {
                    return Err(invalid(format!(
                        "unsupported or reserved module name: driver/{name}"
                    )));
                }
                continue;
            }
            if !entry.file_type()?.is_file() {
                return Err(invalid(format!("expected a regular file: driver/{name}")));
            }
            let text = fs::read_to_string(entry.path())
                .map_err(|e| invalid(format!("driver/{name}: {e}")))?;
            sources.insert(name, text);
        }
        if &sources == DEFAULT.sources() {
            return Ok(Self::bundled());
        }
        Self::from_sources(sources)
    }

    pub fn export_to(&self, work: &Path) -> Result<()> {
        let dir = work.join("driver");
        fs::create_dir(&dir)?;
        for (name, text) in self.sources() {
            fs::write(dir.join(name), text)?;
        }
        Ok(())
    }

    pub fn retain(&self, data: &Path) -> Result<()> {
        if self.id != DEFAULT.id {
            let path = data
                .join("driver-packages")
                .join(format!("{}.json", self.id));
            super::super::cursor_service::atomic_file(&path, &serde_json::to_vec(&self.snapshot)?)?;
        }
        Ok(())
    }
    pub fn cached(data: &Path, id: &str) -> Result<Arc<Self>> {
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid("invalid saved package identity"));
        }
        let path = data.join("driver-packages").join(format!("{id}.json"));
        let snapshot = serde_json::from_slice(&fs::read(path)?)?;
        let driver = Self::from_snapshot(snapshot)?;
        if driver.id != id {
            return Err(invalid("saved driver differs from the applied package"));
        }
        Ok(driver)
    }

    pub fn executable(&self, data: &Path, read_only: bool) -> Result<PathBuf> {
        let root = data.join("driver-code").join(&self.id);
        if !read_only {
            fs::create_dir_all(&root)?;
        }
        self.executable_in(&root, read_only)
    }
    pub(super) fn executable_in(&self, root: &Path, read_only: bool) -> Result<PathBuf> {
        let files = self
            .sources()
            .iter()
            .map(|(name, text)| (name.as_str(), text))
            .chain([
                (VENDOR, &self.snapshot.vendor),
                (LOADER, &self.snapshot.loader),
                (NOTICES, &self.snapshot.notices),
            ]);
        for (name, text) in files {
            if name == LOADER && text.is_empty() {
                continue;
            }
            let path = root.join(name);
            if read_only {
                if fs::read(path)? != text.as_bytes() {
                    return Err(invalid(format!("materialized asset changed: {name}")));
                }
            } else {
                super::super::write_asset(path, text)?;
            }
        }
        Ok(root.join("install.mjs"))
    }
}

#[derive(Default)]
pub(in crate::local_app) struct Choice {
    pub id: Option<ReleaseRef>,
    loaded: OnceLock<Arc<Driver>>,
}
impl Choice {
    pub fn new(id: Option<ReleaseRef>) -> Self {
        Self {
            id,
            loaded: OnceLock::new(),
        }
    }
    pub fn get(&self, data: &Path) -> Result<Arc<Driver>> {
        let Some(id) = self.id.as_ref() else {
            return Ok(Driver::bundled());
        };
        if let Some(active) = self.loaded.get() {
            return Ok(active.clone());
        }
        let release = Driver::cached(data, &id.sha256)?;
        if release.manifest.version != id.version {
            return Err(invalid("saved version does not match applied driver"));
        }
        Ok(self.loaded.get_or_init(|| release).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_workspace_round_trips_exactly_without_build_inputs() {
        let work = tempfile::tempdir().unwrap();
        let seed = Driver::draft(work.path()).unwrap();
        assert!(seed.selection_id().is_none());
        assert!(seed
            .manifest
            .permits("extensions/cursor-agent-host/dist/901.js"));
        assert!(!seed
            .manifest
            .permits("extensions/cursor-agent-host/dist/sub/901.js"));
        assert!(!seed
            .manifest
            .permits("extensions/cursor-agent-host/dist/../../other.js"));
        assert!(!seed.manifest.permits("C:/outside.js"));
        seed.export_to(work.path()).unwrap();
        let dir = work.path().join("driver");
        assert_eq!(
            fs::read(dir.join("workbench.mjs")).unwrap(),
            include_bytes!("../../../native-agent/workbench.mjs")
        );
        assert!(!dir.join(VENDOR).exists());
        assert!(Driver::draft(work.path()).unwrap().selection_id().is_none());
    }

    #[test]
    fn local_edits_and_helpers_are_frozen_for_activation_and_restore() {
        let work = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dir = work.path().join("driver");
        Driver::bundled().export_to(work.path()).unwrap();
        let bridge = "module.exports = require('./helper.cjs');\n";
        fs::write(dir.join("route.cjs"), bridge).unwrap();
        fs::write(dir.join("helper.cjs"), "module.exports = 42;").unwrap();
        fs::write(dir.join("extra.mjs"), "export const version = 1;").unwrap();
        let chosen = Driver::draft(work.path()).unwrap();
        let id = chosen.selection_id().unwrap();
        fs::write(dir.join("route.cjs"), "// later edit").unwrap();
        chosen.retain(data.path()).unwrap();
        let reloaded = Choice::new(Some(id)).get(data.path()).unwrap();
        assert_eq!(reloaded.sources(), chosen.sources());
        let script = reloaded.executable(data.path(), false).unwrap();
        let root = script.parent().unwrap();
        assert!(root.join(VENDOR).is_file());
        assert!(root.join(LOADER).is_file());
        assert!(root.join(NOTICES).is_file());
        assert_eq!(fs::read_to_string(root.join("route.cjs")).unwrap(), bridge);
        assert_eq!(
            fs::read_to_string(root.join("helper.cjs")).unwrap(),
            "module.exports = 42;"
        );
        assert!(root.join("extra.mjs").is_file());
        assert_eq!(reloaded.executable(data.path(), true).unwrap(), script);
        fs::write(&script, "// damaged").unwrap();
        assert!(reloaded.executable(data.path(), true).is_err());
        assert_eq!(fs::read_to_string(&script).unwrap(), "// damaged");

        let restored = tempfile::tempdir().unwrap();
        reloaded.export_to(restored.path()).unwrap();
        assert_eq!(
            Driver::draft(restored.path()).unwrap().identity(),
            chosen.identity()
        );
        assert_ne!(
            Driver::draft(work.path()).unwrap().identity(),
            chosen.identity()
        );
    }

    #[test]
    fn incomplete_native_driver_cannot_silently_fall_back_to_bundled_code() {
        let work = tempfile::tempdir().unwrap();
        Driver::bundled().export_to(work.path()).unwrap();
        fs::remove_file(work.path().join("driver/route.cjs")).unwrap();
        let error = Driver::draft(work.path()).err().unwrap().to_string();
        assert!(error.contains("driver/route.cjs"), "{error}");
        assert!(!Driver::source_name("../extra.mjs"));
        assert!(!Driver::source_name(VENDOR));
        assert!(Driver::cached(work.path(), "../bad").is_err());
    }
}
