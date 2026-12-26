//! Public, unsigned Starfish Beta proposals. Parsing and review do not open a wallet.
use crate::jcs::{parse_strict_json_no_dups, parse_uint64_decimal};
use crate::starfish::{STARFISH_MAINNET_LANDER, registry_snapshot};
use crate::starfish_live::{eip55_checksum, format_value_units, parse_address_strict};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const ACTIONS: [&str; 4] = ["deposit", "send", "withdraw", "emergencyExit"];
pub const ASSETS: [&str; 4] = ["ETH", "TAC", "DAI", "wstETH"];
const INVALID: &str = "Paste the original Starfish proposal or just its JSON.";
const AMOUNT: &str = "Use a positive decimal string with up to eight fractional digits.";
const ADDRESS: &str = "Use a full tacit2: address for Starfish Beta on Ethereum.";
const HEADER: &str = "Starfish Beta on Ethereum · Unsigned proposal";

/// The field order is also the order used for the compact JSON handoff.
/// Emergency recovery covers all assets and has no caller-selected destination.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct StarfishProposal {
    pub action: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub asset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
}

impl StarfishProposal {
    /// One unit is 1e-8 tokens for deposits or 1e-8 pool shares for sends and withdrawals.
    pub fn units(&self) -> Option<u64> {
        self.amount.as_deref().and_then(units)
    }

    pub fn canonical_json(&self) -> String {
        serde_json::to_string(self).expect("proposal contains only strings")
    }

    pub fn review_text(&self) -> String {
        let amount = self.amount.as_deref().unwrap_or_default();
        let asset = &self.asset;
        let to = self.recipient.as_deref().unwrap_or_default();
        let effect = match self.action.as_str() {
            "deposit" => format!(
                "Deposit {amount} {asset} into your wallet. Choose your own refund address. \
                 The deposit is public on Ethereum."
            ),
            "send" => {
                let Ok(short) = short_address(to) else {
                    return ADDRESS.into();
                };
                format!(
                    "Send {amount} {asset} pool shares. \
                     Verify the recipient’s short address independently.\n{short}"
                )
            }
            "withdraw" => format!(
                "Withdraw {amount} {asset} pool shares to {to}. \
                 The pool rate sets the payout. The address and payout are public on Ethereum."
            ),
            "emergencyExit" => String::from(
                "Exit all unspent notes across all assets to the bound payout address. \
                 Requires a frozen chain and reveals note details on Ethereum.",
            ),
            _ => return INVALID.into(),
        };
        format!("{HEADER}\n{effect}\nFees and balances unchecked. Nothing signed or sent.")
    }

    pub fn inbox_text(&self) -> String {
        format!(
            "{}\n\nReview in Cloak before approving. Keep this proposal private.\n{}",
            self.review_text(),
            self.canonical_json()
        )
    }
}

/// Accept JSON or the entire generated draft. Do not silently ignore edited review copy.
pub fn parse(raw: &str) -> Result<StarfishProposal, &'static str> {
    if raw.len() > 4096 {
        return Err(INVALID);
    }
    let text = raw.trim_matches([' ', '\r', '\n', '\t']);
    let draft = text.starts_with(HEADER);
    let body = if draft {
        text.lines().last().ok_or(INVALID)?
    } else {
        text
    };
    let value = parse_strict_json_no_dups(body.as_bytes()).map_err(|_| INVALID)?;
    let proposal = from_arguments(&value)?;
    if draft && proposal.inbox_text() != text.replace("\r\n", "\n") {
        return Err("The review and JSON differ. Ask for a new proposal.");
    }
    Ok(proposal)
}

/// Check the exact field set for each operation, including rejecting unused or null fields.
pub fn from_arguments(args: &Value) -> Result<StarfishProposal, &'static str> {
    let fields = args.as_object().ok_or(INVALID)?;
    let string = |key: &str| fields.get(key).and_then(Value::as_str);
    let action = string("action")
        .filter(|s| ACTIONS.contains(s))
        .ok_or("Choose deposit, send, withdraw or emergencyExit.")?;
    if action == "emergencyExit" {
        if fields.len() != 1 {
            return Err("Emergency exit takes only the action. It covers all assets.");
        }
        return Ok(StarfishProposal {
            action: action.into(),
            asset: String::new(),
            amount: None,
            recipient: None,
        });
    }
    let asset = string("asset")
        .filter(|s| ASSETS.contains(s))
        .ok_or("Choose ETH, TAC, DAI or wstETH.")?;
    let amount = string("amount").and_then(units).ok_or(AMOUNT)?;
    let recipient = match (action, string("recipient"), fields.len()) {
        ("deposit", None, 3) => None,
        ("send", Some(to), 4) => {
            short_address(to)?;
            Some(to.to_ascii_lowercase())
        }
        ("withdraw", Some(to), 4) => Some(withdrawal_address(to)?),
        _ => return Err("Deposits omit recipient. Sends and withdrawals require it. Omit extras."),
    };
    Ok(StarfishProposal {
        action: action.into(),
        asset: asset.into(),
        amount: Some(format_value_units(amount)),
        recipient,
    })
}

