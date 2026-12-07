//! Zero-network local self-test (`SecretFirewallDemo`, macOS 0.7.0 parity).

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

fn demo_payload(content: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "model": "demo-zero-network", "messages": [{"role": "user", "content": content}] })).unwrap_or_default()
}

/// Runs the deterministic zero-network Privacy Shield self-test completely in memory.
pub fn run_secret_firewall_demo() -> SecretFirewallDemoResult {
    let policy = PrivacyShieldPolicy {
        block_secrets: true,
        mask_entities: true,
        private_terms: vec!["Northstar Holdings".into()],
        ..PrivacyShieldPolicy::default()
    };

    let stripe = format!("{}_{}_{}", "sk", "live", "51NxTestFixture000000000000000000");
    let aws = format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE");
    let secret_payload = demo_payload(&format!("Deploy using Stripe key {stripe} and AWS {aws}."));
    let (secret_blocked, detected_secret_kinds) =
        match PrivacyShield::protect_request_json(&secret_payload, &mut RedactionMap::default(), &policy) {
            Err(PrivacyShieldError::SecretBlocked { kinds, .. }) => (true, kinds),
            _ => (false, Vec::new()),
        };

    let sample = "Email alex.mercer@northstar.example about /Users/alex/Documents/northstar-q4.pdf for Northstar Holdings.";
    let mut pii_map = RedactionMap::default();
    let (masked_pii_output, shielded_entity_count) =
        match PrivacyShield::protect_request_json(&demo_payload(sample), &mut pii_map, &policy) {
            Ok(p) => {
                let extracted = serde_json::from_slice::<Value>(&p.data)
                    .ok()
                    .and_then(|v| v.get("messages")?.as_array()?.first()?.get("content")?.as_str().map(str::to_string))
                    .unwrap_or_else(|| sample.into());
                (extracted, p.masked_count)
            }
            Err(_) => (sample.into(), 0),
        };
    let restored = pii_map.restore(&masked_pii_output);
    let pii_roundtrip_exact = restored == sample && masked_pii_output != sample;
    let summary = if secret_blocked && pii_roundtrip_exact {
        format!("Passed (0 bytes sent): blocked {} secret type(s) and reversibly masked/restored {shielded_entity_count} private item(s).", detected_secret_kinds.len())
    } else {
        "Privacy Shield self-test reported an unexpected mismatch.".into()
    };

    SecretFirewallDemoResult {
        secret_blocked, bytes_sent: 0, detected_secret_kinds,
        sample_pii_input: sample.into(), masked_pii_output, restored_pii_output: restored,
        pii_roundtrip_exact, shielded_entity_count, summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_network_firewall_demo_blocks_secrets_and_roundtrips_pii() {
        let res = run_secret_firewall_demo();
        assert!(res.secret_blocked && res.bytes_sent == 0 && res.detected_secret_kinds.len() >= 2);
        assert!(!res.masked_pii_output.contains("alex.mercer@northstar.example") && !res.masked_pii_output.contains("Northstar Holdings"));
        assert!(res.pii_roundtrip_exact && res.restored_pii_output == res.sample_pii_input);
    }
}
