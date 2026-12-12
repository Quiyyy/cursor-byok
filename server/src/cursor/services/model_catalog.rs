//! Adds configured routes using the installed Cursor's own model picker factory.
use crate::{
    api::cursor::proxy::{self, CursorProxy},
    cursor::{
        model_rpc::ModelRpc,
        services::{CursorServices, ModelRoute},
    },
    Error, Result,
};
use axum::{
    body::{to_bytes, Body, Bytes},
    http::{header, HeaderValue, Request, Response, StatusCode},
    response::IntoResponse,
};
use bytes::{BufMut, BytesMut};
use prost::Message;
use serde_json::json;

async fn configured_models(services: &CursorServices) -> Result<Vec<serde_json::Value>> {
    let mut models: Vec<_> = crate::configured_models::list(services.store(), services.plugins()).await?.into_iter().map(|model| {
        json!({"cursorId":format!("byok:{}",model.id),"id":model.model_id,"displayName":model.display_name,
            "source":model.source,"contextLength":model.context,"maxOutputTokens":model.max_output_tokens,
            "supportsVision":model.images,"extendedCapabilitiesDetected":true,
            "reasoningEfforts":model.reasoning_efforts,"defaultReasoningEffort":model.default_reasoning_effort,"supportsFast":model.supports_fast,"serviceTiers":model.service_tiers})
    }).collect();
    // Native optional fields use undefined, not null, for absent metadata.
    for model in &mut models {
        model
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
    }
    Ok(models)
}

async fn read_query(request: Request<Body>) -> Result<(Request<Body>, serde_json::Value)> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 64 * 1024)
        .await
        .map_err(|e| Error::Protocol(e.to_string()))?;
    let query = json!({"path":parts.uri.path(),"payload":bytes.as_ref()});
    Ok((Request::from_parts(parts, Body::from(bytes)), query))
}

fn reply_bytes(operation: &str, value: serde_json::Value) -> Result<Bytes> {
    let bytes: Vec<u8> = serde_json::from_value(value)?;
    <()>::decode(bytes.as_slice())
        .map_err(|e| Error::Protocol(format!("{operation} returned invalid protobuf: {e}")))?;
    Ok(Bytes::from(bytes))
}

/// A new method may have no official counterpart. It receives only configured
/// model metadata and its own message. Never proxy it or start an offline driver.
pub(crate) async fn query(route: ModelRoute, request: Request<Body>) -> Result<Response<Body>> {
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Cursor model service is not running",
        )
            .into_response()
    };
    let Some(adapter) = &route.adapter else {
        return Ok(unavailable());
    };
    if !route.services.store().cursor_takeover_enabled().await?
        || !route.services.native()?.is_current().await
    {
        return Ok(unavailable());
    }
    let (_, query) = read_query(request).await?;
    let models = configured_models(&route.services).await?;
    let result = adapter
        .event(json!({
            "type":"modelAdapter", "operation":"model-query",
            "payload":{"request":query,"models":models}
        }))
        .await?;
    Ok(local_response(reply_bytes("modelQuery", result)?))
}

pub(crate) async fn respond(
    route: ModelRoute,
    proxy: CursorProxy,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let models = configured_models(&route.services).await?;
    let local = if models.is_empty() {
        Bytes::new()
    } else {
        let catalog = route
            .services
            .native()?
            .picker_models(json!(models))
            .await?;
        match route.method {
            ModelRpc::AvailableModels => catalog.available,
            ModelRpc::GetUsableModels => catalog.usable,
            _ => unreachable!("only catalog operations reach this handler"),
        }
    };
    // Keep the original request untouched unless the local adapter needs its
    // body. The request path never includes query parameters or headers.
    let merge = if local.is_empty() || !route.custom_rpc {
        false
    } else if let Some(adapter) = &route.adapter {
        // Do not copy potentially large upstream catalogs across processes for
        // edits that only change an alias, an update URL or a default model.
        adapter
            .event(json!({"type":"modelAdapter","operation":"has-catalog-merge"}))
            .await?
            == true
    } else {
        false
    };
    let (request, adapter) = if merge {
        let (request, query) = read_query(request).await?;
        (request, Some((&route, query)))
    } else {
        (request, None)
    };
    let upstream = match proxy::forward_buffered(&proxy, request).await {
        Ok(response) if response.status.is_success() => response,
        result => {
            match result {
                Ok(response) => {
                    tracing::warn!(status = %response.status, "Cursor model catalog upstream rejected request; using local catalog")
                }
                Err(error) => tracing::warn!(%error,"Cursor model catalog upstream unavailable"),
            }
            let local = merge_bytes(adapter, &[], &local).await?;
            return Ok(local_response(local));
        }
    };
    merge_response(adapter, upstream, local).await
}

