use super::*;

#[tokio::test]
async fn retiring_a_gateway_selection_cannot_enable_native_installation() {
    let temp = tempfile::tempdir().unwrap();
    let host = ServiceHost::new(temp.path().join("service"));
    let store = crate::store::Store::connect(&format!(
        "sqlite://{}",
        temp.path().join("test.db").display()
    ))
    .await
    .unwrap();
    store.set_cursor_takeover_enabled(true).await.unwrap();
    let saved = json!({"plan":{"version":2,"binding":"native","hostResources":[]},"sources":{"service.mjs":"previous"},"native_aliases":null}).to_string();
    atomic_file(&host.selection_file(), saved.as_bytes()).unwrap();
    atomic_file(&host.workspace().join(ENTRY), b"current draft").unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let exclusive = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(host.selection_file())
            .unwrap();
        assert!(host.load_on_startup(&store).await.unwrap().is_none());
        assert!(!store.cursor_takeover_enabled().await.unwrap());
        assert!(host.selected().is_err());
        drop(exclusive);
        store.set_cursor_takeover_enabled(true).await.unwrap();

        // Permit reads but deny renames, as when another process holds the file.
        let lock = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(host.selection_file())
            .unwrap();
        assert!(host.load_on_startup(&store).await.unwrap().is_none());
        assert!(!store.cursor_takeover_enabled().await.unwrap());
        assert!(Selection::load(&host.root).unwrap().is_none());
        drop(lock);
        // Releasing the lock alone must not let a reset or save discard the snapshot.
        let native = NativeAgent::in_directory(temp.path().join("app"), temp.path().to_owned());
        assert!(host.selected().is_err());
        assert!(host.restore_default(&native).is_err());
        let mut choice = builtin();
        choice.sources.insert(ENTRY.into(), "// new".into());
        assert!(host.save_verified(&native, &choice).is_err());
        assert_eq!(fs::read_to_string(host.selection_file()).unwrap(), saved);
    }
    assert!(host.load_on_startup(&store).await.unwrap().is_none());
    assert!(!store.cursor_takeover_enabled().await.unwrap());
    assert!(!host.selection_file().exists());
    assert_eq!(
        fs::read_to_string(host.workspace().join(ENTRY)).unwrap(),
        "current draft"
    );
    assert!(fs::read_dir(&host.root)
        .unwrap()
        .flatten()
        .any(|f| fs::read_to_string(f.path()).ok().as_ref() == Some(&saved)));
}

#[tokio::test]
async fn invalid_saved_adapter_disables_only_takeover_and_preserves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let host = ServiceHost::new(dir.path().join("service"));
    let native = NativeAgent::in_directory(dir.path().join("app"), dir.path().to_owned());
    let store = crate::store::Store::connect(&format!(
        "sqlite://{}",
        dir.path().join("test.db").display()
    ))
    .await
    .unwrap();
    for bytes in [
        "{",
        r#"{"sources":{},"native_aliases":{}}"#,
        r#"{"sources":{"service.mjs":"user"},"native_aliases":null}"#,
    ] {
        store.set_cursor_takeover_enabled(true).await.unwrap();
        atomic_file(&host.selection_file(), bytes.as_bytes()).unwrap();
        assert!(host.load_on_startup(&store).await.unwrap().is_none());
        assert!(!store.cursor_takeover_enabled().await.unwrap());
        assert!(host.selected().is_err());
        assert!(host.restore_default(&native).is_err());
        let mut candidate = builtin();
        candidate.sources.insert(ENTRY.into(), "// custom".into());
        assert!(host.save_verified(&native, &candidate).is_err());
        assert_eq!(fs::read_to_string(host.selection_file()).unwrap(), bytes);
    }
}

#[tokio::test]
async fn managed_check_requires_the_actual_model_selection_contract() {
    let temp = tempfile::tempdir().unwrap();
    let service = ServiceHost::new(temp.path().join("service"));
    let mut draft = default_sources();
    let renamed = draft[ENTRY].replace("=== 'select'", "=== 'choose'");
    draft.insert(ENTRY.into(), renamed);
    let error = service
        .preflight_package(temp.path(), &draft)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("Unsupported model negotiation"),
        "{error}"
    );
    assert!(!service.running());
}
#[test]
fn reset_preserves_edits_and_unmodified_sources_follow_packaged_updates() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("native");
    let native = NativeAgent::in_directory(temp.path().join("app"), data.clone());
    let service = ServiceHost::new(native.service_directory());
    let dir = service.materialize(&native).unwrap();
    assert_eq!(service.draft().unwrap(), default_sources());
    let local_sources = {
        fs::write(dir.join("model-picker.mjs"), "// revised model picker").unwrap();
        service.draft().unwrap()
    };
    let choice = |sources| Selection {
        driver: None,
        sources,
        native_aliases: Default::default(),
    };
    service
        .save_verified(&native, &choice(local_sources.clone()))
        .unwrap();
    let reopened = ServiceHost::new(native.service_directory());
    assert!(reopened.selection_file().is_file());
    assert_eq!(
        Selection::load(&reopened.root).unwrap().unwrap().sources,
        local_sources
    );
    fs::write(dir.join("model-picker.mjs"), "// next draft").unwrap();
    reopened.restore_default(&native).unwrap();
    assert!(!reopened.selection_file().is_file());
    assert_eq!(
        fs::read_to_string(dir.join("model-picker.mjs")).unwrap(),
        "// next draft"
    );
    // Applying unchanged sources follows this and future packages instead of pinning a snapshot.
    reopened
        .save_verified(&native, &choice(local_sources))
        .unwrap();
    fs::write(
        dir.join("model-picker.mjs"),
        &default_sources()["model-picker.mjs"],
    )
    .unwrap();
    reopened
        .save_verified(&native, &choice(reopened.draft().unwrap()))
        .unwrap();
    assert!(!reopened.selection_file().exists());
}
#[test]
fn explicit_reset_preserves_source_even_if_the_driver_cache_is_lost() {
    let temp = tempfile::tempdir().unwrap();
    let native = NativeAgent::in_directory(temp.path().join("cursor"), temp.path().join("data"));
    let service = ServiceHost::new(native.service_directory());
    let mut choice = builtin();
    choice
        .sources
        .insert(ENTRY.into(), "// user's saved service".into());
    choice.driver = Some(ReleaseRef {
        version: semver::Version::new(1, 2, 3),
        sha256: "1".repeat(64),
    });
    service.save_verified(&native, &choice).unwrap();
    assert!(service.materialize(&native).is_err());
    service.restore_default(&native).unwrap();
    assert!(!service.selection_file().is_file());
    assert_eq!(
        fs::read_to_string(service.workspace().join(ENTRY)).unwrap(),
        "// user's saved service"
    );
}
