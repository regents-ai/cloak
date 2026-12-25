//! Fluence prices and limits depend on the protocol and the retention setting.
use crate::{DoorFailure, openai_compat::OpenAiCompatHooks};
use serde_json::{Value, json};

pub(super) struct FluenceHooks;

impl OpenAiCompatHooks for FluenceHooks {
    fn provider_id(&self) -> &'static str {
        "fluence"
    }

    fn base_url(&self) -> String {
        "https://api.fluence.cloud/v1".into()
    }

    fn models_path(&self) -> &'static str {
        "/models?zdr=true"
    }

    fn prepare_chat_body(&self, body: &mut Value) -> Result<(), DoorFailure> {
        let obj = super::prepare_keyed_chat(body)?;
        if obj.get("zdr").is_some_and(|v| v != true) {
            return Err(DoorFailure::bad_request(
                "fluence_zdr_unavailable",
                "Fluence requires zero data retention.",
            ));
        }
        obj.insert("zdr".into(), json!(true));
        Ok(())
    }

    fn normalize_models(&self, body: Vec<u8>) -> Result<Vec<u8>, DoorFailure> {
        super::chat_models_only(&body, |row| {
            if row["zero_data_retention"] != true
                || !row["protocols"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|p| p == "chat/completions"))
            {
                return false;
            }
            if let Some(tools) = row["tools"].as_bool() {
                row["supports_tools"] = json!(tools);
            }
            for field in ["pricing", "pricing_tiers"] {
                row[field] = row["protocol_pricing"]["chat/completions"][field].clone();
            }
            for key in ["context_length", "max_output_tokens"] {
                if let Some(value) = row["protocol_limits"]["chat/completions"][key].as_u64() {
                    row[key] = json!(value);
                }
            }
            true
        })
    }

    fn check_chat_headers(
        &self,
        headers: &std::collections::BTreeMap<String, String>,
    ) -> Result<(), DoorFailure> {
        if !headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("x-fluence-zdr") && v.trim() == "true")
        {
            return Err(DoorFailure::bad_gateway(
                "zdr_unavailable",
                "Fluence didn’t confirm zero retention. Check usage before retrying.",
            ));
        }
        Ok(())
    }

    fn map_http_error(&self, status: u16, _: &[u8]) -> DoorFailure {
        if status == 503 {
            return DoorFailure::unavailable(
                "fluence_zdr_unavailable",
                "No zero-retention route is available. Try later.",
            );
        }
        super::keyed_chat_error("Fluence", status)
    }
}
