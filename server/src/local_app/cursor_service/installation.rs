//! Public installation metadata shared with the package. Client code is never loaded here.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    name: String,
    publisher: String,
    version: String,
    commit: String,
    contributes: BTreeMap<String, serde::de::IgnoredAny>,
}

fn read(path: &Path) -> Option<Manifest> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    serde_json::from_reader(io::BufReader::new(file)).ok()
}

pub(super) fn describe(root: &Path) -> Value {
    let product =
        read(&root.join("product.json")).map(|m| json!({"version":m.version,"commit":m.commit}));
    let mut extensions = BTreeMap::new();
    let dir = root.join("extensions");
    if let Some(entries) = fs::symlink_metadata(&dir)
        .ok()
        .filter(|m| m.is_dir())
        .and_then(|_| fs::read_dir(dir).ok())
    {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if let Some(m) = read(&entry.path().join("package.json")) {
                let id = if m.publisher.is_empty() {
                    m.name
                } else {
                    format!("{}.{}", m.publisher, m.name)
                };
                if !id.is_empty() {
                    extensions.insert(id, json!({"version":m.version,"contributes":m.contributes.keys().collect::<Vec<_>>()}));
                }
            }
        }
    }
    json!({"product":product,"extensions":extensions})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_exposes_manifest_declarations_without_editor_code_or_private_values() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("extensions/renamed");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            root.path().join("product.json"),
            r#"{"version":"8","commit":"abc","other":"private"}"#,
        )
        .unwrap();
        fs::write(dir.join("package.json"),r#"{"publisher":"demo","name":"models","version":"2","contributes":{"newPicker":{"content":"private"}}}"#).unwrap();
        assert_eq!(
            describe(root.path()),
            json!({"product":{"version":"8","commit":"abc"},"extensions":{"demo.models":{"version":"2","contributes":["newPicker"]}}})
        );
    }
}
