//! Persists provider call payloads, timing, and usage.
use std::borrow::Cow;

use serde::{de, Deserialize, Deserializer};
use sqlx::Row;

use crate::{
    model::{LlmCallRequest, LlmCallResponseChunk, LlmCallSummary, NewLlmCall, Usage},
    Result,
};

use super::{now_ms, Store};

#[derive(Clone, Debug)]
pub(crate) struct BufferedLlmChunk {
    pub(crate) seq: i64,
    pub(crate) elapsed_ms: i64,
    pub(crate) data: Option<Vec<u8>>,
    pub(crate) byte_count: usize,
}

impl BufferedLlmChunk {
    pub(crate) fn new(seq: i64, elapsed_ms: i64, data: &[u8]) -> Self {
        Self {
            seq,
            elapsed_ms,
            data: Some(data.to_vec()),
            byte_count: data.len(),
        }
    }

    pub(crate) fn metrics(seq: i64, elapsed_ms: i64, byte_count: usize) -> Self {
        Self {
            seq,
            elapsed_ms,
            data: None,
            byte_count,
        }
    }
}

impl Store {
    pub async fn detailed_logging(&self) -> Result<bool> {
        let value: String = sqlx::query_scalar(
            "SELECT value_json FROM service_settings WHERE setting_key = 'llm_detailed_logging'",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(serde_json::from_str(&value)?)
    }

    pub async fn set_detailed_logging(&self, enabled: bool) -> Result<()> {
        let _write = self.writes.lock().await;
        sqlx::query(
            "INSERT INTO service_settings(setting_key, value_json, updated_at_ms) VALUES ('llm_detailed_logging', ?, ?) ON CONFLICT(setting_key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
        )
        .bind(serde_json::to_string(&enabled)?)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn start_llm_call(&self, call: &NewLlmCall) -> Result<()> {
        let _write = self.writes.lock().await;
        let now = now_ms();
        sqlx::query(
            r#"INSERT INTO llm_calls(
                call_id, run_id, conversation_id, provider_call_index, model_hash,
                provider_type, provider_url, request_type, request_url, model_id, display_name,
                reasoning_effort, fast, status,
                created_at_ms, request_started_at_ms, queue_ms, message_count, tool_count, detailed
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', ?, ?, 0, ?, ?, ?)"#,
        )
        .bind(&call.call_id)
        .bind(&call.run_id)
        .bind(&call.conversation_id)
        .bind(0_i64)
        .bind(&call.model_hash)
        .bind(call.provider_type.as_str())
        .bind(&call.provider_url)
        .bind(call.request_type.as_str())
        .bind(&call.request_url)
        .bind(&call.model_id)
        .bind(&call.display_name)
        .bind(&call.reasoning_effort)
        .bind(call.fast)
        .bind(now)
        .bind(now)
        .bind(call.message_count as i64)
        .bind(call.tool_count as i64)
        .bind(call.detailed)
        .execute(&self.pool)
        .await?;
        drop(_write);
        self.notify_calls_changed();
        Ok(())
    }

    pub async fn record_llm_request(
        &self,
        call_id: &str,
        headers: &serde_json::Value,
        body: &serde_json::Value,
        detailed: bool,
    ) -> Result<()> {
        let body_json = serde_json::to_string(body)?;
        // Record the final protocol value, including a configured extra-param override.
        // Opaque account protocols without these fields retain their invocation metadata.
        let effort = body
            .get("reasoning_effort")
            .or_else(|| body.pointer("/reasoning/effort"))
            .or_else(|| body.pointer("/output_config/effort"));
        let tier = body.get("service_tier");
        let metadata = RequestMetadata {
            has_effort: effort.is_some(),
            effort: effort.and_then(serde_json::Value::as_str),
            has_tier: tier.is_some(),
            fast: matches!(
                tier.and_then(serde_json::Value::as_str),
                Some("priority" | "ultrafast")
            ),
        };
        self.persist_llm_request(call_id, headers, &body_json, metadata, detailed)
            .await
    }

    pub async fn record_llm_request_raw(
        &self,
        call_id: &str,
        headers: &serde_json::Value,
        raw_body: Option<&str>,
        detailed: bool,
    ) -> Result<()> {
        let fallback_json;
        let (body_json, extracted) = match raw_body {
            None => ("null", RawRequestMetadata::default()),
            Some(raw) => match serde_json::from_str::<RawRequestMetadata>(raw) {
                Ok(metadata) => (raw, metadata),
                Err(_) => {
                    fallback_json = serde_json::to_string(raw)?;
                    (fallback_json.as_str(), RawRequestMetadata::default())
                }
            },
        };
        let metadata = RequestMetadata {
            has_effort: extracted.effort.is_some(),
            effort: extracted.effort.as_ref().and_then(Option::as_deref),
            has_tier: extracted.service_tier.is_some(),
            fast: matches!(
                extracted.service_tier.as_ref().and_then(Option::as_deref),
                Some("priority" | "ultrafast")
            ),
        };
        self.persist_llm_request(call_id, headers, body_json, metadata, detailed)
            .await
    }

    async fn persist_llm_request(
        &self,
        call_id: &str,
        headers: &serde_json::Value,
        body_json: &str,
        metadata: RequestMetadata<'_>,
        detailed: bool,
    ) -> Result<()> {
        let headers_json = detailed
            .then(|| serde_json::to_string(headers))
            .transpose()?;
        let _write = self.writes.lock().await;
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if detailed {
            sqlx::query("INSERT INTO llm_call_requests(call_id, headers_json, body_json, byte_count) SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM llm_calls WHERE call_id = ?)")
                .bind(call_id)
                .bind(headers_json)
                .bind(body_json)
                .bind(body_json.len() as i64)
                .bind(call_id)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("UPDATE llm_calls SET request_bytes = ?, reasoning_effort = CASE WHEN ? THEN ? ELSE reasoning_effort END, fast = CASE WHEN ? THEN ? ELSE fast END WHERE call_id = ?")
            .bind(body_json.len() as i64)
            .bind(metadata.has_effort)
            .bind(metadata.effort)
            .bind(metadata.has_tier)
            .bind(metadata.fast)
            .bind(call_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn record_llm_response_headers(
        &self,
        call_id: &str,
        elapsed_ms: i64,
        http_status: u16,
    ) -> Result<()> {
        let _write = self.writes.lock().await;
        let result = sqlx::query("UPDATE llm_calls SET response_headers_at_ms = ?, ttfb_ms = ?, http_status = ? WHERE call_id = ?")
            .bind(now_ms())
            .bind(elapsed_ms)
            .bind(http_status as i64)
            .bind(call_id)
            .execute(&self.pool)
            .await?;
        drop(_write);
        if result.rows_affected() > 0 {
            self.notify_calls_changed();
        }
        Ok(())
    }

    pub(crate) async fn record_llm_chunks(
        &self,
        call_id: &str,
        chunks: &[BufferedLlmChunk],
        detailed: bool,
    ) -> Result<()> {
        if chunks.is_empty() {
            return Ok(());
        }
        let byte_count = chunks
            .iter()
            .map(|chunk| chunk.byte_count as i64)
            .sum::<i64>();
        let event_count = chunks.len() as i64;
        let _write = self.writes.lock().await;
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if detailed {
            for chunk in chunks {
                let data = chunk.data.as_deref().ok_or_else(|| {
                    crate::Error::Store("detailed LLM chunk is missing payload data".into())
                })?;
                sqlx::query("INSERT INTO llm_call_response_chunks(call_id, seq, received_offset_ms, data, byte_count) SELECT ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM llm_calls WHERE call_id = ?)")
                    .bind(call_id)
                    .bind(chunk.seq)
                    .bind(chunk.elapsed_ms)
                    .bind(data)
                    .bind(chunk.byte_count as i64)
                    .bind(call_id)
                    .execute(&mut *transaction)
                    .await?;
            }
        }
        sqlx::query("UPDATE llm_calls SET first_event_at_ms = COALESCE(first_event_at_ms, ?), response_bytes = response_bytes + ?, stream_event_count = stream_event_count + ? WHERE call_id = ?")
            .bind(now_ms())
            .bind(byte_count)
            .bind(event_count)
            .bind(call_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn record_llm_first_valid_response(
        &self,
        call_id: &str,
        elapsed_ms: i64,
    ) -> Result<()> {
        let _write = self.writes.lock().await;
        sqlx::query("UPDATE llm_calls SET first_valid_response_at_ms = COALESCE(first_valid_response_at_ms, ?), ttfr_ms = COALESCE(ttfr_ms, ?) WHERE call_id = ?")
            .bind(now_ms())
            .bind(elapsed_ms)
            .bind(call_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn record_llm_first_text(&self, call_id: &str, elapsed_ms: i64) -> Result<()> {
        let _write = self.writes.lock().await;
        let result = sqlx::query("UPDATE llm_calls SET first_text_at_ms = COALESCE(first_text_at_ms, ?), ttft_ms = COALESCE(ttft_ms, ?) WHERE call_id = ?")
            .bind(now_ms())
            .bind(elapsed_ms)
            .bind(call_id)
            .execute(&self.pool)
            .await?;
        drop(_write);
        if result.rows_affected() > 0 {
            self.notify_calls_changed();
        }
        Ok(())
    }

    pub async fn record_llm_usage(&self, call_id: &str, usage: Usage) -> Result<()> {
        let usage_json = serde_json::to_string(&usage)?;
        let _write = self.writes.lock().await;
        let result = sqlx::query("UPDATE llm_calls SET input_tokens = ?, output_tokens = ?, total_tokens = ?, cache_read_tokens = ?, cache_write_tokens = ?, reasoning_tokens = ?, usage_json = ? WHERE call_id = ?")
            .bind(as_i64(usage.input_tokens))
            .bind(as_i64(usage.output_tokens))
            .bind(as_i64(usage.total_tokens))
            .bind(as_i64(usage.cache_read_tokens))
            .bind(as_i64(usage.cache_write_tokens))
            .bind(as_i64(usage.reasoning_tokens))
            .bind(usage_json)
            .bind(call_id)
            .execute(&self.pool)
            .await?;
        drop(_write);
        if result.rows_affected() > 0 {
            self.notify_calls_changed();
        }
        Ok(())
    }

    pub async fn finish_llm_call(
        &self,
        call_id: &str,
        status: &str,
        finish_reason: Option<&str>,
        elapsed_ms: i64,
        error_kind: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        let _write = self.writes.lock().await;
        let result = sqlx::query("UPDATE llm_calls SET status = ?, finish_reason = ?, finished_at_ms = ?, duration_ms = ?, error_kind = ?, error_message = ? WHERE call_id = ? AND status = 'running'")
            .bind(status)
            .bind(finish_reason)
            .bind(now_ms())
            .bind(elapsed_ms)
            .bind(error_kind)
            .bind(error_message)
            .bind(call_id)
            .execute(&self.pool)
            .await?;
        drop(_write);
        if result.rows_affected() > 0 {
            self.notify_calls_changed();
        }
        Ok(())
    }

    pub async fn llm_calls(&self, limit: i64) -> Result<Vec<LlmCallSummary>> {
        let rows = sqlx::query("SELECT * FROM llm_calls ORDER BY created_at_ms DESC LIMIT ?")
            .bind(limit.clamp(1, 500))
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter().map(summary_from_row).collect()
    }

    pub async fn llm_call(&self, call_id: &str) -> Result<Option<LlmCallSummary>> {
        sqlx::query("SELECT * FROM llm_calls WHERE call_id = ?")
            .bind(call_id)
            .fetch_optional(&self.pool)
            .await?
            .map(summary_from_row)
            .transpose()
    }

    pub async fn llm_call_request(&self, call_id: &str) -> Result<Option<LlmCallRequest>> {
        let row = sqlx::query(
            "SELECT headers_json, body_json, byte_count FROM llm_call_requests WHERE call_id = ?",
        )
        .bind(call_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            let headers_json: &str = row.try_get("headers_json")?;
            let body_json: &str = row.try_get("body_json")?;
            Ok(LlmCallRequest {
                headers: parse_json_or_string(headers_json),
                body: parse_json_or_string(body_json),
                byte_count: row.try_get("byte_count")?,
            })
        })
        .transpose()
    }

    pub async fn llm_call_chunks(&self, call_id: &str) -> Result<Vec<LlmCallResponseChunk>> {
        let rows = sqlx::query("SELECT seq, received_offset_ms, data, byte_count FROM llm_call_response_chunks WHERE call_id = ? ORDER BY seq")
            .bind(call_id)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(LlmCallResponseChunk {
                    seq: row.try_get("seq")?,
                    received_offset_ms: row.try_get("received_offset_ms")?,
                    data: String::from_utf8_lossy(&row.try_get::<Vec<u8>, _>("data")?).into_owned(),
                    byte_count: row.try_get("byte_count")?,
                })
            })
            .collect()
    }
}

struct RequestMetadata<'a> {
    has_effort: bool,
    effort: Option<&'a str>,
    has_tier: bool,
    fast: bool,
}

#[derive(Default)]
struct RawRequestMetadata {
    effort: Option<Option<String>>,
    service_tier: Option<Option<String>>,
}

struct OptionalStringField(Option<String>);

impl<'de> Deserialize<'de> for OptionalStringField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = OptionalStringField;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(Some(value.to_owned())))
            }

            fn visit_string<E: de::Error>(
                self,
                value: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(Some(value)))
            }

            fn visit_bool<E>(self, _: bool) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(OptionalStringField(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(OptionalStringField(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(OptionalStringField(None))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

struct NestedEffortField(Option<Option<String>>);

impl<'de> Deserialize<'de> for NestedEffortField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = NestedEffortField;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _: bool) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_str<E>(self, _: &str) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(NestedEffortField(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(NestedEffortField(None))
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut effort = None;
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    if key == "effort" {
                        effort = Some(map.next_value::<OptionalStringField>()?.0);
                    } else {
                        map.next_value::<de::IgnoredAny>()?;
                    }
                }
                Ok(NestedEffortField(effort))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl<'de> Deserialize<'de> for RawRequestMetadata {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = RawRequestMetadata;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _: bool) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_str<E>(self, _: &str) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(RawRequestMetadata::default())
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(RawRequestMetadata::default())
            }

            fn visit_map<A: de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut reasoning_effort = None;
                let mut reasoning_nested_effort = None;
                let mut output_config_effort = None;
                let mut service_tier = None;
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "reasoning_effort" => {
                            reasoning_effort = Some(map.next_value::<OptionalStringField>()?.0);
                        }
                        "reasoning" => {
                            reasoning_nested_effort = map.next_value::<NestedEffortField>()?.0;
                        }
                        "output_config" => {
                            output_config_effort = map.next_value::<NestedEffortField>()?.0;
                        }
                        "service_tier" => {
                            service_tier = Some(map.next_value::<OptionalStringField>()?.0);
                        }
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(RawRequestMetadata {
                    effort: reasoning_effort
                        .or(reasoning_nested_effort)
                        .or(output_config_effort),
                    service_tier,
                })
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

fn parse_json_or_string(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
}

fn as_i64(value: Option<u64>) -> Option<i64> {
    value.map(|value| value.min(i64::MAX as u64) as i64)
}

fn summary_from_row(row: sqlx::sqlite::SqliteRow) -> Result<LlmCallSummary> {
    let usage = row.try_get::<Option<String>, _>("usage_json")?;
    Ok(LlmCallSummary {
        call_id: row.try_get("call_id")?,
        run_id: row.try_get("run_id")?,
        conversation_id: row.try_get("conversation_id")?,
        model_hash: row.try_get("model_hash")?,
        provider_type: row.try_get("provider_type")?,
        provider_url: row.try_get("provider_url")?,
        request_type: row.try_get("request_type")?,
        request_url: row.try_get("request_url")?,
        model_id: row.try_get("model_id")?,
        display_name: row.try_get("display_name")?,
        reasoning_effort: row.try_get("reasoning_effort")?,
        fast: Some(row.try_get("fast")?),
        status: row.try_get("status")?,
        finish_reason: row.try_get("finish_reason")?,
        created_at_ms: row.try_get("created_at_ms")?,
        request_started_at_ms: row.try_get("request_started_at_ms")?,
        response_headers_at_ms: row.try_get("response_headers_at_ms")?,
        first_event_at_ms: row.try_get("first_event_at_ms")?,
        first_text_at_ms: row.try_get("first_text_at_ms")?,
        first_valid_response_at_ms: row.try_get("first_valid_response_at_ms")?,
        finished_at_ms: row.try_get("finished_at_ms")?,
        queue_ms: row.try_get("queue_ms")?,
        ttfb_ms: row.try_get("ttfb_ms")?,
        ttft_ms: row.try_get("ttft_ms")?,
        ttfr_ms: row.try_get("ttfr_ms")?,
        duration_ms: row.try_get("duration_ms")?,
        input_tokens: row.try_get("input_tokens")?,
        output_tokens: row.try_get("output_tokens")?,
        total_tokens: row.try_get("total_tokens")?,
        cache_read_tokens: row.try_get("cache_read_tokens")?,
        cache_write_tokens: row.try_get("cache_write_tokens")?,
        reasoning_tokens: row.try_get("reasoning_tokens")?,
        usage: usage
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
        message_count: row.try_get("message_count")?,
        tool_count: row.try_get("tool_count")?,
        request_bytes: row.try_get("request_bytes")?,
        response_bytes: row.try_get("response_bytes")?,
        stream_event_count: row.try_get("stream_event_count")?,
        http_status: row.try_get("http_status")?,
        error_kind: row.try_get("error_kind")?,
        error_message: row.try_get("error_message")?,
        detailed: row.try_get("detailed")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProviderType;

    /// 插件模型不在 model_configs 中,调用记录必须照常落库并可按其稳定 ID 筛选。
    #[tokio::test]
    async fn plugin_calls_record_without_a_model_config_row() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();
        let plugin_model = "plugin:dev.example/codex/gpt-test";
        store
            .start_llm_call(&NewLlmCall {
                call_id: "plugin-call".into(),
                run_id: "run".into(),
                conversation_id: "conversation".into(),
                model_hash: plugin_model.into(),
                provider_type: ProviderType::Plugin,
                provider_url: "plugin://dev.example/codex".into(),
                request_type: ProviderType::Plugin,
                request_url: "plugin://dev.example/codex".into(),
                model_id: "gpt-test".into(),
                display_name: "GPT Test".into(),
                reasoning_effort: None,
                fast: false,
                message_count: 1,
                tool_count: 0,
                detailed: false,
            })
            .await
            .unwrap();
        store
            .finish_llm_call("plugin-call", "completed", None, 10, None, None)
            .await
            .unwrap();
        let overview = store
            .overview(None, None, Some(&format!("[\"{plugin_model}\"]")), None)
            .await
            .unwrap();
        assert_eq!(overview.metrics.llm_calls, 1);
        assert_eq!(overview.metrics.successful_calls, 1);
    }

    #[tokio::test]
    async fn call_list_mutations_broadcast_monotonic_revisions() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();
        let mut rx = store.subscribe_calls_changes();

        store
            .start_llm_call(&NewLlmCall {
                call_id: "call-1".into(),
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
            })
            .await
            .unwrap();
        let r1 = rx.try_recv().unwrap();

        store
            .record_llm_response_headers("call-1", 12, 200)
            .await
            .unwrap();
        let r2 = rx.try_recv().unwrap();
        assert!(r2 > r1);

        store.record_llm_first_text("call-1", 20).await.unwrap();
        let r3 = rx.try_recv().unwrap();
        assert!(r3 > r2);

        store
            .record_llm_usage(
                "call-1",
                Usage {
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                    total_tokens: Some(15),
                    ..Usage::default()
                },
            )
            .await
            .unwrap();
        let r4 = rx.try_recv().unwrap();
        assert!(r4 > r3);

        store
            .finish_llm_call("call-1", "completed", Some("stop"), 35, None, None)
            .await
            .unwrap();
        let r5 = rx.try_recv().unwrap();
        assert!(r5 > r4);

        // Finishing an already-finished call is a no-op and must not emit a duplicate notification.
        store
            .finish_llm_call("call-1", "completed", Some("stop"), 40, None, None)
            .await
            .unwrap();
        assert!(rx.try_recv().is_err());

        store.clear_all_statistics_storage().await.unwrap();
        let r6 = rx.try_recv().unwrap();
        assert!(r6 > r5);
    }

    #[tokio::test]
    async fn raw_request_recording_extracts_metadata_and_preserves_payload_semantics() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();

        let start = |call_id: &str, effort: Option<&str>, fast: bool, detailed: bool| NewLlmCall {
            call_id: call_id.into(),
            run_id: "run".into(),
            conversation_id: "conversation".into(),
            model_hash: "plugin:test/provider/model".into(),
            provider_type: ProviderType::Plugin,
            provider_url: "plugin://test/provider".into(),
            request_type: ProviderType::Plugin,
            request_url: "plugin://test/provider".into(),
            model_id: "model".into(),
            display_name: "Model".into(),
            reasoning_effort: effort.map(str::to_owned),
            fast,
            message_count: 1,
            tool_count: 0,
            detailed,
        };

        let headers = serde_json::json!({ "content-type": "application/json" });
        let cases = [
            (
                "top-level-effort-and-priority",
                None,
                false,
                Some(
                    r#"{"model":"gpt","messages":[{"role":"user","content":"large payload"}],"reasoning_effort":"high","service_tier":"priority"}"#,
                ),
                Some("high"),
                Some(true),
                serde_json::json!({
                    "model": "gpt",
                    "messages": [{"role": "user", "content": "large payload"}],
                    "reasoning_effort": "high",
                    "service_tier": "priority"
                }),
            ),
            (
                "nested-reasoning-effort-and-ultrafast",
                None,
                false,
                Some(
                    r#"{"reasoning":{"summary":"auto","effort":"medium"},"service_tier":"ultrafast"}"#,
                ),
                Some("medium"),
                Some(true),
                serde_json::json!({
                    "reasoning": { "summary": "auto", "effort": "medium" },
                    "service_tier": "ultrafast"
                }),
            ),
            (
                "output-config-effort-and-default-tier",
                Some("high"),
                true,
                Some(r#"{"output_config":{"effort":"low"},"service_tier":"default"}"#),
                Some("low"),
                Some(false),
                serde_json::json!({
                    "output_config": { "effort": "low" },
                    "service_tier": "default"
                }),
            ),
            (
                "precedence-and-null-clears-metadata",
                Some("high"),
                true,
                Some(
                    r#"{"output_config":{"effort":"low"},"reasoning":{"effort":"medium"},"reasoning_effort":null,"service_tier":null}"#,
                ),
                None,
                Some(false),
                serde_json::json!({
                    "output_config": { "effort": "low" },
                    "reasoning": { "effort": "medium" },
                    "reasoning_effort": null,
                    "service_tier": null
                }),
            ),
            (
                "absent-fields-retain-initial-metadata",
                Some("medium"),
                true,
                Some(r#"{"model":"opaque","messages":[]}"#),
                Some("medium"),
                Some(true),
                serde_json::json!({ "model": "opaque", "messages": [] }),
            ),
            (
                "non-object-nested-fields-stay-valid-json",
                Some("medium"),
                true,
                Some(r#"{"reasoning":true,"output_config":[1,2],"service_tier":42}"#),
                Some("medium"),
                Some(false),
                serde_json::json!({ "reasoning": true, "output_config": [1, 2], "service_tier": 42 }),
            ),
            (
                "non-object-root-json",
                Some("low"),
                true,
                Some(r#"[1,2,3]"#),
                Some("low"),
                Some(true),
                serde_json::json!([1, 2, 3]),
            ),
            (
                "non-json-string-fallback",
                Some("low"),
                true,
                Some("plain text body"),
                Some("low"),
                Some(true),
                serde_json::Value::String("plain text body".into()),
            ),
            (
                "trailing-garbage-falls-back-to-string",
                None,
                false,
                Some(r#"{"a":1} trailing"#),
                None,
                Some(false),
                serde_json::Value::String(r#"{"a":1} trailing"#.into()),
            ),
            (
                "missing-body-records-null",
                Some("medium"),
                false,
                None,
                Some("medium"),
                Some(false),
                serde_json::Value::Null,
            ),
        ];

        for detailed in [false, true] {
            for (
                name,
                initial_effort,
                initial_fast,
                raw,
                expected_effort,
                expected_fast,
                expected_body,
            ) in &cases
            {
                let call_id = format!("{name}-{detailed}");
                store
                    .start_llm_call(&start(&call_id, *initial_effort, *initial_fast, detailed))
                    .await
                    .unwrap();
                store
                    .record_llm_request_raw(&call_id, &headers, *raw, detailed)
                    .await
                    .unwrap();

                let expected_bytes = match raw {
                    None => "null".len() as i64,
                    Some(raw) if serde_json::from_str::<serde_json::Value>(raw).is_ok() => {
                        raw.len() as i64
                    }
                    Some(raw) => serde_json::to_string(raw).unwrap().len() as i64,
                };
                let summary = store.llm_call(&call_id).await.unwrap().unwrap();
                assert_eq!(summary.request_bytes, Some(expected_bytes), "{call_id}");
                assert_eq!(
                    summary.reasoning_effort.as_deref(),
                    *expected_effort,
                    "{call_id}"
                );
                assert_eq!(summary.fast, *expected_fast, "{call_id}");

                let saved = store.llm_call_request(&call_id).await.unwrap();
                if detailed {
                    let saved = saved.expect("detailed request must be stored");
                    assert_eq!(saved.headers, headers, "{call_id}");
                    assert_eq!(saved.body, *expected_body, "{call_id}");
                    assert_eq!(saved.byte_count, expected_bytes, "{call_id}");
                } else {
                    assert!(saved.is_none(), "{call_id}");
                }
            }
        }
    }

    #[tokio::test]
    async fn detailed_request_read_falls_back_to_string_for_lone_surrogate_and_deep_nesting() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("test.db").display()
        ))
        .await
        .unwrap();

        let headers = serde_json::json!({ "content-type": "application/json" });
        let lone_surrogate = r#"{"model":"gpt","reasoning_effort":"high","service_tier":"priority","messages":[{"content":"\uD800"}]}"#;
        let deep_nesting = format!(
            r#"{{"model":"gpt","reasoning":{{"effort":"medium"}},"messages":{}{}}}"#,
            "[".repeat(160),
            "]".repeat(160)
        );
        assert!(
            serde_json::from_str::<serde_json::Value>(lone_surrogate).is_err(),
            "test fixture must trigger serde_json Value surrogate error"
        );
        assert!(
            serde_json::from_str::<serde_json::Value>(&deep_nesting).is_err(),
            "test fixture must exceed serde_json Value recursion depth limit"
        );

        for (call_id, raw, expected_effort, expected_fast) in [
            ("lone-surrogate", lone_surrogate, Some("high"), Some(true)),
            (
                "deep-nesting",
                deep_nesting.as_str(),
                Some("medium"),
                Some(false),
            ),
        ] {
            store
                .start_llm_call(&NewLlmCall {
                    call_id: call_id.into(),
                    run_id: "run".into(),
                    conversation_id: "conversation".into(),
                    model_hash: "plugin:test/provider/model".into(),
                    provider_type: ProviderType::Plugin,
                    provider_url: "plugin://test/provider".into(),
                    request_type: ProviderType::Plugin,
                    request_url: "plugin://test/provider".into(),
                    model_id: "model".into(),
                    display_name: "Model".into(),
                    reasoning_effort: None,
                    fast: false,
                    message_count: 1,
                    tool_count: 0,
                    detailed: true,
                })
                .await
                .unwrap();
            store
                .record_llm_request_raw(call_id, &headers, Some(raw), true)
                .await
                .unwrap();

            let summary = store.llm_call(call_id).await.unwrap().unwrap();
            assert_eq!(summary.request_bytes, Some(raw.len() as i64), "{call_id}");
            assert_eq!(
                summary.reasoning_effort.as_deref(),
                expected_effort,
                "{call_id}"
            );
            assert_eq!(summary.fast, expected_fast, "{call_id}");

            let saved = store
                .llm_call_request(call_id)
                .await
                .expect("reading detailed request must not fail")
                .expect("detailed request must exist");
            assert_eq!(saved.headers, headers, "{call_id}");
            assert_eq!(
                saved.body,
                serde_json::Value::String(raw.into()),
                "{call_id}"
            );
            assert_eq!(saved.byte_count, raw.len() as i64, "{call_id}");
        }
    }
}
