//! Implements local application control endpoints.
use axum::{extract::State, Json};

use crate::{
    local_app::{CursorHarnessStatus, SetEnabled},
    Result,
};

use super::ControlState;

pub async fn status(State(service): State<ControlState>) -> Result<Json<CursorHarnessStatus>> {
    Ok(Json(service.harness.status().await?))
}

pub async fn adapter_status(
    State(service): State<ControlState>,
) -> Result<Json<crate::local_app::AdapterStatus>> {
    Ok(Json(service.harness.native_agent().adapter_status()?))
}

pub async fn service_status(
    State(service): State<ControlState>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(service.harness.service_status()?))
}
pub async fn service_reference() -> Json<std::collections::BTreeMap<String, String>> {
    Json(crate::local_app::CursorHarness::service_reference())
}
pub async fn service_installation(
    State(service): State<ControlState>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(service.harness.service_installation().await?))
}
pub async fn service_workspace(
    State(service): State<ControlState>,
    Json(()): Json<()>,
) -> Result<Json<std::path::PathBuf>> {
    Ok(Json(service.harness.service_workspace()?))
}
pub async fn service_action(
    State(service): State<ControlState>,
    Json(action): Json<String>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(service.harness.configure_service(&action).await?))
}

pub async fn adapter_draft_structure(
    State(service): State<ControlState>,
    Json(()): Json<()>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(
        service
            .harness
            .native_agent()
            .inspect_draft_structure()
            .await?,
    ))
}

pub async fn adapter_reference() -> Json<serde_json::Value> {
    Json(crate::local_app::NativeAgent::builtin_adapter_reference())
}

pub async fn adapter_structure(
    State(service): State<ControlState>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(
        service
            .harness
            .native_agent()
            .inspect_adapter_structure()
            .await?,
    ))
}

pub async fn adapter_default_model_samples(
    State(service): State<ControlState>,
    Json(example): Json<Option<crate::cursor::model_request::RequestExample>>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(
        service
            .harness
            .native_agent()
            .draft_default_model_samples(example)
            .await?,
    ))
}

pub async fn adapter_workspace(
    State(service): State<ControlState>,
    Json(()): Json<()>,
) -> Result<Json<std::path::PathBuf>> {
    Ok(Json(service.harness.service_workspace()?))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AdapterAction {
    Check,
    Apply,
    Reset,
}

pub async fn adapter_update_sample(
    State(service): State<ControlState>,
    Json(sample): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>> {
    Ok(Json(service.harness.check_adapter_update(&sample).await?))
}

pub async fn adapter_action(
    State(service): State<ControlState>,
    Json(action): Json<AdapterAction>,
) -> Result<Json<serde_json::Value>> {
    let operation = match action {
        AdapterAction::Check => "check",
        AdapterAction::Apply => "apply",
        AdapterAction::Reset => {
            service.harness.configure_service("builtin").await?;
            return Ok(Json(serde_json::to_value(
                service.harness.native_agent().adapter_status()?,
            )?));
        }
    };
    let mut result = service.harness.configure_service(operation).await?;
    Ok(Json(result["cursor"].take()))
}

pub async fn initialize_ca(
    State(service): State<ControlState>,
) -> Result<Json<CursorHarnessStatus>> {
    Ok(Json(service.harness.initialize_ca().await?))
}

pub async fn set_enabled(
    State(service): State<ControlState>,
    Json(input): Json<SetEnabled>,
) -> Result<Json<CursorHarnessStatus>> {
    Ok(Json(service.harness.set_enabled(input.enabled).await?))
}
