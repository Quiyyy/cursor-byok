use super::*;
use crate::provider::Provider;
use futures_util::StreamExt;

pub(super) async fn install_worker(
    registry: &PluginRegistry,
    entry: &PluginEntry,
    executable: &Path,
    timeout: Duration,
) -> Arc<PluginWorker> {
    let worker = Arc::new(PluginWorker::with_idle_timeout(
        entry,
        executable.to_owned(),
        registry.inner.catalog.loader().clone(),
        registry.inner.clients.clone(),
        timeout,
    ));
    assert!(registry
        .inner
        .workers
        .lock()
        .await
        .insert(entry.manifest.id.clone(), worker.clone())
        .is_none());
    worker
}

pub(super) async fn wait_for_exit(worker: &PluginWorker) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while worker.process_id().await.is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("idle worker was not reclaimed");
}

#[tokio::test]
#[ignore = "requires DENO_TEST_EXECUTABLE"]
async fn a_silent_model_stream_survives_idle_timeout_then_restarts_after_cancellation() {
    let (_root, registry, _store, provider) = invocation_fixture().await;
    let entry = registry.inner.entries.read().await.as_ref().unwrap()[0].clone();
    let idle_time = Duration::from_millis(100);
    let worker = install_worker(
        &registry,
        &entry,
        &registry.executable().unwrap(),
        idle_time,
    )
    .await;
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(invocation("wait"), cancel.clone());
    loop {
        if matches!(stream.next().await.unwrap().unwrap(), ModelEvent::TextDelta(text) if text=="waiting")
        {
            break;
        }
    }
    let pid = worker.process_id().await.unwrap();
    worker
        .invoke(
            "resource.present",
            serde_json::json!({"resourceType":"account","resources":[]}),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(idle_time * 3).await;
    assert_eq!(worker.process_id().await, Some(pid));
    cancel.cancel();
    drop(stream);
    wait_for_exit(&worker).await;
    let mut next = provider.stream(invocation("retry"), CancellationToken::new());
    let mut text = String::new();
    while let Some(item) = next.next().await {
        if let ModelEvent::TextDelta(delta) = item.unwrap() {
            text.push_str(&delta);
        }
    }
    assert_eq!(text, "fresh:calls=2:aborted=0");
    wait_for_exit(&worker).await;
}
