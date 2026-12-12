//! The desktop, not the requesting Agent, owns a live adapter handoff.
//! Leave the old process and saved selection intact until the new one is ready.
use super::{builtin, CursorHarness, Driver, Error, Running, Selection, ServiceHost};
use serde::Serialize;
use std::sync::Arc;

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum State {
    Waiting,
    Switching,
    Saved,
    Active,
    RolledBack { message: String },
    Failed { message: String },
}

#[derive(Serialize)]
pub(super) struct Activation {
    id: String,
    #[serde(flatten)]
    state: State,
}

impl ServiceHost {
    fn record(&self, state: State) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        *self.activation.write() = Some(Activation {
            id: id.clone(),
            state,
        });
        id
    }

    pub(in crate::local_app) fn switch_in_progress(&self) -> bool {
        self.activation
            .read()
            .as_ref()
            .is_some_and(|v| matches!(v.state, State::Waiting | State::Switching))
    }

    pub(super) fn activation_failed(&self, error: &Error) {
        self.record(State::Failed {
            message: error.to_string(),
        });
    }

    pub(super) fn selection_saved(&self, auto: bool) {
        if auto {
            self.record(State::Saved);
        } else {
            *self.activation.write() = None;
        }
    }

    fn progress(&self, state: State) {
        if let Some(current) = self.activation.write().as_mut() {
            current.state = state;
        }
    }
}

impl CursorHarness {
    pub(super) fn queue_activation(&self, choice: Selection, driver: Option<Arc<Driver>>) {
        let host = self.service();
        let previous = host.active.read().clone();
        let cancel = previous
            .as_ref()
            .map(|v| v.cancel.clone())
            .unwrap_or_default();
        let id = host.record(State::Waiting);
        let harness = self.clone();
        // Do not tie the task to the management HTTP connection. The caller may
        // itself be a Cursor tool waiting for the next model response.
        tokio::spawn(async move {
            let host = harness.service();
            let traffic = tokio::select! {
                biased;
                _=cancel.cancelled()=>return,
                guard=host.traffic.write()=>guard,
            };
            let _lifecycle = harness.inner.lifecycle.lock().await;
            if !host.activation.read().as_ref().is_some_and(|a| a.id == id) || cancel.is_cancelled()
            {
                return;
            }
            let Ok(_update) = harness.inner.update.gate.try_lock() else {
                host.progress(State::Failed {
                    message: "Cursor update in progress. Retry activation after it finishes."
                        .into(),
                });
                return;
            };
            if let Err(error) = harness.inner.update.ensure_accepting() {
                host.progress(State::Failed {
                    message: error.to_string(),
                });
                return;
            }
            if harness.inner.update.pending()
                || previous
                    .as_ref()
                    .is_some_and(|r| r.process.exited.is_cancelled())
            {
                host.progress(State::Failed {
                    message: "Restore interrupted takeover before switching adapters".into(),
                });
                return;
            }
            host.progress(State::Switching);
            let result = harness
                .switch_adapter(previous.as_deref(), choice, driver.as_deref())
                .await;
            host.progress(result);
            drop(traffic);
        });
    }

    async fn switch_adapter(
        &self,
        previous: Option<&Running>,
        choice: Selection,
        driver: Option<&Driver>,
    ) -> State {
        let host = self.service();
        let native = &self.inner.native;
        let Some(address) = *self.inner.backend_addr.read() else {
            return State::Failed {
                message: "Desktop management server is not ready".into(),
            };
        };
        let desired = if choice.is_default() {
            builtin()
        } else {
            choice
        };
        let candidate =
            native.for_activation(desired.has_native_adapter().then(|| desired.clone()));
        let next = match host.launch(&candidate, desired).await {
            Ok(session) => session,
            Err(error) if previous.is_none() => {
                return State::Failed {
                    message: error.to_string(),
                }
            }
            Err(e) => {
                return State::RolledBack {
                    message: e.to_string(),
                }
            }
        };
        let mut touched = false;
        let ready = async {
            if let Some(driver) = driver {
                next.process.check_managed_binding().await?;
                // The install must be recoverable even if BYOK exits during the switch.
                driver.retain(native.driver_data())?;
                touched = true;
                candidate.enable(address).await?;
                candidate.verify_catalog().await?;
                if previous.is_none() {
                    self.enable_transport(address).await?;
                }
            } else if previous.is_none() {
                candidate.write_connection(true, Some(address))?;
            }
            if next.process.exited.is_cancelled() {
                return Err(Error::Config(
                    "Candidate adapter stopped during activation".into(),
                ));
            }
            host.save_verified(native, &next.selection)
        }
        .await;
        if let Err(error) = ready {
            let _ = next.close().await;
            if previous.is_none() {
                if let Err(cleanup) = candidate.disable().await {
                    tracing::error!(%cleanup,"Failed to restore a newly repaired adapter");
                }
                if driver.is_some() {
                    self.inner.proxy.lock().await.stop().await;
                    if let Err(cleanup) = super::super::settings::clear_stale_managed_settings() {
                        tracing::warn!(%cleanup, "Failed to clean up repair settings");
                    }
                }
                return State::Failed {
                    message: error.to_string(),
                };
            }
            if touched {
                // The previous service still holds the live session. Restore
                // its installation with its own snapshot, never the draft.
                native.invalidate().await;
                let restored = async {
                    native.enable(address).await?;
                    native.verify_catalog().await
                }
                .await;
                if let Err(recovery) = restored {
                    return State::Failed {
                        message: format!("{error}. Previous adapter recovery failed: {recovery}"),
                    };
                }
            }
            return State::RolledBack {
                message: error.to_string(),
            };
        }
        native.adopt(&candidate).await;
        *host.active.write() = Some(next);
        self.watch_cursor_service();
        if let Some(previous) = previous {
            if let Err(error) = previous.close().await {
                tracing::warn!(%error,"Previous Cursor service closed without acknowledging stop");
            }
        }
        State::Active
    }
}
