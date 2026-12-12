//! Uses Cursor's default-model RPCs; never changes an existing conversation.
use axum::{
    body::{to_bytes, Body},
    extract::Extension,
    http::{header, Request, Response},
};
use prost::Message;
use serde::Serialize;
use serde_json::{json, Value};

use super::ModelRoute;
use crate::{
    api::cursor::proxy::{self, CursorProxy},
    cursor::{model_request::ModelRequest, model_rpc::ModelRpc},
    plugin::PluginRegistry,
    store::Store,
    Error, Result,
};

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct DefaultModelResponse {
    #[prost(string, tag = "1")]
    model: String,
    #[prost(string, tag = "2")]
    thinking_model: String,
    #[prost(bool, tag = "3")]
    max_mode: bool,
    #[prost(string, tag = "4")]
    next_default_set_date: String,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelNudgeResponse {
    #[prost(string, tag = "1")]
    nudge_date: String,
    #[prost(bool, tag = "2")]
    should_default_switch_on_new_chat: bool,
}

#[derive(Clone, PartialEq, Message, Serialize)]
#[serde(rename_all = "camelCase")]
struct NoNewChatNudge {}

const DEFAULT: &str = "GetDefaultModel";
const NUDGE: &str = "GetDefaultModelNudgeData";
const NEW_CHAT: &str = "GetNewChatNudgeParameterizedModelPicker";

fn configured_response(id: String, date: String) -> DefaultModelResponse {
    DefaultModelResponse {
        model: id.clone(),
        thinking_model: id,
        max_mode: false,
        next_default_set_date: date,
    }
}

fn nudge_response() -> ModelNudgeResponse {
    ModelNudgeResponse {
        nudge_date: "0".into(),
        should_default_switch_on_new_chat: false,
    }
}

fn sample(method: &str, value: &impl Serialize, original: &[u8], request: &ModelRequest) -> Value {
    json!({"method":method, "value":value, "original":original,"request":request})
}

pub(crate) fn diagnostic_samples() -> Vec<Value> {
    fn make(method: &str, msg: impl Message + Serialize) -> Value {
        let service = if method == NEW_CHAT {
            "agent.v1.AgentService"
        } else {
            "aiserver.v1.AiService"
        };
        let request = ModelRequest {
            path: format!("/{service}/{method}"),
            fields: Default::default(),
            payload: Vec::new(),
        };
        sample(method, &msg, &msg.encode_to_vec(), &request)
    }
    vec![
        make(DEFAULT, DefaultModelResponse::default()),
        make(
            DEFAULT,
            configured_response("byok:check".into(), "1".into()),
        ),
        make(NUDGE, nudge_response()),
        make(NEW_CHAT, NoNewChatNudge {}),
    ]
}

pub(crate) fn validate_reply(method: &str, bytes: &[u8]) -> Result<()> {
    // An empty protobuf schema accepts unknown fields and still checks the wire encoding.
    NoNewChatNudge::decode(bytes).map_err(|error| {
        Error::Config(format!(
            "encodeDefaultModelReply returned invalid protobuf for {method}: {error}"
        ))
    })?;
    Ok(())
}

pub(crate) async fn validate(
    store: &Store,
    plugins: Option<&PluginRegistry>,
    id: &str,
) -> Result<()> {
    if !id.is_empty() && store.model(id).await?.is_some() {
        return Ok(());
    }
    if id.starts_with(crate::plugin::ADAPTER_ID_PREFIX) {
        if let Some(plugins) = plugins {
            if plugins.configured_models().await.iter().any(|m| m.id == id) {
                return Ok(());
            }
        }
    }
    Err(Error::Config(
        "Cursor default model is unavailable; select an enabled model in BYOK settings".into(),
    ))
}

pub(crate) async fn respond(
    route: ModelRoute,
    proxy: CursorProxy,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let services = &route.services;
    let settings = services.store().cursor_model_settings().await?;
    if settings.model_id.is_empty() {
        // The creation hook only asks for the local override. A missing override
        // must not make a new conversation depend on a remote request.
        if route.method == ModelRpc::GetDefaultModel
            && request
                .headers()
                .get("x-cursor-byok-default-only")
                .is_some_and(|v| v == "1")
        {
            return encode(&route, request, DEFAULT, DefaultModelResponse::default()).await;
        }
        return proxy::forward(Extension(proxy), request).await;
    }
    match route.method {
        ModelRpc::GetDefaultModel => {
            validate(services.store(), services.plugins(), &settings.model_id).await?;
            let id = format!("byok:{}", settings.model_id);
            encode(
                &route,
                request,
                DEFAULT,
                configured_response(id, settings.updated_at_ms.to_string()),
            )
            .await
        }
        // A new-chat promotion must not replace a configured model or existing selection.
        ModelRpc::GetDefaultModelNudgeData => {
            encode(&route, request, NUDGE, nudge_response()).await
        }
        ModelRpc::GetNewChatNudgeParameterizedModelPicker => {
            encode(&route, request, NEW_CHAT, NoNewChatNudge {}).await
        }
        _ => unreachable!("only default-model operations reach this handler"),
    }
}

async fn encode(
    route: &ModelRoute,
    request: Request<Body>,
    method: &'static str,
    message: impl Message + Serialize,
) -> Result<Response<Body>> {
    let (parts, body) = request.into_parts();
    let payload = to_bytes(body, 64 * 1024)
        .await
        .map_err(|e| Error::Protocol(e.to_string()))?;
    let original = message.encode_to_vec();
    let encoded = if route.custom_rpc {
        let native = route.services.native()?;
        let request = native
            .default_model_request(route.adapter.as_ref(), method, parts.uri.path(), &payload)
            .await?;
        let encoded: Vec<u8> = serde_json::from_value(
            native
                .run_model_rpc(
                    route.adapter.as_ref(),
                    "default-model-reply",
                    sample(method, &message, &original, &request),
                )
                .await?,
        )?;
        validate_reply(&request.path, &encoded)?;
        encoded
    } else {
        original
    };
    let mut response = Response::new(Body::from(encoded));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, "application/proto".parse().unwrap());
    Ok(response)
}
