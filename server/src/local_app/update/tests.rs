use super::*;

async fn harness(root: &Path) -> CursorHarness {
    let store =
        crate::store::Store::connect(&format!("sqlite://{}", root.join("test.db").display()))
            .await
            .unwrap();
    CursorHarness {
        inner: Arc::new(super::super::Inner {
            service: Default::default(),
            native: NativeAgent::in_directory(
                root.join("cursor/resources/app"),
                root.join("data/native"),
            ),
            clients: crate::network::NetworkClients::new(store.clone()),
            store,
            ca: super::super::ca::CaManager::in_directory(root.join("ca")),
            ca_initialization: Mutex::new(()),
            lifecycle: Arc::new(Mutex::new(())),
            update: Runtime::new(root.join("updates")),
            backend_addr: RwLock::new(None),
            tab_mode: Arc::new(RwLock::new(Default::default())),
            proxy: Mutex::new(Default::default()),
        }),
    }
}

fn prepared() -> Prepared {
    Prepared {
        release: package::Release {
            version: "77.1.2".into(),
            url: "https://downloads.cursor.com/production/fixture/win32/x64/user-setup/Cursor.exe"
                .into(),
        },
        sha256: "a".repeat(64),
        patch_revision: "b".repeat(64),
        check: NativeCheck {
            version: "77.1.2".into(),
            commit: "f".repeat(40),
            capabilities: Some(NativeCapabilities {
                default_model: true,
                web_search: false,
            }),
            files: vec![crate::local_app::native_agent::CheckedFile {
                file: "product.json".into(),
                sha256: "a".repeat(64),
            }],
        },
    }
}

#[test]
fn candidate_reports_probed_capabilities_and_recovers_older_evidence() {
    let prepared = prepared();
    let candidate = serde_json::to_value(prepared.candidate()).unwrap();
    assert_eq!(
        candidate["capabilities"],
        serde_json::json!({"defaultModel": true, "webSearch": false})
    );

    let mut old_record = serde_json::to_value(&prepared).unwrap();
    old_record["stage"] = serde_json::json!("legacy-staging-directory");
    old_record["check"]
        .as_object_mut()
        .unwrap()
        .remove("capabilities");
    let old: Prepared = serde_json::from_value(old_record).unwrap();
    assert!(old.validate().is_ok());
    assert!(old.candidate().capabilities.is_none());
    assert!(old.check.verify_installation(&prepared.check).is_ok());

    assert!(prepared.check.verify_installation(&prepared.check).is_ok());
    assert!(prepared.check.verify_installation(&old.check).is_err());
    let mut installed = prepared.check.clone();
    installed.capabilities.as_mut().unwrap().web_search = true;
    assert!(prepared.check.verify_installation(&installed).is_err());
}

#[tokio::test]
async fn a_new_release_enters_package_checks_before_it_can_be_installed() {
    let directory = tempfile::tempdir().unwrap();
    let h = harness(directory.path()).await;
    let release = prepared().release;
    let cancel = CancellationToken::new();
    cancel.cancel();

    let error = h
        .prepare_release(&h.inner.native, release, cancel)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Cancelled));
    assert_eq!(h.inner.update.progress.read().phase, Phase::Downloading);
    assert!(h.inner.update.progress.read().prepared.is_none());
    assert!(!h.inner.store.cursor_takeover_enabled().await.unwrap());
}

