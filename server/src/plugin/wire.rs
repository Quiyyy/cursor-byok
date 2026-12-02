//! Translates between core model types and the plugin SDK wire contract.
use base64::{display::Base64Display, engine::general_purpose::STANDARD};
use serde::{ser::SerializeSeq, Serialize, Serializer};

use crate::{
    model::{
        ContentPart, ModelInvocation, ModelLatency, ProjectedContent, ProjectedMessage,
        ProviderReplayState, Role, ToolCallContent, ToolDefinition, Usage,
    },
    provider::{FinishReason, ModelEvent},
    Error, Result,
};

/// 借用式 SDK `LlmRequest` 投影:直接序列化到 Worker 管道,避免构造中间 `serde_json::Value` DOM。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireLlmRequest<'a> {
    instructions: &'a str,
    native_responses: Option<&'a serde_json::Value>,
    messages: Vec<WireMessage<'a>>,
    tools: WireTools<'a>,
    reasoning: WireReasoning<'a>,
    latency: &'static str,
    max_output_tokens: Option<u64>,
    cache_key: &'a str,
}

#[derive(Serialize)]
struct WireReasoning<'a> {
    enabled: bool,
    effort: Option<&'a str>,
}

struct WireTools<'a>(&'a [ToolDefinition]);

#[derive(Serialize)]
struct WireTool<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a serde_json::Value,
}

impl Serialize for WireTools<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for tool in self.0 {
            seq.serialize_element(&WireTool {
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.parameters,
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum WireMessage<'a> {
    Standard {
        role: &'static str,
        content: WireParts<'a>,
    },
    #[serde(rename_all = "camelCase")]
    Assistant {
        role: &'static str,
        text: WireAssistantText<'a>,
        thinking: &'a str,
        replay_state: Option<WireReplayState<'a>>,
        tool_calls: WireToolCalls<'a>,
    },
    #[serde(rename_all = "camelCase")]
    Tool {
        role: &'static str,
        call_id: &'a str,
        name: &'a str,
        content: &'a str,
        is_error: bool,
        parts: WireParts<'a>,
    },
}

enum WireAssistantText<'a> {
    Str(&'a str),
    Parts(&'a [ContentPart]),
}

impl Serialize for WireAssistantText<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Str(text) => serializer.serialize_str(text),
            Self::Parts(parts) => {
                let mut texts = parts.iter().filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::Image { .. } => None,
                });
                match (texts.next(), texts.next()) {
                    (None, _) => serializer.serialize_str(""),
                    (Some(only), None) => serializer.serialize_str(only),
                    (Some(first), Some(second)) => {
                        let mut joined = String::with_capacity(first.len() + second.len());
                        joined.push_str(first);
                        joined.push_str(second);
                        for rest in texts {
                            joined.push_str(rest);
                        }
                        serializer.serialize_str(&joined)
                    }
                }
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireReplayState<'a> {
    provider_kind: &'a str,
    value: &'a serde_json::Value,
}

struct WireToolCalls<'a>(&'a [ToolCallContent]);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireToolCall<'a> {
    index: usize,
    call_id: &'a str,
    name: &'a str,
    arguments: &'a serde_json::Value,
}

impl Serialize for WireToolCalls<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for call in self.0 {
            seq.serialize_element(&WireToolCall {
                index: call.index,
                call_id: &call.call_id,
                name: &call.name,
                arguments: &call.arguments,
            })?;
        }
        seq.end()
    }
}

struct WireParts<'a>(&'a [ContentPart]);

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireContentPart<'a> {
    Text {
        text: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        media_type: &'a str,
        data_base64: Base64Bytes<'a>,
    },
}

struct Base64Bytes<'a>(&'a [u8]);

impl Serialize for Base64Bytes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(&Base64Display::new(self.0, &STANDARD))
    }
}

