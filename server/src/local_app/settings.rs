//! Integrates local application settings.
use std::{collections::BTreeMap, fs, path::PathBuf};

use serde_json::Value;

use crate::{Error, Result};

const NO_PROXY_KEY: &str = "http.noProxy";
const PROXY: &str = "http.proxy";
const PRINCIPAL: &str = "http.proxyKerberosServicePrincipal";

fn path() -> Result<PathBuf> {
    let home = dirs::home_dir()
        .ok_or_else(|| Error::Config("cannot resolve user home directory".into()))?;
    match std::env::consts::OS {
        "macos" => Ok(home.join("Library/Application Support/Cursor/User/settings.json")),
        "windows" => Ok(std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Cursor/User/settings.json")),
        "linux" => Ok(std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("Cursor/User/settings.json")),
        platform => Err(Error::Config(format!(
            "Cursor settings are unsupported on {platform}"
        ))),
    }
}

pub(super) fn read() -> Result<BTreeMap<String, Value>> {
    let path = path()?;
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    if data.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    json5::from_str(&data)
        .map_err(|error| Error::Config(format!("parse Cursor settings JSONC: {error}")))
}

pub(super) fn write(settings: &BTreeMap<String, Value>) -> Result<()> {
    let path = path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(settings)?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, [data.as_slice(), b"\n"].concat())?;
    fs::rename(temp, path)?;
    Ok(())
}

pub(super) fn update_management_patch() -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("update.mode".into(), Value::String("none".into())),
        (
            "update.enableWindowsBackgroundUpdates".into(),
            Value::Bool(false),
        ),
        (
            "cursor.agentHost.updateMode".into(),
            Value::String("none".into()),
        ),
    ])
}

pub(super) fn restore_update_patch(
    current: &mut BTreeMap<String, Value>,
    saved: &crate::store::CursorUpdateSettings,
) {
    for (key, applied) in &saved.applied {
        if current.get(key) != Some(applied) {
            continue;
        }
        if let Some(original) = saved.original.get(key) {
            current.insert(key.clone(), original.clone());
        } else {
            current.remove(key);
        }
    }
}

fn proxy_patch(url: &str) -> [(&'static str, Value); 5] {
    [
        (PROXY, Value::from(url)),
        (PRINCIPAL, Value::from(url)),
        ("http.proxySupport", Value::from("on")),
        ("cursor.general.disableHttp2", Value::Bool(true)),
        ("http.experimental.systemCertificatesV2", Value::Bool(true)),
    ]
}

pub fn write_proxy_settings(proxy_url: &str) -> Result<()> {
    let mut settings = read()?;
    settings.remove(NO_PROXY_KEY);
    for (key, value) in proxy_patch(proxy_url) {
        settings.insert(key.into(), value);
    }
    write(&settings)
}

pub fn settings_match(proxy_url: &str) -> Result<bool> {
    let settings = read()?;
    Ok(proxy_patch(proxy_url)
        .iter()
        .all(|(key, value)| settings.get(*key) == Some(value)))
}

pub fn clear_proxy_settings(active: Option<&str>) -> Result<()> {
    let mut settings = read()?;
    let before = settings.len();
    remove_proxy_patch(&mut settings, active);
    if settings.len() != before {
        write(&settings)?;
    }
    Ok(())
}

fn remove_proxy_patch(settings: &mut BTreeMap<String, Value>, active: Option<&str>) {
    let proxy = settings.get(PROXY).and_then(Value::as_str);
    let principal = settings.get(PRINCIPAL).and_then(Value::as_str);
    let Some(url) = active.or(proxy) else { return };
    // Without a live listener, identify BYOK by the same local endpoint in both fields.
    let owned = if active.is_some() {
        proxy == active || principal == active
    } else {
        proxy == principal
            && url
                .strip_prefix("http://127.0.0.1:")
                .is_some_and(|port| port.parse::<u16>().is_ok())
    };
    if !owned {
        return;
    }
    for (key, value) in proxy_patch(url) {
        if settings.get(key) == Some(&value) {
            settings.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_cleanup_preserves_user_edits_and_unrelated_proxies() {
        let url = "http://127.0.0.1:12345";
        let other = "http://127.0.0.1:54321";
        let mut original = BTreeMap::from([
            (PROXY.into(), Value::from(url)),
            (PRINCIPAL.into(), Value::from(url)),
            ("http.proxySupport".into(), Value::from("on")),
            ("cursor.general.disableHttp2".into(), Value::Bool(false)),
            (
                "http.experimental.systemCertificatesV2".into(),
                Value::Bool(true),
            ),
        ]);
        for active in [Some(url), None] {
            let mut current = original.clone();
            remove_proxy_patch(&mut current, active);
            assert_eq!(
                current,
                BTreeMap::from([("cursor.general.disableHttp2".into(), Value::Bool(false))])
            );
        }
        original.insert("cursor.general.disableHttp2".into(), Value::Bool(true));
        let mut current = original.clone();
        remove_proxy_patch(&mut current, Some(other));
        assert_eq!(current, original);

        original.insert(PROXY.into(), Value::from(other));
        let mut current = original.clone();
        remove_proxy_patch(&mut current, None);
        assert_eq!(current, original);
        remove_proxy_patch(&mut current, Some(url));
        assert_eq!(current[PROXY], other);
        assert!(!current.contains_key(PRINCIPAL));
    }

    #[test]
    fn managed_updates_pin_both_editor_and_harness_and_restore_only_owned_values() {
        let original = BTreeMap::from([
            ("update.mode".into(), Value::String("manual".into())),
            ("cursor.agentHost.updateMode".into(), Value::Null),
            ("editor.fontSize".into(), Value::from(14)),
        ]);
        let applied = update_management_patch();
        assert_eq!(applied["update.mode"], "none");
        assert_eq!(applied["cursor.agentHost.updateMode"], "none");
        assert_eq!(applied["update.enableWindowsBackgroundUpdates"], false);
        let saved = crate::store::CursorUpdateSettings {
            enabled: true,
            original: original.clone(),
            applied: applied.clone(),
        };
        let mut current = original.clone();
        current.extend(applied.clone());
        restore_update_patch(&mut current, &saved);
        assert_eq!(current, original);
        current.extend(applied);
        current.insert("update.mode".into(), Value::String("start".into()));
        restore_update_patch(&mut current, &saved);
        assert_eq!(current["update.mode"], "start");
        assert_eq!(current["cursor.agentHost.updateMode"], Value::Null);
        assert!(!current.contains_key("update.enableWindowsBackgroundUpdates"));
    }
}
