//! Host-owned journal for the single Cursor MCP registration. No profile data is sent to the service.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

const KEY: &str = "cursor-byok-service";
const JOURNAL: &str = "mcp-recovery.json";

pub(in crate::local_app) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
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
pub(super) fn user_config() -> Result<PathBuf> {
    let dir = match std::env::var_os("CURSOR_BYOK_CURSOR_CONFIG_DIR") {
        Some(value) => PathBuf::from(value),
        None => dirs::home_dir()
            .ok_or_else(|| Error::Config("Cursor user directory unavailable".into()))?
            .join(".cursor"),
    };
    if !dir.is_absolute() {
        return Err(Error::Config(
            "Cursor config directory must be absolute".into(),
        ));
    }
    Ok(dir.join("mcp.json"))
}
fn parse(text: Option<&str>) -> Result<Value> {
    let object = match text {
        Some(s) => serde_json::from_str(s)?,
        None => json!({}),
    };
    if !object.is_object() || object.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err(Error::Config(
            "Expected a Cursor mcp.json object with an optional mcpServers object".into(),
        ));
    }
    Ok(object)
}
#[derive(Serialize, Deserialize)]
struct Journal {
    target: PathBuf,
    before: Option<String>,
    entry: Value,
    after: String,
}

pub(super) fn pending(dir: &Path) -> bool {
    dir.join(JOURNAL).is_file()
}
pub(super) fn restore(dir: &Path, target: &Path) -> Result<()> {
    let file = dir.join(JOURNAL);
    let Some(raw) = read(&file)? else {
        return Ok(());
    };
    let j: Journal = serde_json::from_str(&raw)?;
    if j.target != target {
        return Err(Error::Config(
            "Restore using the original Cursor config directory".into(),
        ));
    }
    let current = read(target)?;
    if current.as_deref() == Some(j.after.as_str()) {
        if let Some(before) = j.before {
            atomic(target, before.as_bytes())?
        } else {
            fs::remove_file(target)?;
        }
    } else if let Some(current) = current {
        let mut config = parse(Some(&current))?;
        if config.get("mcpServers").and_then(|v| v.get(KEY)) == Some(&j.entry) {
            let before = parse(j.before.as_deref())?;
            let servers = config["mcpServers"].as_object_mut().unwrap();
            match before.get("mcpServers").and_then(|v| v.get(KEY)) {
                Some(old) => {
                    servers.insert(KEY.to_owned(), old.clone());
                }
                None => {
                    servers.remove(KEY);
                }
            }
            if servers.is_empty() && before.get("mcpServers").is_none() {
                config.as_object_mut().unwrap().remove("mcpServers");
            }
            atomic(
                target,
                (serde_json::to_string_pretty(&config)? + "\n").as_bytes(),
            )?;
        }
    }
    fs::remove_file(file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Journal format produced by the retired preview. Production can only restore it.
    fn install(dir: &Path, target: &Path, url: &str, token: &str) -> Result<()> {
        let before = read(target)?;
        let mut config = parse(before.as_deref())?;
        let entry = json!({"url":url,"headers":{"Authorization":format!("Bearer {token}")}});
        config["mcpServers"][KEY] = entry.clone();
        let after = serde_json::to_string_pretty(&config)?;
        atomic(
            &dir.join(JOURNAL),
            &serde_json::to_vec(&Journal {
                target: target.to_owned(),
                before,
                entry,
                after: after.clone(),
            })?,
        )?;
        atomic(target, after.as_bytes())
    }

    #[test]
    fn independent_recovery_restores_exact_bytes_or_preserves_concurrent_user_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let file = tmp.path().join("profile/mcp.json");
        let before = r#"{ "mcpServers":{"cursor-byok-service":{"url":"old"}},"user":7 }"#;
        atomic(&file, before.as_bytes()).unwrap();
        install(&dir, &file, "http://127.0.0.1:1", "fixture").unwrap();
        restore(&dir, &file).unwrap();
        assert_eq!(read(&file).unwrap().unwrap(), before);
        install(&dir, &file, "http://127.0.0.1:1", "fixture").unwrap();
        let mut changed = parse(read(&file).unwrap().as_deref()).unwrap();
        changed["extra"] = json!(true);
        atomic(&file, &serde_json::to_vec(&changed).unwrap()).unwrap();
        restore(&dir, &file).unwrap();
        let restored = parse(read(&file).unwrap().as_deref()).unwrap();
        assert_eq!(restored["extra"], true);
        assert_eq!(restored["mcpServers"][KEY]["url"], "old");
    }
}
