//! Configures the local application proxy.
use axum::response::IntoResponse;
use futures_util::{Stream, StreamExt};
use std::{net::SocketAddr, pin::Pin, sync::Arc};

use hudsucker::{
    certificate_authority::RcgenAuthority,
    hyper::{Request, Uri},
    rustls::crypto::aws_lc_rs,
    Body, HttpContext, HttpHandler, Proxy, RequestOrResponse,
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

use parking_lot::RwLock;

use crate::{
    api::cursor::proxy::{self as forwarding, CursorProxy, TRACE_ID_HEADER, UPSTREAM_URL_HEADER},
    cursor::services::tab::is_tab_path,
    store::TabMode,
    Error, Result,
};

use super::ca::LoadedCa;

#[derive(Default)]
pub struct ProxyRuntime {
    url: Option<String>,
    port: Option<u16>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl ProxyRuntime {
    pub fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }
    pub fn url(&self) -> Option<String> {
        self.running().then(|| self.url.clone()).flatten()
    }
    pub fn port(&self) -> Option<u16> {
        if self.running() {
            self.port
        } else {
            None
        }
    }

    pub(super) async fn start(
        &mut self,
        backend: SocketAddr,
        ca: LoadedCa,
        requested_port: u16,
        tab_mode: Arc<RwLock<TabMode>>,
        upstream: CursorProxy,
        native: super::NativeAgent,
    ) -> Result<(String, u16)> {
        if let Some(url) = self.url() {
            return Ok((url, self.port.unwrap_or_default()));
        }
        let listener = bind_proxy_listener(requested_port).await?;
        let address = listener.local_addr()?;
        let (stop, done) = oneshot::channel();
        let authority = RcgenAuthority::new(ca.issuer, 1_000, aws_lc_rs::default_provider());
        let proxy = Proxy::builder()
            .with_listener(listener)
            .with_ca(authority)
            .with_rustls_connector(aws_lc_rs::default_provider())
            .with_http_handler(CursorRelay {
                backend,
                native,
                tab_mode,
                upstream,
            })
            .with_graceful_shutdown(async move {
                let _ = done.await;
            })
            .build()
            .map_err(|error| Error::Store(format!("build Cursor proxy: {error}")))?;
        self.stop = Some(stop);
        self.url = Some(format!("http://{address}"));
        self.port = Some(address.port());
        self.task = Some(tokio::spawn(async move {
            if let Err(error) = proxy.start().await {
                tracing::error!(%error, "Cursor proxy stopped unexpectedly");
            }
        }));
        Ok((self.url.clone().unwrap(), address.port()))
    }

    pub async fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), task).await;
        }
        self.url = None;
        self.port = None;
    }
}

async fn bind_proxy_listener(requested_port: u16) -> Result<TcpListener> {
    let requested = SocketAddr::from(([127, 0, 0, 1], requested_port));
    match TcpListener::bind(requested).await {
        Ok(listener) => Ok(listener),
        Err(error) if requested_port != 0 => {
            tracing::warn!(%requested, %error, "configured proxy port unavailable; selecting a random port");
            Ok(TcpListener::bind("127.0.0.1:0").await?)
        }
        Err(error) => Err(error.into()),
    }
}

#[derive(Clone)]
struct CursorRelay {
    native: super::NativeAgent,
    backend: SocketAddr,
    tab_mode: Arc<RwLock<TabMode>>,
    upstream: CursorProxy,
}