impl Serialize for WireParts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for part in self.0 {
            let item = match part {
                ContentPart::Text { text } => WireContentPart::Text { text },
                ContentPart::Image { mime_type, data } => WireContentPart::Image {
                    media_type: mime_type,
                    data_base64: Base64Bytes(data),
                },
            };
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

/// 把一次核心模型调用投影成可零拷贝序列化的 SDK `LlmRequest`。
pub fn llm_request(invocation: &ModelInvocation) -> Result<WireLlmRequest<'_>> {
    let request = &invocation.request;
    let messages = request
        .history
        .iter()
        .map(wire_message)
        .collect::<Result<Vec<_>>>()?;
    Ok(WireLlmRequest {
        instructions: &request.prompt.instructions,
        native_responses: request.native_responses.as_ref(),
        messages,
        tools: WireTools(&request.prompt.tools),
        reasoning: WireReasoning {
            enabled: request.model.reasoning.enabled,
            effort: request.model.reasoning.effort.as_deref(),
        },
        latency: match request.model.latency {
            ModelLatency::Fast => "fast",
            ModelLatency::Ultrafast => "ultrafast",
            _ => "standard",
        },
        max_output_tokens: request.model.max_output_tokens,
        cache_key: &invocation.conversation_id,
    })
}

fn wire_message(message: &ProjectedMessage) -> Result<WireMessage<'_>> {
    match &message.content {
        ProjectedContent::Parts(parts) => match message.role {
            Role::System | Role::User => Ok(WireMessage::Standard {
                role: if message.role == Role::System {
                    "system"
                } else {
                    "user"
                },
                content: WireParts(parts),
            }),
            // 纯文本 assistant 历史消息投影成无工具调用的 assistant。
            Role::Assistant => Ok(WireMessage::Assistant {
                role: "assistant",
                text: WireAssistantText::Parts(parts),
                thinking: "",
                replay_state: None,
                tool_calls: WireToolCalls(&[]),
            }),
            Role::Tool => Err(Error::Protocol(
                "tool messages must carry a tool result".into(),
            )),
        },
        ProjectedContent::Assistant {
            text,
            thinking,
            replay_state,
            calls,
        } => Ok(WireMessage::Assistant {
            role: "assistant",
            text: WireAssistantText::Str(text),
            thinking,
            replay_state: replay_state.as_ref().map(|state| WireReplayState {
                provider_kind: &state.provider_kind,
                value: &state.value,
            }),
            tool_calls: WireToolCalls(calls),
        }),
        ProjectedContent::ToolResult(result) => Ok(WireMessage::Tool {
            role: "tool",
            call_id: &result.call_id,
            name: &result.name,
            content: &result.content,
            is_error: result.is_error,
            parts: WireParts(&result.provider_parts),
        }),
    }
}

/// 把插件发出的标准化事件解析为核心 ModelEvent。
pub fn model_event(value: &serde_json::Value) -> Result<ModelEvent> {
    let kind = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Protocol("plugin model event requires type".into()))?;
    let event = match kind {
        "text-start" => ModelEvent::TextStart,
        "text-delta" => ModelEvent::TextDelta(required_str(value, "text")?.to_owned()),
        "text-end" => ModelEvent::TextEnd,
        "thinking-start" => ModelEvent::ThinkingStart,
        "thinking-delta" => ModelEvent::ThinkingDelta(required_str(value, "text")?.to_owned()),
        "thinking-end" => ModelEvent::ThinkingEnd,
        "tool-call-start" => ModelEvent::ToolCallStart {
            index: required_index(value)?,
            call_id: required_str(value, "callId")?.to_owned(),
            name: required_str(value, "name")?.to_owned(),
        },
        "tool-call-arguments-delta" => ModelEvent::ToolCallArgumentsDelta {
            index: required_index(value)?,
            delta: required_str(value, "delta")?.to_owned(),
        },
        "tool-call-end" => ModelEvent::ToolCallEnd {
            index: required_index(value)?,
        },
        "replay-state" => ModelEvent::ProviderReplayState(ProviderReplayState {
            provider_kind: required_str(value, "providerKind")?.to_owned(),
            value: value.get("value").cloned().unwrap_or_default(),
        }),
        "responses-event" => {
            let event = value
                .get("event")
                .filter(|event| {
                    event
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|kind| kind.starts_with("response."))
                })
                .ok_or_else(|| {
                    Error::Protocol("plugin Responses event requires a response.* event".into())
                })?;
            ModelEvent::ResponsesEvent(event.clone())
        }
        "usage" => {
            let usage = value
                .get("usage")
                .ok_or_else(|| Error::Protocol("plugin usage event requires usage".into()))?;
            let tokens = |name: &str| usage.get(name).and_then(serde_json::Value::as_u64);
            let input_tokens = tokens("inputTokens");
            ModelEvent::Usage(Usage {
                input_tokens,
                context_input_tokens: input_tokens,
                output_tokens: tokens("outputTokens"),
                total_tokens: tokens("totalTokens"),
                cache_read_tokens: tokens("cacheReadTokens"),
                cache_write_tokens: tokens("cacheWriteTokens"),
                reasoning_tokens: tokens("reasoningTokens"),
            })
        }
        "done" => ModelEvent::Done(match required_str(value, "reason")? {
            "stop" => FinishReason::Stop,
            "length" => FinishReason::Length,
            "tool-use" => FinishReason::ToolUse,
            reason => {
                return Err(Error::Protocol(format!(
                    "unknown plugin finish reason: {reason}"
                )))
            }
        }),
        kind => {
            return Err(Error::Protocol(format!(
                "unknown plugin model event: {kind}"
            )))
        }
    };
    Ok(event)
}

