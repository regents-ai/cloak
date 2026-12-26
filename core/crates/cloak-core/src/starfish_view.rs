//! Validate the offline worker's address card or scan report for display only.
//! No receipt, draft or review from this module authorizes spending.
use crate::jcs::parse_uint64_decimal;
use crate::starfish::STARFISH_MAINNET_LANDER;
use crate::starfish_live::{format_value_units, parse_bytes32_strict};
use crate::starfish_proposal::{ASSETS, short_address};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Report {
    schema: String,
    chain_id: u64,
    lander: String,
    address: String,
    fingerprint: String,
    height: Option<u64>,
    state: Option<String>,
    frozen: Option<bool>,
    balances: Option<[Balance; 4]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Balance {
    asset: String,
    shares: String,
    exit_units: Option<String>,
    unspent: u64,
}

pub struct WalletView {
    pub address: String,
    pub fingerprint: String,
    pub summary: String,
}

const INVALID: &str =
    "Choose a Starfish Beta address card or wallet report from the offline worker.";

pub fn read_view(input: &str) -> Result<WalletView, &'static str> {
    if input.len() > 8192 {
        return Err(INVALID);
    }
    let report: Report = serde_json::from_str(input).map_err(|_| INVALID)?;
    if report.schema != "cloak.starfish.view.v1"
        || report.chain_id != 1
        || report.lander != STARFISH_MAINNET_LANDER
        || short_address(&report.address)? != report.fingerprint
    {
        return Err(INVALID);
    }
    let summary = match (report.height, report.state, report.frozen, report.balances) {
        (None, None, None, None) => "Address card only · No balance scan".into(),
        (Some(height), Some(state), Some(frozen), Some(balances)) => {
            parse_bytes32_strict(&state, false).map_err(|_| INVALID)?;
            let status = if frozen {
                "Frozen · Review recovery"
            } else {
                "Exit estimates before spend fees"
            };
            let mut text = format!("Imported at block {height} · {status}");
            for (asset, row) in ASSETS.into_iter().zip(balances) {
                let shares = parse_uint64_decimal(&row.shares).map_err(|_| INVALID)?;
                if row.asset != asset
                    || row.unspent > shares
                    || (shares > 0 && row.unspent == 0)
                    || row.exit_units.is_some() == frozen
                {
                    return Err(INVALID);
                }
                text += &format!(
                    "\n{asset} · {} shares · {} notes",
                    format_value_units(shares),
                    row.unspent
                );
                if let Some(units) = row.exit_units {
                    let units = parse_uint64_decimal(&units).map_err(|_| INVALID)?;
                    text += &format!(" · ≈ {} {asset}", format_value_units(units));
                }
            }
            text
        }
        _ => return Err(INVALID),
    };
    Ok(WalletView {
        address: report.address,
        fingerprint: report.fingerprint,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn card_requires_the_upstream_fingerprint_and_complete_balances() {
        let mut card = json!({
            "address": include_str!("../tests/fixtures/starfish-beta-address.txt").trim(),
            "fingerprint": "tacit2:4041e71f6d3fbd2aa604e02d5dce882b3f094b5d7767fd5828f82282ab8006e9",
            "schema":"cloak.starfish.view.v1", "chainId":1, "lander":STARFISH_MAINNET_LANDER
        });
        assert!(
            read_view(&card.to_string())
                .unwrap()
                .summary
                .contains("No balance")
        );
        card["height"] = json!(1);
        assert!(read_view(&card.to_string()).is_err());
        card["state"] = json!(format!("0x{:064x}", 1));
        card["frozen"] = json!(false);
        card["balances"] = json!(
            ASSETS.map(|asset| json!({"asset":asset,"shares":"1","exitUnits":"0","unspent":1}))
        );
        assert!(
            read_view(&card.to_string())
                .unwrap()
                .summary
                .contains("0.00000001")
        );
        card["balances"][1]["asset"] = json!("ETH");
        assert!(read_view(&card.to_string()).is_err());
        card["balances"][1]["asset"] = json!("TAC");
        card["chainId"] = json!(31337);
        assert!(read_view(&card.to_string()).is_err());
        card["chainId"] = json!(1);
        card["fingerprint"] = json!("wrong");
        assert!(read_view(&card.to_string()).is_err());
    }
}
