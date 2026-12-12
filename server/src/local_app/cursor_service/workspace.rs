//! The editable workspace follows packaged changes only while the user has not changed it.
use super::{default_sources, Driver, NativeAgent, ServiceHost, Sources, ENTRY};
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

const GUIDE: &str = include_str!("../../../cursor-service/AGENTS.md");
const CLI: &str = include_str!("../../../cursor-service/byok.cjs");
const WORKSPACE_BASE: &str = ".byok-workspace-defaults.json";
pub(in crate::local_app) fn atomic_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Config("Expected a file in a directory".into()))?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub(super) fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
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
pub(super) fn default_workspace() -> Sources {
    with_driver(workspace_files(default_sources()), &Driver::bundled())
}

fn managed_workspace_file(name: &str) -> bool {
    module_name(name)
        || matches!(name, "AGENTS.md" | "byok.cjs" | "byok-package.json")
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

fn module_name(s: &str) -> bool {
    s.ends_with(".mjs")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}
pub(in crate::local_app) fn read_sources(directory: &Path, entry: &str) -> Result<Sources> {
    let mut sources = Sources::new();
    for file in fs::read_dir(directory)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        if file.file_type()?.is_file() && module_name(&name) {
            sources.insert(name, fs::read_to_string(file.path())?);
        }
    }
    if !sources.contains_key(entry) {
        return Err(Error::Config(format!(
            "Missing {entry} in the service workspace"
        )));
    }
    Ok(sources)
}

impl ServiceHost {
    pub(super) fn workspace(&self) -> PathBuf {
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
    fn stage_workspace(&self, files: &Sources, baseline: &Sources) -> Result<tempfile::TempDir> {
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
        fs::write(
            staged.path().join(WORKSPACE_BASE),
            serde_json::to_vec(baseline)?,
        )?;
        Ok(staged)
    }
    fn refresh_default_workspace(&self, defaults: &Sources) -> Result<()> {
        let path = self.workspace();
        let marker = path.join(WORKSPACE_BASE);
        let next = default_stamps(defaults);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Ok(());
        }
        let prior = read(&marker)?.and_then(|s| serde_json::from_str::<Sources>(&s).ok());
        if prior.as_ref() == Some(&next) {
            return Ok(());
        }
        let Some(actual) = workspace_stamps(&path)? else {
            return Ok(());
        };
        if actual == next {
            // Adopt a pre-feature workspace only if it matches the entire package.
            return atomic_file(&marker, &serde_json::to_vec(&next)?);
        }
        let Some(prior) = prior else { return Ok(()) };
        // A file-wise refresh can be interrupted. Resume only if every file is
        // still a known old or new default and no shared file has been removed.
        if actual
            .iter()
            .any(|(name, hash)| prior.get(name) != Some(hash) && next.get(name) != Some(hash))
            || prior
                .keys()
                .any(|name| next.contains_key(name) && !actual.contains_key(name))
        {
            return Ok(());
        }
        let staged = self.stage_workspace(defaults, &next)?;
        match fs::rename(&path, self.pending_workspace()) {
            Ok(()) => self.publish_workspace(staged.path(), &actual),
            // Windows locks a working directory (sharing violation) and its parents (access denied).
            #[cfg(windows)]
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {
                self.sync_files(defaults.clone())?;
                for (name, hash) in actual.iter().filter(|(n, _)| !next.contains_key(*n)) {
                    let old = path.join(name);
                    if !fs::symlink_metadata(&old)?.is_file() || digest(&fs::read(&old)?) != *hash {
                        return Err(Error::Busy(format!(
                            "Local changes to {name} prevent refresh"
                        )));
                    }
                    let backup = self.pending_workspace().join(name);
                    fs::create_dir_all(backup.parent().unwrap())?;
                    fs::rename(old, backup)?;
                }
                self.recover_workspace()?;
                if workspace_stamps(&path)?.as_ref() != Some(&next) {
                    return Err(Error::Busy(
                        "The service workspace was edited during refresh".into(),
                    ));
                }
                atomic_file(&marker, &serde_json::to_vec(&next)?)
            }
            Err(e) => Err(e.into()),
        }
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
    pub(super) fn materialize(&self, native: &NativeAgent) -> Result<PathBuf> {
        self.materialize_draft(native, false)
    }
    pub(super) fn materialize_draft(
        &self,
        native: &NativeAgent,
        restoring_default: bool,
    ) -> Result<PathBuf> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        let path = self.workspace();
        let defaults = default_workspace();
        let existing = path.is_dir();
        if existing {
            self.refresh_default_workspace(&defaults)?;
            // Keep the local command and guide current even when the user's
            // model or driver sources have diverged from the shipped version.
            self.sync_files(workspace_files(Sources::new()))?;
            if path.join("driver").exists() {
                return Ok(path);
            }
        }
        let selected = self.selected()?;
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
        if existing {
            driver.export_to(&path)?;
            return Ok(path);
        }
        fs::create_dir_all(&self.root)?;
        let files = with_driver(workspace_files(selected.sources), &driver);
        let baseline = default_stamps(&defaults);
        let staged = self.stage_workspace(&files, &baseline)?;
        if let Err(e) = fs::rename(staged.path(), &path) {
            if !path.is_dir() {
                return Err(e.into());
            }
        }
        Ok(path)
    }
    // A three-way, file-level update. Do not claim a conflicting edit as
    // synchronized until it matches the new reference.
    pub(super) fn sync_workspace(&self) -> Result<Value> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        self.sync_files(default_workspace())
    }
    fn sync_files(&self, files: Sources) -> Result<Value> {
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
        let mut prior = read(&marker)?
            .and_then(|s| serde_json::from_str::<Sources>(&s).ok())
            .unwrap_or_default();
        let mut updated = vec![];
        let mut conflicts = vec![];
        for (name, text) in files {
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
                atomic_file(&target, text.as_bytes())?;
                updated.push(name.clone());
            }
            prior.insert(name, next);
        }
        let stamps = serde_json::to_vec(&prior)?;
        if fs::read(&marker).ok().as_ref() != Some(&stamps) {
            atomic_file(&marker, &stamps)?;
        }
        Ok(json!({"updated":updated,"conflicts":conflicts}))
    }
    pub(super) fn draft(&self) -> Result<Sources> {
        let _lock = self.workspace_edit.lock();
        self.recover_workspace()?;
        self.refresh_default_workspace(&default_workspace())?;
        // A previous draft can explicitly decline installation access. Leave it
        // intact until its owner chooses to remove that declaration.
        if let Some(raw) = read(&self.workspace().join("byok-package.json"))? {
            if serde_json::from_str::<Value>(&raw)?["hostResources"]
                != json!(["managedInstallation"])
            {
                return Err(Error::Config("This draft does not allow native installation. Review the driver and remove byok-package.json before applying.".into()));
            }
        }
        read_sources(&self.workspace(), ENTRY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopening_an_edited_workspace_refreshes_only_host_tools_and_unchanged_guides() {
        let temp = tempfile::tempdir().unwrap();
        let native = NativeAgent::in_directory(temp.path().join("app"), temp.path().join("data"));
        let host = ServiceHost::new(native.service_directory());
        let mut old = default_workspace();
        old.remove("byok.cjs");
        old.insert("AGENTS.md".into(), "old manual".into());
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
        let staged = host.stage_workspace(&next, &default_stamps(&next)).unwrap();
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
        let stage = |files: &Sources| host.stage_workspace(files, &default_stamps(files)).unwrap();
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
}