fn required_str<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Protocol(format!("plugin model event requires string '{key}'")))
}

fn required_index(value: &serde_json::Value) -> Result<usize> {
    value
        .get("index")
        .and_then(serde_json::Value::as_u64)
        .map(|index| index as usize)
        .ok_or_else(|| Error::Protocol("plugin model event requires index".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ModelRequest, ModelSpec, ProjectedContent, PromptSpec, ToolCallContent, ToolResultContent,
    };

    #[test]
    fn projects_history_into_wire_messages() {
        let invocation = ModelInvocation {
            call_id: "call".into(),
            run_id: "run".into(),
            conversation_id: "conversation".into(),
            request: ModelRequest {
                native_responses: None,
                prompt: PromptSpec {
                    instructions: "be brief".into(),
                    tools: Vec::new(),
                },
                model: ModelSpec::new("plugin:p/c/m"),
                history: vec![
                    ProjectedMessage {
                        role: Role::User,
                        content: ProjectedContent::Parts(vec![ContentPart::Text {
                            text: "hi".into(),
                        }]),
                    },
                    ProjectedMessage {
                        role: Role::Assistant,
                        content: ProjectedContent::Assistant {
                            text: "".into(),
                            thinking: "t".into(),
                            replay_state: Some(ProviderReplayState {
                                provider_kind: "openai_responses".into(),
                                value: serde_json::json!({"items": []}),
                            }),
                            calls: vec![ToolCallContent {
                                index: 0,
                                call_id: "c1".into(),
                                name: "read".into(),
                                arguments: serde_json::json!({"path":"a"}),
                            }],
                        },
                    },
                    ProjectedMessage {
                        role: Role::Tool,
                        content: ProjectedContent::ToolResult(ToolResultContent {
                            call_id: "c1".into(),
                            name: "read".into(),
                            content: "data".into(),
                            is_error: false,
                            provider_parts: Vec::new(),
                        }),
                    },
                ],
            },
        };
        let request = serde_json::to_value(llm_request(&invocation).unwrap()).unwrap();
        assert_eq!(request["instructions"], "be brief");
        assert_eq!(request["latency"], "standard");
        assert_eq!(request["cacheKey"], "conversation");
        let messages = request["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(
            messages[1]["replayState"]["providerKind"],
            "openai_responses"
        );
        assert_eq!(messages[1]["toolCalls"][0]["callId"], "c1");
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["isError"], false);
    }

    #[test]
    fn wire_request_serializes_images_assistant_parts_tools_and_rejects_raw_tool_parts() {
        use base64::Engine;

        let mut model = ModelSpec::new("plugin:p/c/m");
        model.latency = ModelLatency::Ultrafast;
        model.max_output_tokens = Some(2048);
        model.reasoning.enabled = true;
        model.reasoning.effort = Some("high".into());
        let invocation = ModelInvocation {
            call_id: "call".into(),
            run_id: "run".into(),
            conversation_id: "conv-1".into(),
            request: ModelRequest {
                native_responses: Some(serde_json::json!({ "input": "hello" })),
                prompt: PromptSpec {
                    instructions: "be exact".into(),
                    tools: vec![ToolDefinition {
                        name: "read".into(),
                        description: "Read file".into(),
                        parameters: serde_json::json!({ "type": "object" }),
                        input_format: Some(crate::model::ToolInputFormat::Text),
                    }],
                },
                model,
                history: vec![
                    ProjectedMessage {
                        role: Role::System,
                        content: ProjectedContent::Parts(vec![ContentPart::Text {
                            text: "sys".into(),
                        }]),
                    },
                    ProjectedMessage {
                        role: Role::User,
                        content: ProjectedContent::Parts(vec![
                            ContentPart::Text {
                                text: "look".into(),
                            },
                            ContentPart::Image {
                                mime_type: "image/png".into(),
                                data: vec![1, 2, 3, 4],
                            },
                        ]),
                    },
                    ProjectedMessage {
                        role: Role::Assistant,
                        content: ProjectedContent::Parts(vec![
                            ContentPart::Text { text: "a".into() },
                            ContentPart::Image {
                                mime_type: "image/png".into(),
                                data: vec![9],
                            },
                            ContentPart::Text { text: "b".into() },
                        ]),
                    },
                ],
            },
        };
        let encoded = serde_json::to_value(llm_request(&invocation).unwrap()).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "instructions": "be exact",
                "nativeResponses": { "input": "hello" },
                "messages": [
                    { "role": "system", "content": [{ "type": "text", "text": "sys" }] },
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": "look" },
                            {
                                "type": "image",
                                "mediaType": "image/png",
                                "dataBase64": STANDARD.encode([1_u8, 2, 3, 4]),
                            }
                        ]
                    },
                    {
                        "role": "assistant",
                        "text": "ab",
                        "thinking": "",
                        "replayState": null,
                        "toolCalls": []
                    }
                ],
                "tools": [
                    {
                        "name": "read",
                        "description": "Read file",
                        "parameters": { "type": "object" }
                    }
                ],
                "reasoning": { "enabled": true, "effort": "high" },
                "latency": "ultrafast",
                "maxOutputTokens": 2048,
                "cacheKey": "conv-1"
            })
        );

        let invalid = ModelInvocation {
            request: ModelRequest {
                history: vec![ProjectedMessage {
                    role: Role::Tool,
                    content: ProjectedContent::Parts(vec![ContentPart::Text {
                        text: "bad".into(),
                    }]),
                }],
                ..invocation.request
            },
            ..invocation
        };
        assert!(llm_request(&invalid).is_err());
    }

    #[test]
    fn parses_plugin_events_into_model_events() {
        assert_eq!(
            model_event(&serde_json::json!({"type":"text-delta","text":"hi"})).unwrap(),
            ModelEvent::TextDelta("hi".into())
        );
        assert_eq!(
            model_event(&serde_json::json!({"type":"done","reason":"tool-use"})).unwrap(),
            ModelEvent::Done(FinishReason::ToolUse)
        );
        let usage = model_event(&serde_json::json!({
            "type":"usage",
            "usage":{"inputTokens":10,"outputTokens":2,"cacheReadTokens":4}
        }))
        .unwrap();
        assert_eq!(
            usage,
            ModelEvent::Usage(Usage {
                input_tokens: Some(10),
                context_input_tokens: Some(10),
                output_tokens: Some(2),
                total_tokens: None,
                cache_read_tokens: Some(4),
                cache_write_tokens: None,
                reasoning_tokens: None,
            })
        );
        assert!(model_event(&serde_json::json!({"type":"mystery"})).is_err());
    }
}
