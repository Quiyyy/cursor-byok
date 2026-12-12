//! Model-query body and optional numeric projections. Headers and URL parameters stay private.
use crate::{Error, Result};
use prost::encoding::{
    decode_key, decode_length_delimiter, decode_varint, skip_field, DecodeContext, WireType,
    MAX_TAG,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Selectors = BTreeMap<String, BTreeMap<String, Vec<u32>>>;

#[derive(Default, Deserialize)]
#[serde(try_from = "Selectors")]
pub(crate) struct RequestFields(Selectors);

impl TryFrom<Selectors> for RequestFields {
    type Error = Error;
    fn try_from(selectors: Selectors) -> Result<Self> {
        for (method, fields) in &selectors {
            if !matches!(
                method.as_str(),
                "GetDefaultModel"
                    | "GetDefaultModelNudgeData"
                    | "GetNewChatNudgeParameterizedModelPicker"
            ) {
                return Err(Error::Config(format!(
                    "Unsupported defaultModelRequestFields method {method}"
                )));
            }
            for (name, path) in fields {
                if name.is_empty()
                    || path.is_empty()
                    || path.iter().any(|n| !(1..=MAX_TAG).contains(n))
                {
                    return Err(Error::Config(format!(
                        "Invalid protobuf field path in defaultModelRequestFields.{method}.{name}"
                    )));
                }
            }
        }
        Ok(Self(selectors))
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ModelRequest {
    pub path: String,
    pub payload: Vec<u8>,
    pub fields: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequestExample {
    pub method: String,
    pub payload: Vec<u8>,
}

impl RequestFields {
    pub fn project(&self, method: &str, path: &str, payload: &[u8]) -> Result<ModelRequest> {
        let mut fields = BTreeMap::new();
        if let Some(selectors) = self.0.get(method) {
            for (name, tags) in selectors {
                let values = numbers_at(payload, tags)?;
                if !values.is_empty() {
                    fields.insert(name.clone(), values);
                }
            }
        }
        Ok(ModelRequest {
            path: path.to_owned(),
            payload: payload.to_vec(),
            fields,
        })
    }
}

// Traverse only declared nested messages. Never interpret string fields as scalar values.
fn numbers_at(payload: &[u8], tags: &[u32]) -> Result<Vec<String>> {
    let mut messages = vec![payload];
    let mut values = Vec::new();
    for (level, target) in tags.iter().enumerate() {
        let leaf = level + 1 == tags.len();
        let mut next = Vec::new();
        for mut message in messages {
            while !message.is_empty() {
                let (tag, wire) = decode_key(&mut message)?;
                match (tag == *target, leaf, wire) {
                    (true, true, WireType::Varint) => {
                        values.push(decode_varint(&mut message)?.to_string())
                    }
                    (true, false, WireType::LengthDelimited) => {
                        let len = decode_length_delimiter(&mut message)?;
                        let (nested, tail) = message
                            .split_at_checked(len)
                            .ok_or_else(|| Error::Protocol("Truncated model query field".into()))?;
                        next.push(nested);
                        message = tail;
                    }
                    _ => skip_field(wire, tag, &mut message, DecodeContext::default())?,
                }
            }
        }
        if next.is_empty() {
            break;
        }
        messages = next;
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projects_only_selected_numbers_with_order_and_full_u64_precision() {
        let fields: RequestFields =
            serde_json::from_value(json!({"GetDefaultModel":{"versions":[5,1],"absent":[1]}}))
                .unwrap();
        let mut body = vec![10, 3, b'a', b'b', b'c', 42, 4, 8, 2, 8, 3, 42, 11, 8];
        prost::encoding::encode_varint(u64::MAX, &mut body);
        let request = fields.project("GetDefaultModel", "/test", &body).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"path":"/test","payload":body,"fields":{"versions":["2","3","18446744073709551615"]}})
        );
        assert!(fields
            .project("GetDefaultModel", "/test", &[42, 9, 8, 1])
            .is_err());
        assert!(
            serde_json::from_value::<RequestFields>(json!({"GetDefaultModel":{"bad":[0]}}))
                .is_err()
        );
        assert!(serde_json::from_value::<RequestFields>(json!({"Other":{"bad":[1]}})).is_err());
        // Older snapshots ignore request contents, including unknown encodings.
        assert!(RequestFields::default()
            .project("GetDefaultModel", "/test", &[255])
            .unwrap()
            .fields
            .is_empty());
    }
}
