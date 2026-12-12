//! Opt-in native component acceptance. The OS proxy/trust store and user accounts
//! are outside this test. No test route or alternate activation switch is shipped.
use crate::{App, Config, Error, Result};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a frozen, isolated Windows Cursor native acceptance kit"]
async fn frozen_native_conversation() -> Result<()> {
    let root =
        PathBuf::from(std::env::var_os("BYOK_NATIVE_ACCEPTANCE_KIT").expect("acceptance kit"))
            .canonicalize()?;
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize()?.as_path())
    );
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("byok-native-accept-"));
    for (var, relative) in [
        ("CURSOR_APP_DIR", "editor/resources/app"),
        ("CURSOR_BYOK_DATA_DIR", "data"),
        ("APPDATA", "profile"),
    ] {
        assert_eq!(
            PathBuf::from(std::env::var_os(var).unwrap()).canonicalize()?,
            root.join(relative).canonicalize()?
        );
    }
    let app_dir = root.join("editor/resources/app");
    let before = |name: &str| -> Result<String> {
        Ok(hex::encode(Sha256::digest(fs::read(app_dir.join(name))?)))
    };
    let cfg = Config::from_env()?;
    assert!(cfg.listen_addr.ip().is_loopback());
    let app = App::new(cfg).await?;
    let listener = app.bind().await?;
    let addr = listener.local_addr()?;
    let harness = app.harness();
    let native = harness.native_agent();
    let store = app.store();
    assert!(!store.cursor_takeover_enabled().await?);
    let checked = native.check_candidate(&app_dir).await?;
    for entry in &checked.files {
        assert_eq!(before(&entry.file)?, entry.sha256);
    }
    let stop = CancellationToken::new();
    let server = tokio::spawn(app.serve_on(listener, stop.clone()));
    // Exercise the production native service, installation and authenticated model
    // gateway on loopback. HTTPS interception is neither needed nor enabled here.
    let result = async {
        let _guard = harness.inner.lifecycle.lock().await;
        harness.start_native_runtime(addr, false).await?;
        assert!(native.has_restore_record()?);
        store.set_cursor_takeover_enabled(true).await?;
        drop(_guard);
        let expected_pid = harness
            .service()
            .pid()
            .expect("native service must be running");
        let mut cmd = tokio::process::Command::new(app_dir.join("resources/helpers/node.exe"));
        let child = cmd
            .arg(root.join("native-turn.cjs"))
            .arg(&root)
            .arg(addr.to_string())
            .env("ELECTRON_RUN_AS_NODE", "1")
            .kill_on_drop(true)
            .creation_flags(0x08000000);
        let output = tokio::time::timeout(Duration::from_secs(45), child.output())
            .await
            .map_err(|_| Error::Config("native conversation timeout".into()))??;
        if !output.status.success() {
            return Err(Error::Config(format!(
                "native chat: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        let receipt: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(receipt["replies"], 2);
        assert_eq!(harness.service().pid(), Some(expected_pid));
        let changed_files = checked
            .files
            .iter()
            .filter_map(|file| match before(&file.file) {
                Ok(hash) if hash == file.sha256 => None,
                Ok(_) => Some(Ok(file.file.clone())),
                Err(e) => Some(Err(e)),
            })
            .collect::<Result<Vec<_>>>()?;
        assert!(!changed_files.is_empty());
        Ok((receipt, expected_pid, changed_files))
    }
    .await;
    if std::env::var_os("BYOK_NATIVE_ACCEPTANCE_HANDOFF").is_some() {
        if let Ok((chat, pid, changed)) = &result {
            let pending = root.join("handoff.tmp");
            fs::write(
                &pending,
                serde_json::to_vec(&serde_json::json!({
                    "chat":chat,"servicePid":pid,"changedFiles":changed,"originals":checked.files
                }))?,
            )?;
            fs::rename(pending, root.join("handoff.json"))?;
            // The parent kills this isolated test process only after the receipt is durable.
            // If the parent fails, the ordinary cleanup below still runs.
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    }
    let state = harness.set_enabled(false).await;
    stop.cancel();
    server.await.unwrap()?;
    state?;
    assert!(harness.service().pid().is_none());
    assert!(!store.cursor_takeover_enabled().await?);
    assert!(!native.is_current().await);
    assert!(!native.has_restore_record()?);
    for entry in &checked.files {
        assert_eq!(before(&entry.file)?, entry.sha256, "{}", entry.file);
    }
    let conn: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("data/native-agent/connection.json"))?)?;
    assert_eq!(conn["enabled"], false);
    let (chat, pid, changed_files) = result?;
    fs::write(
        root.join("native-result.json"),
        serde_json::to_vec(&serde_json::json!({
            "chat":chat,"servicePid":pid,"version":checked.version,"commit":checked.commit,
            "restored":true,"changedFiles":changed_files,"originalFilesVerified":checked.files.len(),"nativeGatewayDisabled":true
        }))?,
    )?;
    Ok(())
}
