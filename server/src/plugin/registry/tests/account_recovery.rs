use super::*;
use serde_json::json;

#[tokio::test]
#[ignore = "requires DENO_TEST_EXECUTABLE"]
async fn device_reauthorization_only_updates_the_chosen_account() {
    let (_root, registry, _store, _provider) = invocation_fixture().await;
    let entry = registry.inner.entries.read().await.as_ref().unwrap()[0].clone();
    std::fs::write(&entry.entry, r#"
        import {defineProviderPlugin} from 'cursor-byok:plugin';
        const login = key => ({id:key,type:'oauth2.0',displayName:key,
          begin:async()=>({session:{},userCode:'TEST',verificationUrl:'https://example.test',expiresAtMs:Date.now()+60000,pollIntervalMs:1000}),
          poll:async()=>({status:'completed',resources:[{key,privateData:{token:'replacement'}}]})});
        defineProviderPlugin({providers:[{id:'fake',displayName:'test',providerType:'test',resourceType:'account',invoke:async()=>({status:'completed'})}],
          resources:[{type:'account',displayName:'test',present:r=>({displayName:r.key}),add:[login('one'),login('other')]}]});
    "#).unwrap();
    let entry = super::super::super::catalog::load_plugin(
        &entry.directory,
        registry.inner.catalog.loader(),
        &registry.executable().unwrap(),
        "0.1.7",
    )
    .await
    .unwrap();
    *registry.inner.entries.write().await = Some(vec![entry]);
    let target = registry
        .select_resource("dev.refresh", "account")
        .await
        .unwrap();
    let login = |method: &'static str| {
        let registry = &registry;
        let id = &target.id;
        async move {
            let begun = registry
                .oauth_begin("dev.refresh", "account", method, Some(id))
                .await
                .unwrap();
            registry
                .inner
                .oauth_sessions
                .lock()
                .await
                .get_mut(&begun.session_id)
                .unwrap()
                .next_poll_at_ms = 0;
            registry.oauth_poll(&begun.session_id).await.unwrap()
        }
    };
    assert!(matches!(
        login("other").await,
        OAuthPollResponse::Failed { .. }
    ));
    let unchanged = registry
        .inner
        .state
        .resources("dev.refresh", "account")
        .await
        .unwrap();
    assert_eq!(unchanged.len(), 1);
    assert_eq!(unchanged[0].private_data, target.private_data);
    assert!(matches!(
        login("one").await,
        OAuthPollResponse::Completed {
            added: 0,
            updated: 1,
            ..
        }
    ));
    let saved = registry
        .inner
        .state
        .resources("dev.refresh", "account")
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, target.id);
    assert_eq!(saved[0].created_at_ms, target.created_at_ms);
    assert_eq!(saved[0].private_data["token"], "replacement");
    stop_workers(&registry).await;
}

