//! Exact additional POST routes for model metadata. An alias selects a handler,
//! never an upstream host, a request rewrite or a management operation.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum ModelRpc {
    AvailableModels,
    GetUsableModels,
    GetDefaultModel,
    GetDefaultModelNudgeData,
    GetNewChatNudgeParameterizedModelPicker,
    /// Package-defined, local read-only query over the public model catalog.
    ModelQuery,
}

pub(crate) const BUILTIN: &[(&str, ModelRpc)] = &[
    (
        "/aiserver.v1.AiService/AvailableModels",
        ModelRpc::AvailableModels,
    ),
    (
        "/agent.v1.AgentService/GetUsableModels",
        ModelRpc::GetUsableModels,
    ),
    (
        "/aiserver.v1.AiService/GetUsableModels",
        ModelRpc::GetUsableModels,
    ),
    (
        "/aiserver.v1.AiService/GetDefaultModel",
        ModelRpc::GetDefaultModel,
    ),
    (
        "/aiserver.v1.AiService/GetDefaultModelNudgeData",
        ModelRpc::GetDefaultModelNudgeData,
    ),
    (
        "/agent.v1.AgentService/GetNewChatNudgeParameterizedModelPicker",
        ModelRpc::GetNewChatNudgeParameterizedModelPicker,
    ),
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "BTreeMap<String, ModelRpc>")]
pub(crate) struct ModelRpcAliases(BTreeMap<String, ModelRpc>);

impl TryFrom<BTreeMap<String, ModelRpc>> for ModelRpcAliases {
    type Error = Error;
    fn try_from(mut entries: BTreeMap<String, ModelRpc>) -> Result<Self> {
        static RPC_PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"\A/(?:[a-zA-Z_][a-zA-Z0-9_]*\.)+[a-zA-Z_][a-zA-Z0-9_]*/[a-zA-Z_][a-zA-Z0-9_]*\z",
            )
            .expect("literal protobuf method path regex")
        });
        for (path, handler) in &entries {
            if let Some((_, existing)) = BUILTIN.iter().find(|(known, _)| *known == path) {
                if existing != handler {
                    return Err(Error::Config(format!(
                        "modelRpcAliases conflicts with built-in route {path}"
                    )));
                }
                continue;
            }
            // The adapter owns the names, including future namespaces and verbs.
            // Only exact metadata routes may be added; credentials, account and
            // unrelated editor services never enter the model adapter.
            let name = path.to_ascii_lowercase();
            let operation = name.rsplit('.').next().unwrap_or_default();
            if !RPC_PATH.is_match(path)
                || crate::cursor::services::tab::is_tab_path(path)
                || !["model", "catalog", "picker"]
                    .iter()
                    .any(|part| operation.contains(part))
                || [
                    "auth",
                    "credential",
                    "billing",
                    "account",
                    "dashboard",
                    "payment",
                    "subscription",
                    "entitlement",
                    "accesstoken",
                    "refreshtoken",
                    "apikey",
                    "privacy",
                ]
                .iter()
                .any(|part| name.contains(part))
            {
                return Err(Error::Config(format!(
                    "modelRpcAliases requires an exact model lookup RPC path: {path}"
                )));
            }
        }
        for (path, _) in BUILTIN {
            entries.remove(*path);
        }
        Ok(Self(entries))
    }
}

impl ModelRpcAliases {
    #[cfg(test)]
    pub(crate) fn contains(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }
    pub(crate) fn get(&self, path: &str) -> Option<ModelRpc> {
        self.0.get(path).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_exact_model_aliases_and_preserves_builtin_ownership() {
        let new = "/aiserver.v2.ModelService/GetPreferredModel";
        let parse =
            |path: &str, rpc| ModelRpcAliases::try_from(BTreeMap::from([(path.to_owned(), rpc)]));
        assert!(parse(new, ModelRpc::GetDefaultModel).unwrap().contains(new));
        let custom = "/editor.v3.ModelIndex/ListFamilies";
        assert_eq!(
            parse(custom, ModelRpc::ModelQuery).unwrap().get(custom),
            Some(ModelRpc::ModelQuery)
        );
        for path in [
            "/aiserver.v2.ModelService/GetModelDirectory",
            "/cursor.runtime.v3beta.ModelIndex/DiscoverEntries",
            "/editor.v4.Composer/ResolvePickerRows",
        ] {
            assert_eq!(
                parse(path, ModelRpc::AvailableModels).unwrap().get(path),
                Some(ModelRpc::AvailableModels)
            );
        }
        assert_eq!(
            parse(BUILTIN[0].0, BUILTIN[0].1).unwrap(),
            ModelRpcAliases::default()
        );
        for invalid in [
            BUILTIN[0].0,
            "/aiserver.v1.AuthService/GetPreferredModel",
            "/aiserver.v1.CppService/AvailableModels",
            "/editor.v3.ModelService/GetCredentials",
            "/editor.v3.ModelService/../GetModelDirectory",
            "/agent.v2.ModelService/GetModelAuthorization",
            "/aiserver.v2.AiService/GetModelBillingData",
            "/__byok-api__/api/models",
            "/agent.v1.AgentService/RunSSE",
            "/aiserver.v2.ModelService/GetModel?url=elsewhere",
            "/aiserver.v2.ModelService/{method}",
            "https://other.test/get",
        ] {
            assert!(
                parse(invalid, ModelRpc::GetDefaultModel).is_err(),
                "{invalid}"
            );
        }
    }
}
