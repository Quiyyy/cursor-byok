//! An adapter switch must wait for the end of the response, not just headers.
use super::{CursorHarness, NativeAgent};
use axum::{
    body::{Body, Bytes, HttpBody},
    extract::{Request, State},
    http::Method,
    middleware::{from_fn_with_state, Next},
    response::Response,
    Router,
};
use hudsucker::hyper::body::{Frame, SizeHint};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

impl CursorHarness {
    pub(crate) fn track_cursor_requests(&self, router: Router) -> Router {
        track(router, self.native_agent(), self.service().traffic.clone())
    }
}

fn track(router: Router, native: NativeAgent, traffic: Arc<RwLock<()>>) -> Router {
    router.layer(from_fn_with_state((native, traffic), hold_request))
}

async fn hold_request(
    State((native, traffic)): State<(NativeAgent, Arc<RwLock<()>>)>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let uses_adapter = path.starts_with("/__byok-native__/")
        || (request.method() == Method::POST
            && (crate::cursor::model_rpc::BUILTIN
                .iter()
                .any(|(known, _)| *known == path)
                || native.model_rpc_alias(path).is_some()));
    if !uses_adapter {
        return next.run(request).await;
    }
    // Acquire exactly once, before resolving the route's process and snapshot.
    // Cancellation drops the permit whether the handler or its body is pending.
    let permit = traffic.read_owned().await;
    next.run(request).await.map(|body| {
        if body.is_end_stream() {
            body
        } else {
            Body::new(InFlight {
                body,
                permit: Some(permit),
            })
        }
    })
}

// Keep the underlying body's framing, trailers, size hint and backpressure.
struct InFlight {
    body: Body,
    permit: Option<OwnedRwLockReadGuard<()>>,
}

impl HttpBody for InFlight {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let frame = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) || self.body.is_end_stream() {
            self.permit.take();
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, routing::post};
    use futures_util::{poll, StreamExt};
    use std::{convert::Infallible, time::Duration};
    use tower::ServiceExt;

    const CHAT: &str = "/__byok-native__/models/byok:example/v1/chat/completions";

    fn post_to(path: &str) -> Request {
        Request::post(path).body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn switch_waits_for_the_last_chunk_and_queues_only_adapter_calls() {
        let dir = tempfile::tempdir().unwrap();
        let traffic = Arc::new(RwLock::new(()));
        let router = track(
            Router::new()
                .route(
                    CHAT,
                    post(|| async {
                        Body::from_stream(async_stream::stream! {
                            yield Ok::<_, Infallible>(Bytes::from_static(b"first"));
                            yield Ok(Bytes::from_static(b"last"));
                        })
                    }),
                )
                .fallback(|| async { "ok" }),
            NativeAgent::for_test(dir.path()),
            traffic.clone(),
        );
        let response = router.clone().oneshot(post_to(CHAT)).await.unwrap();
        let mut stream = response.into_body().into_data_stream();
        assert_eq!(stream.next().await.unwrap().unwrap(), "first");
        let mut switching = std::pin::pin!(traffic.write());
        assert!(poll!(&mut switching).is_pending());
        let mut exchange = std::pin::pin!(router
            .clone()
            .oneshot(post_to("/__byok-native__/models/byok:example/exchange")));
        assert!(poll!(&mut exchange).is_pending());
        assert_eq!(stream.next().await.unwrap().unwrap(), "last");
        assert!(stream.next().await.is_none());
        let switch = switching.await;
        assert!(poll!(&mut exchange).is_pending());
        let mut menu = std::pin::pin!(router
            .clone()
            .oneshot(post_to("/aiserver.v1.AiService/AvailableModels")));
        assert!(poll!(&mut menu).is_pending());
        for path in [
            "/__byok-api__/api/harness/cursor/service",
            "/__byok-api__/api/llm-calls/events",
            "/byok/v1/chat/completions",
            "/agent.v1.AgentService/RunSSE",
        ] {
            let response = tokio::time::timeout(
                Duration::from_secs(1),
                router.clone().oneshot(post_to(path)),
            )
            .await
            .expect("unrelated request waited for adapter switch")
            .unwrap();
            assert_eq!(to_bytes(response.into_body(), 8).await.unwrap(), "ok");
        }
        drop(switch);
        assert!(exchange.await.unwrap().status().is_success());
        assert!(menu.await.unwrap().status().is_success());
    }

    #[tokio::test]
    async fn dropping_a_native_response_releases_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        let traffic = Arc::new(RwLock::new(()));
        let router = track(
            Router::new().fallback(|| async {
                Body::from_stream(futures_util::stream::pending::<Result<Bytes, Infallible>>())
            }),
            NativeAgent::for_test(dir.path()),
            traffic.clone(),
        );
        let request = Request::get("/__byok-native__/models/byok:example/v1/models")
            .body(Body::empty())
            .unwrap();
        let response = router.oneshot(request).await.unwrap();
        assert!(traffic.try_write().is_err());
        drop(response);
        assert!(traffic.try_write().is_ok());
    }
}