#[tokio::test]
#[ignore = "requires DENO_TEST_EXECUTABLE"]
async fn management_401_renews_once_and_preserves_models_on_failure() {
    let (_root, registry, _store, _provider) = invocation_fixture().await;
    let old = registry.inner.entries.read().await.as_ref().unwrap()[0].clone();
    std::fs::write(&old.entry, r#"
        import {defineProviderPlugin} from 'cursor-byok:plugin';
        import {ResourceAuthError} from 'cursor-byok:resource';
        const check = r => {
          if (r.privateData.token !== 'new' || r.privateData.revoked)
            throw new ResourceAuthError('Access token rejected');
        };
        defineProviderPlugin({
          providers:[{id:'fake',displayName:'test',providerType:'test',resourceType:'account',
            invoke:async()=>({status:'completed'}), models:{list:async({resource})=>{
              check(resource);return [{id:'example',displayName:'Example'}];
            }}}],
          resources:[{type:'account',displayName:'test',present:r=>({displayName:r.key}),
            prepare:async(r,rejected)=>rejected ? {privateData:{...r.privateData,token:'new',rotations:(r.privateData.rotations??0)+1},state:{status:'ready'}} : null,
            refresh:async r=>{check(r);return {privateData:{...r.privateData,quota:42},state:{status:'ready'}};}
          }]
        });
    "#).unwrap();
    let exe = registry.executable().unwrap();
    let entry = super::super::super::catalog::load_plugin(
        &old.directory,
        registry.inner.catalog.loader(),
        &exe,
        "0.1.7",
    )
    .await
    .unwrap();
    *registry.inner.entries.write().await = Some(vec![entry.clone()]);
    let target = registry
        .select_resource("dev.refresh", "account")
        .await
        .unwrap();
    registry
        .refresh_resource("dev.refresh", "account", &target.id)
        .await
        .unwrap();
    let saved = registry
        .find_record("dev.refresh", "account", &target.id)
        .await
        .unwrap();
    assert_eq!(saved.private_data["rotations"], 1);
    assert_eq!(saved.private_data["quota"], 42);

    let set_token = |revoked| {
        registry.inner.state.apply_patch(
            "dev.refresh",
            "account",
            &target.id,
            ResourcePatch {
                private_data: Some(json!({"token":"expired","revoked":revoked})),
                state: None,
            },
        )
    };
    let provider = &entry.definition.providers[0];
    set_token(false).await.unwrap();
    assert_eq!(
        registry
            .sync_provider_models(&entry, &exe, provider)
            .await
            .unwrap(),
        1
    );
    let saved = registry
        .find_record("dev.refresh", "account", &target.id)
        .await
        .unwrap();
    assert_eq!(saved.private_data["rotations"], 1);

    set_token(true).await.unwrap();
    assert!(registry
        .sync_provider_models(&entry, &exe, provider)
        .await
        .is_err());
    let saved = registry
        .find_record("dev.refresh", "account", &target.id)
        .await
        .unwrap();
    assert_eq!(saved.private_data["rotations"], 1);
    assert_eq!(
        registry
            .inner
            .state
            .models("dev.refresh", "fake")
            .await
            .unwrap()[0]
            .id,
        "example"
    );
    set_token(true).await.unwrap();
    assert!(registry
        .refresh_resource("dev.refresh", "account", &target.id)
        .await
        .is_err());
    assert_eq!(
        registry
            .find_record("dev.refresh", "account", &target.id)
            .await
            .unwrap()
            .private_data["rotations"],
        1
    );
    stop_workers(&registry).await;
}

#[tokio::test]
#[ignore = "requires DENO_TEST_EXECUTABLE"]
async fn a_provider_report_waits_for_an_in_flight_rotation() {
    let (_root, registry, entry, exe, record) = fixture().await;
    // Hold the account lock as the host does between a token exchange and its disk commit.
    let lock = registry
        .preparation_lock("dev.refresh", "account", &record.id)
        .await;
    let guard = lock.lock().await;
    let late = registry.apply_provider_patch(
        "dev.refresh",
        "account",
        &record,
        ResourcePatch {
            private_data: Some(json!({"token":"expired","quota":0})),
            state: None,
        },
    );
    tokio::pin!(late);
    assert!(tokio::time::timeout(Duration::from_millis(50), &mut late)
        .await
        .is_err());
    let rotated = registry.worker(&entry,&exe).await.invoke("resource.prepare",
        json!({"resourceType":"account","resource":record.snapshot("account"),"rejectedResource":null}),CancellationToken::new()).await.unwrap();
    assert!(registry
        .inner
        .state
        .apply_patch_if_current(
            "dev.refresh",
            "account",
            &record,
            serde_json::from_value(rotated).unwrap()
        )
        .await
        .unwrap());
    drop(guard);
    late.await.unwrap();
    assert_eq!(
        registry
            .find_record("dev.refresh", "account", &record.id)
            .await
            .unwrap()
            .private_data["refreshToken"],
        "rotated-1"
    );
    stop_workers(&registry).await;
}
