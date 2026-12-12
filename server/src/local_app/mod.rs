//! Exposes the local desktop application integration.
mod account;
mod ca;
pub(crate) mod cursor_service;
mod native_agent;
#[cfg(all(test, windows))]
mod native_conversation_acceptance;
mod proxy;
mod settings;
pub mod update;
pub use native_agent::{AdapterStatus, NativeAgent};

use std::{net::SocketAddr, sync::Arc};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{
    store::{Store, TabMode, TabSettings},
    Error, Result,
};

use self::{ca::CaManager, proxy::ProxyRuntime};

pub(crate) fn proxy_host_allowed(host: &str) -> bool {
    proxy::is_cursor_host(host)
}

pub(crate) fn request_uses_local_cursor_token(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(account::is_local_cursor_authorization)
}

#[cfg(test)]
pub(crate) fn local_cursor_authorization() -> String {
    format!("Bearer {}", account::local_token().unwrap())
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaState {
    NotRequired,
    Missing,
    Untrusted,
    Ready,
    Invalid,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationState {
    Disabled,
    Enabled,
    Degraded,
}

#[derive(Clone, Debug, Serialize)]
pub struct CursorHarnessStatus {
    pub service_pid: Option<u32>,
    pub platform: &'static str,
    pub ca: CaState,
    pub configured_models: usize,
    pub enabled_models: usize,
    pub integration: IntegrationState,
    pub settings_applied: bool,
    pub proxy_url: Option<String>,
    pub ca_install_command: Option<String>,
    pub compatibility_error: Option<String>,
    pub capabilities: Option<native_agent::NativeCapabilities>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct SetEnabled {
    pub enabled: bool,
}

#[derive(Clone)]
pub struct CursorHarness {
    inner: Arc<Inner>,
}

struct Inner {
    service: std::sync::OnceLock<cursor_service::ServiceHost>,
    native: NativeAgent,
    store: Store,
    ca: CaManager,
    ca_initialization: Mutex<()>,
    lifecycle: Arc<Mutex<()>>,
    update: update::Runtime,
    backend_addr: RwLock<Option<SocketAddr>>,
    tab_mode: Arc<RwLock<TabMode>>,
    proxy: Mutex<ProxyRuntime>,
    clients: crate::network::NetworkClients,
}

impl CursorHarness {
    pub fn new(store: Store, clients: crate::network::NetworkClients) -> Result<Self> {
        Ok(Self {
            inner: Arc::new(Inner {
                service: Default::default(),
                native: NativeAgent::managed()?,
                store,
                ca: CaManager::managed()?,
                ca_initialization: Mutex::new(()),
                lifecycle: Arc::new(Mutex::new(())),
                update: update::Runtime::new(
                    crate::config::managed_data_dir()?.join("cursor-update"),
                ),
                backend_addr: RwLock::new(None),
                tab_mode: Arc::new(RwLock::new(TabMode::default())),
                proxy: Mutex::new(ProxyRuntime::default()),
                clients,
            }),
        })
    }

    pub fn set_backend_addr(&self, addr: SocketAddr) {
        *self.inner.backend_addr.write() = Some(addr);
        if self
            .inner
            .native
            .service_directory()
            .join("management-port")
            .exists()
        {
            if let Err(error) = self.publish_management_address() {
                tracing::warn!(%error, "Failed to refresh adapter command address");
            }
        }
    }

    pub fn native_agent(&self) -> NativeAgent {
        self.inner.native.clone()
    }

    pub async fn proxy_port(&self) -> Option<u16> {
        self.inner.proxy.lock().await.port()
    }

    pub async fn status(&self) -> Result<CursorHarnessStatus> {
        let _lifecycle = self.inner.lifecycle.lock().await;
        self.status_for_package().await
    }

    async fn status_for_package(&self) -> Result<CursorHarnessStatus> {
        let ca = if self.service().needs_installation()? {
            self.inner.ca.state()?
        } else {
            CaState::NotRequired
        };
        self.status_with_ca(ca).await
    }

    async fn status_with_ca(&self, ca: CaState) -> Result<CursorHarnessStatus> {
        let configured_models = self.inner.store.model_count().await?;
        let enabled_models = configured_models;
        let desired = self.inner.store.cursor_takeover_enabled().await?;
        let requires_managed_installation = !matches!(ca, CaState::NotRequired);
        let capabilities = if requires_managed_installation {
            self.inner.native.current_capabilities().await
        } else {
            None
        };
        let native_ready =
            self.service().running() && (!requires_managed_installation || capabilities.is_some());
        let compatibility_error = if self.inner.store.cursor_update_settings().await?.enabled {
            update::ensure_managed_installation(self.inner.native.app_path())
                .err()
                .map(|e| e.to_string())
        } else {
            None
        };
        let proxy = self.inner.proxy.lock().await;
        let proxy_url = proxy.url();
        let settings_applied = proxy_url
            .as_deref()
            .map(settings::settings_match)
            .transpose()?
            .unwrap_or(false);
        let integration = match (
            desired,
            proxy.running(),
            settings_applied,
            native_ready,
            matches!(ca, CaState::Ready),
        ) {
            (false, false, false, false, _) => IntegrationState::Disabled,
            (true, false, false, true, _) if !requires_managed_installation => {
                IntegrationState::Enabled
            }
            (true, true, true, true, true) if compatibility_error.is_none() => {
                IntegrationState::Enabled
            }
            _ => IntegrationState::Degraded,
        };
        Ok(CursorHarnessStatus {
            service_pid: self.service().pid(),
            platform: std::env::consts::OS,
            ca,
            configured_models,
            enabled_models,
            integration,
            settings_applied,
            proxy_url,
            ca_install_command: self.inner.ca.install_command(),
            compatibility_error,
            capabilities,
        })
    }

    pub async fn initialize_ca(&self) -> Result<CursorHarnessStatus> {
        let _initialization = self.inner.ca_initialization.lock().await;
        let manager = self.inner.ca.clone();
        tokio::task::spawn_blocking(move || manager.initialize_local())
            .await
            .map_err(|error| Error::Store(format!("CA initialization task failed: {error}")))??;
        self.status().await
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<CursorHarnessStatus> {
        let _lifecycle = self
            .inner
            .lifecycle
            .try_lock()
            .map_err(|_| Error::Busy("Cursor takeover or update is in progress".into()))?;
        self.inner.update.ensure_accepting()?;
        self.service()
            .retire_previous_registration(&self.inner.store)
            .await?;
        if enabled && self.inner.update.pending() {
            return Err(Error::Busy(
                "Recover the interrupted Cursor update first".into(),
            ));
        }
        if enabled {
            // Repeating an enable must not tear down a running session while a
            // validated replacement is waiting for the next start.
            if self.service().switch_in_progress() {
                return self.status_for_package().await;
            }
            if self.service().saved_change_waiting()?
                && self.inner.store.cursor_takeover_enabled().await?
            {
                let status = self.status_for_package().await?;
                if matches!(status.integration, IntegrationState::Enabled) {
                    return Ok(status);
                }
            }
            if let Err(error) = self.enable().await {
                let _ = self.inner.store.set_cursor_takeover_enabled(false).await;
                if let Err(cleanup) = self.disable_inner().await {
                    tracing::warn!(%cleanup, "failed to clean up unsuccessful Cursor takeover");
                }
                return Err(error);
            }
            if let Err(error) = self.inner.store.set_cursor_takeover_enabled(true).await {
                let _ = self.disable_inner().await;
                return Err(error);
            }
        } else {
            self.inner.store.set_cursor_takeover_enabled(false).await?;
            self.disable_inner().await?;
        }
        self.status_for_package().await
    }

    pub async fn set_tab_settings(&self, settings: TabSettings) -> Result<TabSettings> {
        let saved = self.inner.store.set_tab_settings(settings).await?;
        *self.inner.tab_mode.write() = saved.mode;
        Ok(saved)
    }

    async fn enable(&self) -> Result<()> {
        let backend_addr = self
            .inner
            .backend_addr
            .read()
            .ok_or_else(|| Error::Config("desktop management server is not ready".into()))?;
        if !self.service().running() {
            self.inner.native.reload_adapter()?;
        }
        let managed = self.inner.store.cursor_update_settings().await?.enabled;
        if !self.service().needs_installation()? {
            if managed {
                return Err(Error::Config(
                    "The package does not request managed Cursor installation".into(),
                ));
            }
            self.start_package().await?;
            return self.inner.native.write_connection(true, Some(backend_addr));
        }
        self.ensure_native_prerequisites(managed)?;
        self.start_native_runtime(backend_addr, managed).await?;
        self.enable_transport(backend_addr).await
    }

    fn ensure_native_prerequisites(&self, managed: bool) -> Result<()> {
        if managed {
            update::ensure_managed_installation(self.inner.native.app_path())?;
        }
        if !matches!(self.inner.ca.state()?, CaState::Ready) {
            return Err(Error::Config(
                "initialize and trust the CA before enabling Cursor".into(),
            ));
        }
        Ok(())
    }

    async fn start_package(&self) -> Result<()> {
        let already_running = self.service().running();
        self.service().start(&self.inner.native).await?;
        if !already_running {
            self.watch_cursor_service();
        }
        Ok(())
    }
    async fn start_native_runtime(&self, backend_addr: SocketAddr, managed: bool) -> Result<()> {
        self.start_package().await?;
        self.inner.native.enable(backend_addr).await?;
        if managed {
            self.inner.native.verify_catalog().await?;
        }
        Ok(())
    }

    async fn enable_transport(&self, backend_addr: SocketAddr) -> Result<()> {
        let mut proxy = self.inner.proxy.lock().await;
        if proxy.running() {
            if let Some(url) = proxy.url() {
                apply_cursor_configuration(&url).await?;
            }
            return Ok(());
        }
        let ca = self.inner.ca.load()?;
        let requested_port = self.inner.store.port_settings().await?.proxy_port;
        *self.inner.tab_mode.write() = self.inner.store.tab_settings().await?.mode;
        let (url, actual_port) = proxy
            .start(
                backend_addr,
                ca,
                requested_port,
                self.inner.tab_mode.clone(),
                crate::api::cursor::proxy::CursorProxy::cursor(self.inner.clients.clone()),
                self.inner.native.clone(),
            )
            .await?;
        if let Err(error) = self.inner.store.set_proxy_port(actual_port).await {
            proxy.stop().await;
            return Err(error);
        }
        if let Err(error) = apply_cursor_configuration(&url).await {
            proxy.stop().await;
            return Err(error);
        }
        Ok(())
    }

    /// Restore the persisted intent once, after the HTTP address is known.
    pub async fn restore_on_start(&self) -> Result<()> {
        let _update = self.inner.update.gate.lock().await;
        let _lifecycle = self.inner.lifecycle.lock().await;
        if self.inner.update.pending() {
            if let Err(error) = self.recover_cursor_update_locked(false).await {
                self.inner.update.failed(&error);
                return Err(error);
            }
        }
        // An explicit enable request may have completed while startup was waiting.
        if self.service().running() {
            return Ok(());
        }
        self.service()
            .retire_previous_registration(&self.inner.store)
            .await?;
        let managed_installation = self.service().needs_installation()?;
        if !managed_installation && self.inner.native.has_restore_record()? {
            self.inner.native.disable().await?;
            settings::clear_stale_managed_settings()?;
        }
        if managed_installation {
            settings::clear_stale_managed_settings()?;
        }
        if self.inner.store.cursor_takeover_enabled().await?
            && (!managed_installation || matches!(self.inner.ca.state()?, CaState::Ready))
        {
            if let Err(error) = self.enable().await {
                if let Err(cleanup) = self.disable_inner().await {
                    tracing::warn!(%cleanup, "failed to clean up startup takeover");
                }
                return Err(error);
            }
        }
        Ok(())
    }

    pub async fn disable(&self) -> Result<()> {
        self.inner.update.stop();
        let _update = self.inner.update.gate.lock().await;
        let _lifecycle = self.inner.lifecycle.lock().await;
        self.disable_inner().await
    }

    async fn disable_inner(&self) -> Result<()> {
        self.service()
            .retire_previous_registration(&self.inner.store)
            .await?;
        let managed_installation = self.service().needs_installation().unwrap_or(true);
        let stopped = self.service().stop().await;
        if !managed_installation && !self.inner.native.has_restore_record()? {
            self.inner.native.deactivate().await?;
            return stopped;
        }
        let native = if self.inner.update.pending() {
            self.inner.native.deactivate().await
        } else {
            self.inner.native.disable().await
        };
        let settings = settings::clear_proxy_settings();
        self.inner.proxy.lock().await.stop().await;
        native?;
        settings?;
        stopped
    }
}

async fn apply_cursor_configuration(proxy_url: &str) -> Result<()> {
    account::inject_if_missing().await?;
    settings::write_proxy_settings(proxy_url)
}

pub(super) fn node_on_path() -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(if cfg!(windows) { "node.exe" } else { "node" }))
        .find(|file| file.is_file())
}

pub(super) fn write_asset(path: impl AsRef<std::path::Path>, content: &str) -> Result<()> {
    let path = path.as_ref();
    if std::fs::read(path).is_ok_and(|old| old == content.as_bytes()) {
        return Ok(());
    }
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&temporary, content)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}
