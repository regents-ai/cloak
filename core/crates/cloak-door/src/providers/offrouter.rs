//! OffRouter prepaid keys. An encrypted upstream option does not encrypt this gateway request.
use crate::{DoorFailure, openai_compat::OpenAiCompatHooks};
use serde_json::{Value, json};

pub(super) struct OffRouterHooks;

impl OpenAiCompatHooks for OffRouterHooks {
    fn provider_id(&self) -> &'static str {
        "offrouter"
    }

    fn base_url(&self) -> String {
        "https://offrouter.org/v1".into()
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        super::prepare_keyed_chat(body)?;
        Ok(())
    }

    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        // The catalog lists input modalities separately from the gateway's function-call support.
        let tools = cloak_core::ProviderRegistry::bundled()
            .get(self.provider_id())
            .is_some_and(|provider| provider.capabilities.tools);
        super::chat_models_only(&body, |row| {
            if row["type"] != "chat" {
                return false;
            }
            if row.get("supports_tools").is_none() && row.get("capabilities").is_none() {
                row["supports_tools"] = json!(row["tools"].as_bool().unwrap_or(tools));
            }
            row["pricing"] = json!({
                "input": row["input_usdc_per_mtok"],
                "output": row["output_usdc_per_mtok"],
            });
            true
        })
    }

    fn map_http_error(&self, status: u16, _: &[u8]) -> DoorFailure {
        super::keyed_chat_error("OffRouter", status)
    }
}
