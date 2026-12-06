//! Zero-network local self-test (`SecretFirewallDemo`, macOS 0.7.0 parity).
//! Runs `PrivacyShield` strictly in-memory on synthetic Stripe + AWS tokens
//! (`0 bytes sent`) and verifies reversible PII masking + local restore.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::privacy_shield::{PrivacyShield, PrivacyShieldError, PrivacyShieldPolicy, RedactionMap};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFirewallDemoResult {
    pub secret_blocked: bool,
    pub bytes_sent: usize,
    pub detected_secret_kinds: Vec<String>,
    pub sample_pii_input: String,
    pub masked_pii_output: String,
    pub restored_pii_output: String,
    pub pii_roundtrip_exact: bool,
    pub shielded_entity_count: usize,
    pub summary: String,
}

/// Runs the deterministic zero-network Privacy Shield self-test completely in memory.
pub fn run_secret_firewall_demo() -> SecretFirewallDemoResult {
    let policy = PrivacyShieldPolicy {
        block_secrets: true,
        mask_entities: true,
        private_terms: vec!["Northstar Holdings".to_string()],
        ..PrivacyShieldPolicy::default()
    };

    // 1. Secret blocking check using runtime-assembled synthetic test fixtures (never real credentials)
    let synthetic_stripe = format!(
        "{}_{}_{}",
        "sk", "live", "51NxTestFixture000000000000000000"
    );
    let synthetic_aws = format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE");
    let synthetic_secret_prompt =
        format!("Deploy using Stripe key {synthetic_stripe} and AWS {synthetic_aws}.");
    let secret_payload = serde_json::to_vec(&json!({
        "model": "demo-zero-network",
        "messages": [{"role": "user", "content": synthetic_secret_prompt}],
    }))
    .unwrap_or_default();
    let mut secret_map = RedactionMap::default();
    let (secret_blocked, detected_secret_kinds) =
        match PrivacyShield::protect_request_json(&secret_payload, &mut secret_map, &policy) {
            Err(PrivacyShieldError::SecretBlocked { kinds, .. }) => (true, kinds),
            _ => (false, Vec::new()),
        };

    // 2. Reversible PII masking & restore check through the exact Door JSON protection path
    let sample_pii_input = "Email alex.mercer@northstar.example about /Users/alex/Documents/northstar-q4.pdf for Northstar Holdings.";
    let pii_payload = serde_json::to_vec(&json!({
        "model": "demo-zero-network",
        "messages": [{"role": "user", "content": sample_pii_input}],
    }))
    .unwrap_or_default();
    let mut pii_map = RedactionMap::default();
    let (masked_pii_output, shielded_entity_count) =
        match PrivacyShield::protect_request_json(&pii_payload, &mut pii_map, &policy) {
            Ok(protected) => {
                let extracted = serde_json::from_slice::<Value>(&protected.data)
                    .ok()
                    .and_then(|v| {
                        v.get("messages")
                            .and_then(Value::as_array)
                            .and_then(|arr| arr.first())
                            .and_then(|m| m.get("content"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| sample_pii_input.to_string());
                (extracted, protected.masked_count)
            }
            Err(_) => (sample_pii_input.to_string(), 0),
        };
    let restored = pii_map.restore(&masked_pii_output);
    let pii_roundtrip_exact = restored == sample_pii_input && masked_pii_output != sample_pii_input;

    let summary = if secret_blocked && pii_roundtrip_exact {
        format!(
            "Passed (0 bytes sent): blocked {} secret type(s) and reversibly masked/restored {} private item(s).",
            detected_secret_kinds.len(),
            shielded_entity_count
        )
    } else {
        "Privacy Shield self-test reported an unexpected mismatch.".to_string()
    };

    SecretFirewallDemoResult {
        secret_blocked,
        bytes_sent: 0,
        detected_secret_kinds,
        sample_pii_input: sample_pii_input.to_string(),
        masked_pii_output,
        restored_pii_output: restored,
        pii_roundtrip_exact,
        shielded_entity_count,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_network_firewall_demo_blocks_secrets_and_roundtrips_pii() {
        let res = run_secret_firewall_demo();
        assert!(res.secret_blocked);
        assert_eq!(res.bytes_sent, 0);
        assert!(res.detected_secret_kinds.len() >= 2);
        assert!(
            !res.masked_pii_output
                .contains("alex.mercer@northstar.example")
        );
        assert!(!res.masked_pii_output.contains("Northstar Holdings"));
        assert!(res.pii_roundtrip_exact);
        assert_eq!(res.restored_pii_output, res.sample_pii_input);
    }
}
