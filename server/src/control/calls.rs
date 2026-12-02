//! Implements provider call inspection endpoints.
use std::{convert::Infallible, time::Duration};

use axum::{
    extract::{Path, Query, State},
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use crate::Result;

use super::ControlState;
use crate::{
    model::{LlmCallRequest, LlmCallResponseChunk, LlmCallSummary},
    Error,
};

const SSE_KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(25);

#[derive(Deserialize)]
pub struct CallQuery {
    #[serde(default = "default_limit")]
    limit: i64,
}

pub async fn list(
    State(service): State<ControlState>,
    Query(query): Query<CallQuery>,
) -> Result<Json<Vec<CallSummary>>> {
    Ok(Json(service.calls(query.limit).await?))
}

pub async fn events(
    State(service): State<ControlState>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
    let mut rx = service.store.subscribe_calls_changes();
    let shutdown = service.shutdown.clone();
    let stream = async_stream::stream! {
        if shutdown.is_cancelled() {
            return;
        }
        yield Ok(Event::default().comment("connected"));
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                message = rx.recv() => match message {
                    Ok(revision) => {
                        yield Ok(Event::default().event("calls").data(revision.to_string()));
                    }
                    Err(RecvError::Lagged(_)) => {
                        yield Ok(Event::default().event("calls").data("lagged"));
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_KEEP_ALIVE_INTERVAL)
            .text("keep-alive"),
    )
}

pub async fn detail(
    State(service): State<ControlState>,
    Path(call_id): Path<String>,
) -> Result<Json<CallDetail>> {
    Ok(Json(service.call(&call_id).await?))
}

fn default_limit() -> i64 {
    100
}
#[derive(Clone, Debug, Serialize)]
pub struct CallDetail {
    pub call: CallSummary,
    pub request: Option<LlmCallRequest>,
    pub response_chunks: Vec<LlmCallResponseChunk>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CallSummary {
    #[serde(flatten)]
    pub call: LlmCallSummary,
    pub source: CallSource,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallSource {
    NativeAgent,
    ExternalApi,
    Commit,
    ModelTest,
}

impl From<LlmCallSummary> for CallSummary {
    fn from(call: LlmCallSummary) -> Self {
        let source = if call.call_id.starts_with("external-api:") {
            CallSource::ExternalApi
        } else if call.call_id.starts_with("commit-message-") {
            CallSource::Commit
        } else if call.call_id.starts_with("model-test-") {
            CallSource::ModelTest
        } else {
            CallSource::NativeAgent
        };
        Self { call, source }
    }
}

impl ControlState {
    pub async fn calls(&self, limit: i64) -> Result<Vec<CallSummary>> {
        Ok(self
            .store
            .llm_calls(limit)
            .await?
            .into_iter()
            .map(CallSummary::from)
            .collect())
    }

    pub async fn call(&self, call_id: &str) -> Result<CallDetail> {
        let call = self
            .store
            .llm_call(call_id)
            .await?
            .ok_or_else(|| Error::RunNotFound(format!("call {call_id}")))?;
        Ok(CallDetail {
            call: call.into(),
            request: self.store.llm_call_request(call_id).await?,
            response_chunks: self.store.llm_call_chunks(call_id).await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use futures_util::StreamExt;
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt;

    use super::*;
    use crate::{
        control::api_router,
        local_app::CursorHarness,
        model::{NewLlmCall, ProviderType},
        network::NetworkClients,
        plugin::{PluginRegistry, PluginRuntime},
        provider::ProviderRouter,
        store::Store,
    };

    async fn test_control_state(
        shutdown: CancellationToken,
    ) -> (tempfile::TempDir, Store, ControlState) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();
        let runtime = PluginRuntime::in_directory(directory.path().join("runtime")).unwrap();
        let clients = NetworkClients::new(store.clone());
        let plugins = PluginRegistry::in_directory(
            clients.clone(),
            runtime.clone(),
            "test".into(),
            directory.path().join("plugins"),
        )
        .unwrap();
        let provider = Arc::new(ProviderRouter::new(
            store.clone(),
            plugins.clone(),
            clients.clone(),
            Duration::from_secs(10),
            Duration::from_secs(10),
        ));
        let harness = CursorHarness::new(store.clone(), clients.clone()).unwrap();
        let control =
            ControlState::new(store.clone(), provider, runtime, plugins, clients, harness)
                .with_shutdown(shutdown);
        (directory, store, control)
    }

    fn sample_call(call_id: &str) -> NewLlmCall {
        NewLlmCall {
            call_id: call_id.into(),
            run_id: "run-1".into(),
            conversation_id: "conv-1".into(),
            model_hash: "model-1".into(),
            provider_type: ProviderType::OpenAiResponses,
            provider_url: "http://127.0.0.1:1/v1".into(),
            request_type: ProviderType::OpenAiResponses,
            request_url: "http://127.0.0.1:1/v1/responses".into(),
            model_id: "gpt-test".into(),
            display_name: "GPT Test".into(),
            reasoning_effort: None,
            fast: false,
            message_count: 1,
            tool_count: 0,
            detailed: false,
        }
    }

    async fn next_sse_chunk(body: &mut axum::body::BodyDataStream) -> Option<String> {
        tokio::time::timeout(Duration::from_secs(2), body.next())
            .await
            .expect("timed out waiting for SSE chunk")
            .map(|chunk| String::from_utf8_lossy(&chunk.unwrap()).into_owned())
    }

    #[tokio::test]
    async fn sse_events_emit_on_call_lifecycle_and_terminate_on_shutdown() {
        let shutdown = CancellationToken::new();
        let (_dir, store, control) = test_control_state(shutdown.clone()).await;
        let router = api_router(control);

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/__byok-api__/api/llm-calls/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("text/event-stream")
        );

        let mut body = response.into_body().into_data_stream();
        let connected = next_sse_chunk(&mut body).await.unwrap();
        assert!(connected.contains(": connected"), "got: {connected:?}");

        store
            .start_llm_call(&sample_call("call-sse-1"))
            .await
            .unwrap();
        let started = next_sse_chunk(&mut body).await.unwrap();
        assert!(started.contains("event: calls"), "got: {started:?}");
        assert!(started.contains("data: 1"), "got: {started:?}");

        store
            .finish_llm_call("call-sse-1", "completed", Some("stop"), 25, None, None)
            .await
            .unwrap();
        let finished = next_sse_chunk(&mut body).await.unwrap();
        assert!(finished.contains("event: calls"), "got: {finished:?}");
        assert!(finished.contains("data: 2"), "got: {finished:?}");

        shutdown.cancel();
        assert!(next_sse_chunk(&mut body).await.is_none());
    }

    #[tokio::test]
    async fn sse_events_emit_lagged_notification_when_broadcast_overflows() {
        let shutdown = CancellationToken::new();
        let (_dir, store, control) = test_control_state(shutdown.clone()).await;
        let router = api_router(control);

        let response = router
            .oneshot(
                Request::builder()
                    .uri("/__byok-api__/api/llm-calls/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut body = response.into_body().into_data_stream();
        let _ = next_sse_chunk(&mut body).await.unwrap();

        for index in 0..80 {
            store
                .start_llm_call(&sample_call(&format!("call-lag-{index}")))
                .await
                .unwrap();
        }

        let lagged = next_sse_chunk(&mut body).await.unwrap();
        assert!(lagged.contains("event: calls"), "got: {lagged:?}");
        assert!(lagged.contains("data: lagged"), "got: {lagged:?}");

        shutdown.cancel();
        // Drain until stream closes cleanly.
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(chunk) = body.next().await {
                let _ = chunk.unwrap();
            }
        })
        .await
        .expect("lagged SSE stream did not terminate on shutdown");
    }
}