#[tokio::test]
async fn service_preflight_and_recovery_use_the_target_build_and_saved_package() {
    use serde_json::json;
    let directory = tempfile::tempdir().unwrap();
    let h = harness(directory.path()).await;
    let app = h.inner.native.app_path();
    let candidate = directory.path().join("candidate");
    let product = |root: &Path, version: &str| {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(
            root.join("product.json"),
            json!({"version":version}).to_string(),
        )
        .unwrap();
    };
    product(app, "1.0.0");
    let mut sources = CursorHarness::service_reference();
    sources
        .retain(|key, _| !key.contains('/') && (key.ends_with(".mjs") || key.ends_with(".json")));
    let plan: serde_json::Value = serde_json::from_str(&sources["byok-package.json"]).unwrap();
    sources.insert("service.mjs".into(), r#"
        let version;
        export function dispatch(e) {
            switch (e.type) {
                case "plan":
                    version = e.installation.product.version;
                    if (version === "3.0.0") return {...e.declaration, hostResources:[]};
                    return e.declaration;
                case "check":
                    if (e.installation.product.version === "2.0.0") throw Error("unsupported build");
                    return {ok:true};
                case "start":
                    if (e.installation.product.version !== version) throw Error("wrong build");
                    return {ok:true};
                case "exchange":
                    if (e.message.method === "select") return {select:e.message.id};
                    return {result:version};
                case "providerCatalog": return {object:"list",data:e.models,version};
                case "stop": return {ok:true};
            }
        }
    "#.into());
    let service_root = h.inner.native.service_directory();
    std::fs::create_dir_all(&service_root).unwrap();
    std::fs::write(
        service_root.join("selected.json"),
        json!({
            "plan":plan, "sources":sources, "native_aliases":{}
        })
        .to_string(),
    )
    .unwrap();
    h.start_package().await.unwrap();
    let running = h.service().pid().unwrap();
    let staged = h.inner.native.staged().unwrap();
    for (version, reason) in [
        ("2.0.0", "unsupported build"),
        ("3.0.0", "different service plan"),
    ] {
        product(&candidate, version);
        let error = h
            .service()
            .check_update_package(&staged, &candidate)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
    product(&candidate, "4.0.0");
    let catalog = h
        .service()
        .check_update_package(&staged, &candidate)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(catalog["version"], "4.0.0");
    assert_eq!(h.service().pid(), Some(running));
    let version = || h.model_exchange(json!({"method":"version"}), json!([]));
    assert_eq!(version().await.unwrap()["result"], "1.0.0");

    // A live installation and an interrupted one with no surviving process
    // must both serve requests for the newly installed build.
    product(app, "4.0.0");
    for _ in 0..2 {
        h.restart_update_package().await.unwrap();
        assert_eq!(version().await.unwrap()["result"], "4.0.0");
        h.service().stop().await.unwrap();
    }
}

#[test]
fn interrupted_operation_retains_the_checked_build_and_rejects_incomplete_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(dir.path().to_path_buf());
    let mut operation = Operation {
        phase: Phase::Installing,
        old_version: "3.27.14".into(),
        prepared: prepared(),
        launch: windows::Launch {
            args: vec!["--user-data-dir".into(), "C:/test profile".into()],
        },
        installer_pid: Some(123),
        installer_started_ms: 42,
    };
    runtime.journal(&operation).unwrap();
    let reopened = Runtime::new(dir.path().to_path_buf())
        .operation()
        .unwrap()
        .unwrap();
    assert_eq!(reopened.installer_pid, Some(123));
    assert_eq!(reopened.launch.args, operation.launch.args);
    operation.prepared.check.commit.clear();
    runtime.journal(&operation).unwrap();
    assert!(runtime.operation().is_err());
}

#[tokio::test]
async fn pending_updates_block_new_checks_and_takeover_enablement() {
    let dir = tempfile::tempdir().unwrap();
    let h = harness(dir.path()).await;
    h.inner
        .update
        .journal(&Operation {
            phase: Phase::Installing,
            old_version: "3.27.14".into(),
            prepared: prepared(),
            launch: windows::Launch::default(),
            installer_pid: None,
            installer_started_ms: 42,
        })
        .unwrap();
    assert!(matches!(h.check_cursor_update().await, Err(Error::Busy(_))));
    assert!(matches!(h.set_enabled(true).await, Err(Error::Busy(_))));
    assert!(!dir.path().join("data/native").exists());
}

#[test]
fn shutdown_cancels_preflight_and_rejects_new_work() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(dir.path().to_path_buf());
    let token = CancellationToken::new();
    *runtime.cancel.write() = Some(token.clone());
    runtime.stop();
    assert!(token.is_cancelled());
    assert!(matches!(runtime.ensure_accepting(), Err(Error::Busy(_))));
}