async fn merge_bytes(
    adapter: Option<(&ModelRoute, serde_json::Value)>,
    upstream: &[u8],
    local: &[u8],
) -> Result<Bytes> {
    if let Some((route, request)) = adapter {
        let merged = route
            .services
            .native()?
            .run_model_rpc(
                route.adapter.as_ref(),
                "merge-catalog-reply",
                json!({"method":route.method,"request":request,"upstream":upstream,"local":local}),
            )
            .await?;
        if !merged.is_null() {
            let bytes = reply_bytes("mergeCatalogReply", merged)?;
            if bytes.is_empty() {
                return Err(Error::Protocol(
                    "mergeCatalogReply returned an empty catalog".into(),
                ));
            }
            return Ok(bytes);
        }
    }
    let mut merged = BytesMut::with_capacity(upstream.len() + local.len());
    merged.extend_from_slice(upstream);
    merged.extend_from_slice(local);
    Ok(merged.freeze())
}

async fn merge_response(
    adapter: Option<(&ModelRoute, serde_json::Value)>,
    upstream: proxy::BufferedResponse,
    extra: Bytes,
) -> Result<Response<Body>> {
    let (framed, payload) = unary_payload(&upstream.body)?;
    let combined = merge_bytes(adapter, payload, &extra).await?;
    let body = if framed {
        let mut merged = BytesMut::with_capacity(5 + combined.len());
        merged.put_u8(0);
        merged.put_u32(combined.len() as u32);
        merged.extend_from_slice(&combined);
        merged.freeze()
    } else {
        combined
    };
    Ok(upstream.with_body(body))
}

fn local_response(body: Bytes) -> Response<Body> {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/proto"),
    );
    response
}

fn unary_payload(body: &Bytes) -> Result<(bool, &[u8])> {
    if body.len() < 5 {
        return Ok((false, body));
    }
    let flags = body[0];
    let length = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
    if length != body.len() - 5 {
        return Ok((false, body));
    }
    if flags != 0 {
        return Err(Error::Protocol(format!(
            "cannot merge compressed or terminal model catalog frame: flags={flags}"
        )));
    }
    Ok((true, &body[5..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn appends_only_local_catalog_bytes_and_preserves_upstream_framing() {
        let local = Bytes::from_static(&[0x22, 2, 8, 1]);
        let payload = [0xf8, 0x07, 0x20];
        for framed in [false, true] {
            let mut original = Vec::new();
            if framed {
                original.extend([0, 0, 0, 0, 3]);
            }
            original.extend(payload);
            let mut headers = axum::http::HeaderMap::new();
            headers.insert("x-catalog-revision", HeaderValue::from_static("1"));
            let response = merge_response(
                None,
                proxy::BufferedResponse {
                    status: StatusCode::OK,
                    body: Bytes::from(original),
                    headers,
                },
                local.clone(),
            )
            .await
            .unwrap();
            assert_eq!(response.headers()["x-catalog-revision"], "1");
            let body = axum::body::to_bytes(response.into_body(), 64)
                .await
                .unwrap();
            let mut expected = Vec::new();
            if framed {
                expected.extend([0, 0, 0, 0, 7]);
            }
            expected.extend(payload);
            expected.extend_from_slice(&local);
            assert_eq!(body.as_ref(), expected.as_slice());
        }
    }
}