fn units(s: &str) -> Option<u64> {
    if s.len() > 21 || s.ends_with('.') {
        return None;
    }
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    if fraction.len() > 8 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole = parse_uint64_decimal(whole).ok()?.checked_mul(100_000_000)?;
    let part = format!("{fraction:0<8}").parse::<u64>().ok()?;
    whole.checked_add(part).filter(|&n| n > 0)
}

fn withdrawal_address(to: &str) -> Result<String, &'static str> {
    const BAD: &str = "Use a nonzero 0x Ethereum address. Check any mixed-case checksum.";
    if to.len() != 42 {
        return Err(BAD);
    }
    let addr = parse_address_strict(to, false).map_err(|_| BAD)?;
    // Block known contracts offline. The wallet still has to check live token addresses.
    let token = [
        "0x6b175474e89094c44da98b954eedeac495271d0f",
        "0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0",
    ];
    if token.iter().any(|s| s.eq_ignore_ascii_case(to))
        || registry_snapshot()
            .contracts
            .iter()
            .any(|c| c.address.eq_ignore_ascii_case(to))
    {
        return Err("Choose a payout address outside the known protocol and token contracts.");
    }
    Ok(eip55_checksum(&addr))
}

/// Check a full Starfish Beta address and return its comparison fingerprint.
/// Mirrors tacit_wallet_v2 Address::decode_for and encode_short for the pinned lander.
pub fn short_address(to: &str) -> Result<String, &'static str> {
    let (prefix, payload) = to.split_at_checked(7).ok_or(ADDRESS)?;
    if !prefix.eq_ignore_ascii_case("tacit2:") {
        return Err(ADDRESS);
    }
    let mut bytes = [0u8; 1254];
    hex::decode_to_slice(payload, &mut bytes).map_err(|_| ADDRESS)?;
    let lander = parse_address_strict(STARFISH_MAINNET_LANDER, false).map_err(|_| ADDRESS)?;
    let mut chain = [0u8; 32];
    chain[31] = 1;
    let binding = Sha256::new()
        .chain_update(b"tacit-v2-chain")
        .chain_update(chain)
        .chain_update(lander)
        .finalize();
    let checksum = Sha256::new()
        .chain_update(b"tacit-v2-address")
        .chain_update(binding)
        .chain_update(&bytes[..1250])
        .finalize();
    if bytes[0] != 2 || checksum[..4] != bytes[1250..] {
        return Err(ADDRESS);
    }
    let owner = bytes[1..33].as_chunks::<4>().0;
    let invalid = |&word: &[u8; 4]| u32::from_be_bytes(word) >= 0x7f00_0001;
    let scan = k256::PublicKey::from_sec1_bytes(&bytes[33..66]);
    if owner.iter().any(invalid) || scan.is_err() {
        return Err(ADDRESS);
    }
    // FIPS 203 encapsulation key modulus check. The final 32 bytes are the public seed.
    for &[a, b, c] in bytes[66..1218].as_chunks::<3>().0 {
        let x = u16::from(a) | (u16::from(b & 15) << 8);
        let y = u16::from(b >> 4) | (u16::from(c) << 4);
        if x >= 3329 || y >= 3329 {
            return Err(ADDRESS);
        }
    }
    let id = Sha256::new()
        .chain_update(b"tacit-v2-address-id")
        .chain_update(bytes)
        .finalize();
    Ok(format!("tacit2:{}", hex::encode(id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_amounts_and_canonical_round_trips() {
        let raw = r#"{"amount":"42.01000","asset":"ETH","action":"deposit"}"#;
        let deposit = parse(raw).unwrap();
        assert_eq!(deposit.units(), Some(4_201_000_000));
        assert_eq!(
            deposit.canonical_json(),
            r#"{"action":"deposit","asset":"ETH","amount":"42.01"}"#
        );
        assert_eq!(units("0.00000001"), Some(1));
        assert_eq!(units("184467440737.09551615"), Some(u64::MAX));
        for invalid in [
            "",
            "0",
            "0.00000000",
            ".1",
            "1.",
            "01",
            " 1",
            "1\n",
            "1e8",
            "+1",
            "-1",
            "1.000000001",
            "184467440737.09551616",
            "184467440738",
        ] {
            assert_eq!(units(invalid), None, "{invalid}");
        }
        for asset in ASSETS {
            let input = json!({"action":"deposit", "asset":asset, "amount":"10"});
            let draft = from_arguments(&input).unwrap().inbox_text();
            assert_eq!(serde_json::to_value(parse(&draft).unwrap()).unwrap(), input);
            assert!(parse(&draft.replace("Deposit 10", "Deposit 1")).is_err());
            assert!(parse(&draft.replace("10\"", "1\"")).is_err());
            assert!(parse(&draft.replace('\n', "\r\n")).is_ok());
        }
        let exit = r#"{"action":"emergencyExit"}"#;
        let recovery = parse(exit).unwrap();
        assert_eq!(recovery.units(), None);
        assert_eq!(recovery.canonical_json(), exit);
        assert!(recovery.review_text().contains("all assets"));
    }

    #[test]
    fn no_ambiguous_fields_or_caller_selected_recovery_parameters() {
        for bad in [
            r#"{"action":"deposit","amount":"1","amount":"2","asset":"ETH"}"#,
            r#"{"action":"deposit","amount":"1","asset":"ETH","recipient":null}"#,
            r#"{"action":"deposit","amount":"1","asset":"ETH","seed":"example"}"#,
            r#"{"action":"deposit","amount":1,"asset":"ETH"}"#,
            r#"{"action":"deposit","amount":"1","asset":"USDC"}"#,
            r#"{"action":"withdraw","amount":"1","asset":"ETH"}"#,
            r#"{"action":"send","amount":"1","asset":"ETH","recipient":"name.eth"}"#,
            r#"{"action":"emergencyExit","recipient":"0x0000"}"#,
            r#"{"action":"emergencyExit","asset":"DAI"}"#,
            r#"{"action":"emergencyExit","amount":null}"#,
            r#"{"action":"emergencyExit","execute":true}"#,
            r#"{"action":"emergencyExit"} {}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&" ".repeat(4097)).is_err());
    }

    #[test]
    fn withdrawals_require_a_checked_public_destination() {
        let to = "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
        let request = json!({
            "action":"withdraw", "asset":"wstETH", "amount":"0.01", "recipient":to.to_lowercase()
        });
        let proposal = from_arguments(&request).unwrap();
        assert_eq!(proposal.recipient.as_deref(), Some(to));
        assert!(proposal.review_text().contains("0.01 wstETH pool shares"));
        assert!(proposal.review_text().contains(to));
        for invalid in [
            "0x0000000000000000000000000000000000000000",
            "0x5AAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "0x6b175474e89094c44da98b954eedeac495271d0f",
            "0x0000000000004a589ba6e2eda4b4f4909bba600c",
            "0x5aAe",
            "name.eth",
            STARFISH_MAINNET_LANDER,
        ] {
            assert!(withdrawal_address(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn upstream_beta_receive_address_round_trips() {
        let to = include_str!("../tests/fixtures/starfish-beta-address.txt").trim();
        let expected = "tacit2:4041e71f6d3fbd2aa604e02d5dce882b3f094b5d7767fd5828f82282ab8006e9";
        assert_eq!(short_address(to).unwrap(), expected);
        let args = json!({"action":"send", "asset":"ETH", "amount":"0.2", "recipient":to});
        let draft = from_arguments(&args).unwrap().inbox_text();
        assert!(draft.contains(expected));
        assert_eq!(serde_json::to_value(parse(&draft).unwrap()).unwrap(), args);
    }

    #[test]
    fn full_beta_address_matches_upstream_and_checks_public_key_encodings() {
        // Synthetic public fields. Checksums from tacit2-id.js, short form from
        // tacit_wallet_v2.shortAddressOf at 7bacc0a480fa. No wallet or network.
        let scan = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let payload = format!("02{}{scan}{}", "01".repeat(32), "01".repeat(1184));
        let to = format!("tacit2:{payload}81dd7aac");
        let short = "tacit2:a0c327e437fb8486d7e5351e936fefc59fea1d0ab735eae2f1065e76367cee8e";
        let request = json!({
            "action":"send", "asset":"TAC", "amount":"0.00000001", "recipient":to.to_uppercase()
        });
        let proposal = from_arguments(&request).unwrap();
        assert_eq!(proposal.recipient.as_deref(), Some(to.as_str()));
        assert!(proposal.review_text().contains(short));
        assert!(crate::PrivacyShield::detect_secrets(&proposal.inbox_text()).is_empty());
        assert_eq!(parse(&proposal.inbox_text()).unwrap(), proposal);
        assert!(short_address(short).is_err());
        // Each bad key below has a valid checksum for its mutated bytes.
        for (index, replacement, sum) in [
            (0, "01", "e80307ff"),  // wrong version
            (1, "80", "18bc6b1a"),  // noncanonical owner
            (33, "00", "ffb1d78a"), // invalid compressed point
            (67, "0d", "000c8d7a"), // coefficient 3329
            (68, "ff", "420c1c0d"), // high coefficient
            (0, "02", "928f5c1b"),  // checksum for chain 31337
        ] {
            let mut body = payload.clone();
            body.replace_range(index * 2..index * 2 + 2, replacement);
            assert!(short_address(&format!("tacit2:{body}{sum}")).is_err());
        }
    }
}