impl HttpHandler for CursorRelay {
    async fn handle_request(
        &mut self,
        ctx: &HttpContext,
        mut request: Request<Body>,
    ) -> RequestOrResponse {
        let original = request.uri().clone();
        if request.method() == hudsucker::hyper::Method::CONNECT
            || !is_cursor_host(original.host().unwrap_or_default())
        {
            return request.into();
        }
        // WebSocket upgrades stay with the proxy's existing upgrade handler.
        if request
            .headers()
            .contains_key(hudsucker::hyper::header::UPGRADE)
        {
            return request.into();
        }
        let id = uuid::Uuid::new_v4();
        let locally_routed = should_route_locally(original.path(), *self.tab_mode.read())
            || (request.method() == hudsucker::hyper::Method::POST
                && self.native.model_rpc_alias(original.path()).is_some());
        tracing::info!(request_id = %id, method = %request.method(), host = original.host().unwrap_or_default(),
            path = original.path(), client_addr = %ctx.client_addr,
            route = if locally_routed { "local" } else { "upstream" }, "Cursor HTTPS proxy request received");
        request.headers_mut().insert(
            TRACE_ID_HEADER,
            id.to_string().parse().expect("UUID is a valid header"),
        );
        if let Ok(value) = original.to_string().parse() {
            request.headers_mut().insert(UPSTREAM_URL_HEADER, value);
        }
        if locally_routed {
            let path = original
                .path_and_query()
                .map(|value| value.as_str())
                .unwrap_or("/");
            if let Ok(uri) = format!("http://{}{}", self.backend, path).parse::<Uri>() {
                *request.uri_mut() = uri;
            }
            return request.into();
        }
        // Keep official RPCs out of the management router. Share its configured
        // outbound transport instead of Hudsucker's independent, unbounded pool.
        let request = request.map(axum::body::Body::new);
        let response =
            forwarding::forward(axum::extract::Extension(self.upstream.clone()), request)
                .await
                .unwrap_or_else(IntoResponse::into_response);
        let (parts, body) = response.into_parts();
        let stream = parking_lot::Mutex::new(body.into_data_stream());
        let stream =
            futures_util::stream::poll_fn(move |cx| Pin::new(&mut *stream.lock()).poll_next(cx))
                .map(|result| result.map_err(std::io::Error::other));
        RequestOrResponse::Response(hudsucker::hyper::Response::from_parts(
            parts,
            Body::from_stream(stream),
        ))
    }

    async fn should_intercept_connect(
        &mut self,
        _ctx: &HttpContext,
        request: &Request<Body>,
    ) -> bool {
        request
            .uri()
            .authority()
            .is_some_and(|authority| is_cursor_host(authority.host()))
    }

    async fn should_intercept_tls(
        &mut self,
        _ctx: &HttpContext,
        hello: hudsucker::rustls::server::ClientHello<'_>,
    ) -> bool {
        hello.server_name().is_some_and(is_cursor_host)
    }
}

pub fn is_cursor_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(host.as_str(), "api2.cursor.sh" | "api3.cursor.sh") || host.ends_with(".cursor.sh")
}

fn is_local_path(path: &str) -> bool {
    crate::cursor::model_rpc::BUILTIN
        .iter()
        .any(|(known, _)| *known == path)
        || matches!(
            path,
            "/aiserver.v1.AiService/AvailableDocs"
                | "/aiserver.v1.DashboardService/GetEffectiveUserPlugins"
                | "/aiserver.v1.DashboardService/GetUserPrivacyMode"
                | "/agent.v1.AgentService/UpdateConversationMetadata"
                | "/aiserver.v1.AuthService/GetEmail"
                | "/aiserver.v1.AuthService/GetUserMeta"
                | "/aiserver.v1.DashboardService/GetMe"
                | "/aiserver.v1.DashboardService/GetTeams"
                | "/aiserver.v1.DashboardService/GetUserProfile"
                | "/aiserver.v1.DashboardService/GetCurrentPeriodUsage"
                | "/aiserver.v1.DashboardService/GetUsageLimitStatusAndActiveGrants"
                | "/aiserver.v1.AiService/WriteGitCommitMessage"
                | "/aiserver.v1.NetworkService/IsConnected"
                | "/auth/full_stripe_profile"
                | "/auth/stripe_profile"
        )
}

fn should_route_locally(path: &str, tab_mode: TabMode) -> bool {
    is_local_path(path) || (is_tab_path(path) && tab_mode == TabMode::Custom)
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod transport_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_uses_official_routes_by_default_and_local_forwarding_only_when_custom() {
        for path in crate::cursor::services::tab::TAB_PATHS {
            assert!(!should_route_locally(path, TabMode::default()));
            assert!(should_route_locally(path, TabMode::Custom));
        }
        for mode in [TabMode::Direct, TabMode::Custom] {
            assert!(!should_route_locally("/agent.v1.AgentService/RunSSE", mode));
        }
    }

    #[test]
    fn only_model_and_account_metadata_routes_stay_local() {
        for path in [
            "/aiserver.v1.AiService/AvailableDocs",
            "/aiserver.v1.AiService/GetDefaultModel",
            "/aiserver.v1.AiService/GetDefaultModelNudgeData",
            "/agent.v1.AgentService/GetNewChatNudgeParameterizedModelPicker",
            "/aiserver.v1.DashboardService/GetEffectiveUserPlugins",
            "/aiserver.v1.DashboardService/GetUserPrivacyMode",
            "/aiserver.v1.AuthService/GetUserMeta",
            "/agent.v1.AgentService/UpdateConversationMetadata",
            "/auth/full_stripe_profile",
            "/auth/stripe_profile",
        ] {
            assert!(is_local_path(path), "{path} must not reach Cursor upstream");
        }
    }
}