#[cfg(windows)]
#[tokio::test]
async fn startup_does_not_retry_an_incomplete_installation_without_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let h = harness(dir.path()).await;
    let app = h.inner.native.app_path();
    std::fs::create_dir_all(app).unwrap();
    let product = serde_json::json!({
        "nameShort": "Cursor", "target": "user", "quality": "stable",
        "version": "3.27.14", "commit": "old-build"
    });
    std::fs::write(app.join("product.json"), product.to_string()).unwrap();
    let mut pe = [0_u8; 70];
    pe[..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&64_u32.to_le_bytes());
    pe[64..68].copy_from_slice(b"PE\0\0");
    pe[68..70].copy_from_slice(&0x8664_u16.to_le_bytes());
    std::fs::write(app.join("../../Cursor.exe"), pe).unwrap();
    let operation = Operation {
        phase: Phase::Installing,
        old_version: "3.27.14".into(),
        prepared: prepared(),
        launch: windows::Launch::default(),
        installer_pid: None,
        installer_started_ms: chrono::Utc::now().timestamp_millis(),
    };
    h.inner.update.journal(&operation).unwrap();
    let before = std::fs::read(h.inner.update.operation_path()).unwrap();
    let error = h.recover_cursor_update_locked(false).await.unwrap_err();
    assert!(error.to_string().contains("confirm recovery"), "{error}");
    assert_eq!(
        std::fs::read(h.inner.update.operation_path()).unwrap(),
        before
    );
    assert_eq!(std::fs::read(app.join("../../Cursor.exe")).unwrap(), pe);
    assert!(!dir.path().join("data/native").exists());
    assert!(!h.inner.update.root.join("packages").exists());
}

#[cfg(windows)]
#[tokio::test]
async fn failed_new_preflight_leaves_running_cursor_and_recovery_journal_intact() {
    let dir = tempfile::tempdir().unwrap();
    let h = harness(dir.path()).await;
    let app = h.inner.native.app_path();
    let prepared = prepared();
    std::fs::create_dir_all(app).unwrap();
    let product = serde_json::json!({
        "nameShort": "Cursor", "target": "user", "quality": "stable",
        "version": prepared.check.version, "commit": prepared.check.commit,
    });
    std::fs::write(app.join("product.json"), product.to_string()).unwrap();

    // This x64 fixture accepts WM_CLOSE but never displays its window.
    let executable = dir.path().join("cursor").join("Cursor.exe");
    let source = dir.path().join("window.cs");
    std::fs::write(&source, include_str!("fixtures/window.cs")).unwrap();
    let compiler = PathBuf::from(std::env::var_os("WINDIR").unwrap())
        .join("Microsoft.NET/Framework64/v4.0.30319/csc.exe");
    let mut compile = tokio::process::Command::new(compiler);
    windows::hide(&mut compile);
    assert!(compile
        .args(["/nologo", "/target:winexe", "/platform:x64"])
        .arg(format!("/out:{}", executable.display()))
        .arg(&source)
        .status()
        .await
        .unwrap()
        .success());
    let ready = dir.path().join("window.ready");
    let mut command = tokio::process::Command::new(&executable);
    windows::hide(&mut command);
    let mut child = command
        .arg("accept")
        .arg(&ready)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !ready.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();

    // The target is already installed, but refreshed evidence still requires
    // the original official package and that file has disappeared.
    let operation = Operation {
        phase: Phase::Patching,
        old_version: "3.27.14".into(),
        prepared,
        launch: windows::Launch::default(),
        installer_pid: None,
        installer_started_ms: chrono::Utc::now().timestamp_millis(),
    };
    h.inner.update.journal(&operation).unwrap();
    let journal = std::fs::read(h.inner.update.operation_path()).unwrap();
    let error = h.recover_cursor_update_locked(true).await.unwrap_err();
    assert_eq!(
        journal,
        std::fs::read(h.inner.update.operation_path()).unwrap()
    );
    assert!(
        child.try_wait().unwrap().is_none(),
        "recovery closed Cursor before the new preflight passed"
    );
    assert!(
        error.to_string().contains("checked Cursor installer"),
        "{error}"
    );
    child.kill().await.unwrap();
    child.wait().await.unwrap();
}

