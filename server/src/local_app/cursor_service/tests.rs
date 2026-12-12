use super::*;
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
fn resource_free_package_has_no_implicit_managed_adapter_or_extra_sources() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("native");
    let native = NativeAgent::in_directory(temp.path().join("absent"), data.clone());
    let host = ServiceHost::new(native.service_directory());
    let sources = Sources::from([(ENTRY.into(), "export function dispatch() {}".into())]);
    host.save_verified(
        &native,
        &Selection {
            sources: sources.clone(),
            driver: None,
            native_aliases: None,
            plan: serde_json::from_value(
                json!({"version":2,"binding":"native","hostResources":[]}),
            )
            .unwrap(),
        },
    )
    .unwrap();
    assert!(Selection::load_native(&host.root).unwrap().is_none());
    let dir = host.materialize(&native).unwrap();
    assert!(!dir.join("cursor-adapter.mjs").exists());
    assert_eq!(host.draft().unwrap(), sources);
    assert!(!host.needs_installation().unwrap());
}
#[test]
fn package_cannot_expand_declared_resources_after_reading_the_installation() {
    let managed = builtin().plan;
    let free =
        serde_json::from_value::<Plan>(json!({"version":2,"binding":"native","hostResources":[]}))
            .unwrap();
    let limited = Sources::from([(MANIFEST.into(), serde_json::to_string(&free).unwrap())]);
    for invalid in [
        json!({"version":1,"binding":"native"}),
        json!({"version":1,"binding":"native","hostResources":[]}),
        json!({"version":2,"binding":"native"}),
        json!({"version":2,"binding":"native","hostResources":["command"]}),
    ] {
        assert!(!serde_json::from_value::<Plan>(invalid).is_ok_and(|p| p.validate().is_ok()));
    }
    assert!(managed.clone().authorized(&limited).is_err());
    assert!(managed.authorized(&Sources::new()).is_err());
    assert!(free.clone().authorized(&default_sources()).is_ok());
    assert!(free.authorized(&Sources::new()).is_ok());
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
        plan: builtin().plan,
        native_aliases: Some(Default::default()),
    };
    service
        .save_verified(&native, &choice(local_sources.clone()))
        .unwrap();
    let reopened = ServiceHost::new(native.service_directory());
    assert!(reopened.selection_file().is_file());
    assert_eq!(
        Selection::load_native(&reopened.root)
            .unwrap()
            .unwrap()
            .sources,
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
    choice.native_aliases = Some(Default::default());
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
