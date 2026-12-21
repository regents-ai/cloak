//! Provider reports only. A transaction reference still requires separate on-chain verification.
use serde::Serialize;

use crate::surplus::BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD;

use super::{
    MINIMUM, PROTOCOL_MAX_MICRO_USD, Result, header_json, parse_uint64_decimal, route, valid_hash,
    valid_payer,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    pub transaction: String,
    pub success: bool,
    pub amount_micro_usd: Option<u64>,
}

pub fn response(header: &str, payer: &str, network: &str, gross: u64) -> Result<Response> {
    response_capped(
        header,
        payer,
        network,
        gross,
        BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD,
    )
}

pub fn response_capped(
    header: &str,
    payer: &str,
    network: &str,
    gross: u64,
    cap_micro_usd: u64,
) -> Result<Response> {
    route(network)?;
    let v = header_json(header)?;
    let success = v["success"].as_bool().ok_or("Missing payment status.")?;
    let tx = v["transaction"]
        .as_str()
        .ok_or("Missing payment transaction.")?;
    let reported = v
        .get("amount")
        .map(|n| {
            n.as_str()
                .and_then(|s| parse_uint64_decimal(s).ok())
                .ok_or("Invalid payment amount.")
        })
        .transpose()?;
    let cap = cap_micro_usd.min(PROTOCOL_MAX_MICRO_USD);
    if cap < MINIMUM
        || !(MINIMUM..=cap).contains(&gross)
        || !valid_payer(payer)
        || !valid_hash(tx)
        || v["network"] != network
        || v.get("payer")
            .is_some_and(|p| !p.as_str().is_some_and(|s| s.eq_ignore_ascii_case(payer)))
        || reported.is_some_and(|amount| amount != gross)
        || success && v.get("errorReason").is_some()
    {
        return Err("The payment report does not match this request.".into());
    }
    Ok(Response {
        transaction: tx.to_ascii_lowercase(),
        success,
        amount_micro_usd: reported,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refund {
    pub transaction: Option<String>,
    pub amount_micro_usd: u64,
    pub charged_micro_usd: u64,
}

// Exact decimal USD parsing into micro-USD (up to 6 fractional digits). Never round.
fn micro_usd(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let (whole_str, frac_str) = match text.split_once('.') {
        Some((w, f)) => {
            if w.is_empty() || !(1..=6).contains(&f.len()) {
                return None;
            }
            (w, Some(f))
        }
        None => (text, None),
    };
    if (whole_str.len() > 1 && whole_str.starts_with('0'))
        || !whole_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole = whole_str.parse::<u64>().ok()?.checked_mul(1_000_000)?;
    let frac = match frac_str {
        None => 0,
        Some(digits) => {
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits
                .parse::<u64>()
                .ok()?
                .checked_mul(10u64.pow(6 - digits.len() as u32))?
        }
    };
    whole.checked_add(frac)
}

pub fn refund(line: &str, gross: u64) -> Result<Refund> {
    refund_capped(line, gross, BOUNDLESS_X402_DEFAULT_MAX_TURN_MICRO_USD)
}

pub fn refund_capped(line: &str, gross: u64, cap_micro_usd: u64) -> Result<Refund> {
    let invalid = "Invalid Boundless refund report.";
    let line = line.strip_suffix('\n').unwrap_or(line);
    let (charged, tail) = line
        .strip_suffix('\r')
        .unwrap_or(line)
        .strip_prefix(": x402 charged ")
        .and_then(|s| s.split_once(" USD; refund "))
        .ok_or(invalid)?;
    let (amount, suffix) = tail.split_once(" USD").ok_or(invalid)?;
    let charged_micro_usd = micro_usd(charged).ok_or(invalid)?;
    let amount_micro_usd = micro_usd(amount).ok_or(invalid)?;
    let cap = cap_micro_usd.min(PROTOCOL_MAX_MICRO_USD);
    if cap < MINIMUM
        || !(MINIMUM..=cap).contains(&gross)
        || charged_micro_usd.checked_add(amount_micro_usd) != Some(gross)
        || (charged_micro_usd != 0 && charged_micro_usd < MINIMUM)
    {
        return Err("The refund report does not match this payment.".into());
    }
    let transaction = if suffix.is_empty() {
        None
    } else {
        let hash = suffix
            .strip_prefix(" tx ")
            .filter(|tx| valid_hash(tx) && amount_micro_usd > 0)
            .ok_or(invalid)?;
        Some(hash.to_ascii_lowercase())
    };
    Ok(Refund {
        transaction,
        amount_micro_usd,
        charged_micro_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;

    const PAYER: &str = "0x1111111111111111111111111111111111111111";
    const TX: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn response_validates_fields_and_preserves_false_success() {
        let ok_hdr = STANDARD.encode(
            json!({
                "success": true,
                "transaction": TX,
                "network": "eip155:8453",
                "payer": PAYER,
                "amount": "50000"
            })
            .to_string(),
        );
        let parsed = response(&ok_hdr, PAYER, "eip155:8453", 50_000).unwrap();
        assert!(parsed.success);
        assert_eq!(parsed.transaction, TX);
        assert_eq!(parsed.amount_micro_usd, Some(50_000));

        // Preserves success: false so callers refuse to stamp reportedTransaction.
        let failed_hdr = STANDARD.encode(
            json!({
                "success": false,
                "transaction": TX,
                "network": "eip155:8453",
                "payer": PAYER,
                "errorReason": "insufficient_balance"
            })
            .to_string(),
        );
        let failed = response(&failed_hdr, PAYER, "eip155:8453", 50_000).unwrap();
        assert!(!failed.success);

        // Rejects success: true with errorReason or mismatched amount.
        let inconsistent = STANDARD.encode(
            json!({
                "success": true,
                "transaction": TX,
                "network": "eip155:8453",
                "errorReason": "conflict"
            })
            .to_string(),
        );
        assert!(response(&inconsistent, PAYER, "eip155:8453", 50_000).is_err());
    }

    #[test]
    fn micro_usd_supports_whole_and_sub_dollar_without_rounding() {
        assert_eq!(micro_usd("0"), Some(0));
        assert_eq!(micro_usd("0.001"), Some(1_000));
        assert_eq!(micro_usd("0.0485"), Some(48_500));
        assert_eq!(micro_usd("1"), Some(1_000_000));
        assert_eq!(micro_usd("1.25"), Some(1_250_000));
        assert_eq!(micro_usd("12.345678"), Some(12_345_678));
        // Rejects >6 fractional digits, leading zeros, and negative signs.
        assert_eq!(micro_usd("0.0000001"), None);
        assert_eq!(micro_usd("00.5"), None);
        assert_eq!(micro_usd("-0.5"), None);
        assert_eq!(micro_usd("1."), None);
    }

    #[test]
    fn refund_parses_valid_sse_comment_and_rejects_mismatched_totals() {
        let line = format!(": x402 charged 0.002 USD; refund 0.048 USD tx {TX}\r\n");
        let parsed = refund(&line, 50_000).unwrap();
        assert_eq!(parsed.charged_micro_usd, 2_000);
        assert_eq!(parsed.amount_micro_usd, 48_000);
        assert_eq!(parsed.transaction.as_deref(), Some(TX));

        // Zero refund without tx hash.
        let exact = ": x402 charged 0.05 USD; refund 0 USD";
        let parsed_exact = refund(exact, 50_000).unwrap();
        assert_eq!(parsed_exact.amount_micro_usd, 0);
        assert_eq!(parsed_exact.transaction, None);

        // Sum != gross must fail.
        assert!(refund(": x402 charged 0.01 USD; refund 0.01 USD", 50_000).is_err());
    }
}