#[test]
fn product_inspection_classifies_unsupported_installations() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("cursor/resources/app");
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::NotFound
    );

    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("product.json"), "{broken").unwrap();
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::Invalid
    );

    std::fs::write(
        app.join("product.json"),
        serde_json::json!({
            "nameShort": "Cursor", "target": "system", "quality": "stable",
            "version": "3.32.24", "commit": "fixture"
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::Edition
    );

    std::fs::write(
        app.join("product.json"),
        serde_json::json!({
            "nameShort": "Cursor", "target": "user", "quality": "stable",
            "version": "3.32.24", "commit": "fixture"
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::NotFound
    );

    let executable = app.join("../../Cursor.exe");
    std::fs::write(&executable, b"not-a-pe").unwrap();
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::Invalid
    );

    let mut arm64_pe = [0_u8; 70];
    arm64_pe[..2].copy_from_slice(b"MZ");
    arm64_pe[60..64].copy_from_slice(&64_u32.to_le_bytes());
    arm64_pe[64..68].copy_from_slice(b"PE\0\0");
    arm64_pe[68..70].copy_from_slice(&0xaa64_u16.to_le_bytes());
    std::fs::write(&executable, arm64_pe).unwrap();
    assert_eq!(
        package::Product::inspect(&app).unwrap_err().kind,
        UnsupportedKind::Architecture
    );

    arm64_pe[68..70].copy_from_slice(&0x8664_u16.to_le_bytes());
    std::fs::write(&executable, arm64_pe).unwrap();
    assert_eq!(package::Product::inspect(&app).unwrap().version, "3.32.24");
}

#[tokio::test]
async fn cached_installer_redownloads_once_only_when_embedded_version_mismatches() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let installer = dir.path().join("installer.exe");
    let expected = prepared().check;

    // 1) A cached installer with a mismatched embedded version is deleted and re-downloaded once.
    std::fs::write(&installer, b"stale-signed-package").unwrap();
    let downloads = AtomicUsize::new(0);
    let preflights = AtomicUsize::new(0);
    let (sha256, check) = prepare::resolve_preflight(
        &installer,
        Some("old-hash".into()),
        || {
            let count = downloads.fetch_add(1, Ordering::SeqCst);
            let path = installer.clone();
            async move {
                assert_eq!(count, 0);
                assert!(!path.exists(), "stale cached package must be removed before re-download");
                std::fs::write(&path, b"fixed-signed-package").unwrap();
                Ok("new-hash".into())
            }
        },
        || {
            let attempt = preflights.fetch_add(1, Ordering::SeqCst);
            let expected = expected.clone();
            async move {
                if attempt == 0 {
                    Err(prepare::PreflightError::VersionMismatch(Error::Config(
                        "Official update advertised Cursor 77.1.2 but the signed package contains 77.1.1".into(),
                    )))
                } else {
                    Ok(expected)
                }
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(sha256, "new-hash");
    assert_eq!(check.version, expected.version);
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert_eq!(preflights.load(Ordering::SeqCst), 2);
    assert_eq!(std::fs::read(&installer).unwrap(), b"fixed-signed-package");

    // 2) If the re-downloaded package still mismatches, remove it without retrying again.
    let downloads = AtomicUsize::new(0);
    let error = prepare::resolve_preflight(
        &installer,
        Some("stale-hash".into()),
        || {
            downloads.fetch_add(1, Ordering::SeqCst);
            let path = installer.clone();
            async move {
                std::fs::write(&path, b"still-wrong-package").unwrap();
                Ok("wrong-hash".into())
            }
        },
        || async {
            Err(prepare::PreflightError::VersionMismatch(Error::Config(
                "version mismatch".into(),
            )))
        },
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("version mismatch"));
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert!(
        !installer.exists(),
        "mismatched installer must not stay cached"
    );

    // 3) A fresh download with a mismatched embedded version is removed immediately.
    let downloads = AtomicUsize::new(0);
    let error = prepare::resolve_preflight(
        &installer,
        None,
        || {
            downloads.fetch_add(1, Ordering::SeqCst);
            let path = installer.clone();
            async move {
                std::fs::write(&path, b"fresh-wrong-package").unwrap();
                Ok("wrong-hash".into())
            }
        },
        || async {
            Err(prepare::PreflightError::VersionMismatch(Error::Config(
                "fresh version mismatch".into(),
            )))
        },
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("fresh version mismatch"));
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert!(
        !installer.exists(),
        "mismatched fresh download must be removed"
    );

    // 4) Cancellation or structural incompatibility keeps the verified cache without re-downloading.
    for failure in [
        Error::Cancelled,
        Error::Config("native compatibility preflight failed".into()),
    ] {
        std::fs::write(&installer, b"verified-package").unwrap();
        let downloads = AtomicUsize::new(0);
        let err = prepare::resolve_preflight(
            &installer,
            Some("verified-hash".into()),
            || {
                downloads.fetch_add(1, Ordering::SeqCst);
                async { Ok("unexpected".into()) }
            },
            || {
                let failure = match &failure {
                    Error::Cancelled => Error::Cancelled,
                    other => Error::Config(other.to_string()),
                };
                async move { Err(prepare::PreflightError::Other(failure)) }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(downloads.load(Ordering::SeqCst), 0);
        assert!(installer.exists(), "cache must remain intact on {err}");
    }
}
