//! Pure SEAL Sepolia position-graph, validation, and status formatting helpers.

use cloak_core::seal::{SealAddressSummary, SealPositionSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealQuoteDisplayKind {
    Deposit,
    Convert,
    Withdraw,
}

pub fn find_convertible_position_pairs(positions: &[SealPositionSpec]) -> Vec<(usize, usize)> {
    positions
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            positions
                .iter()
                .position(|d| d.token.eq_ignore_ascii_case(&s.token) && d.mode != s.mode)
                .map(|j| (i, j))
        })
        .collect()
}

pub fn format_quote_ready(
    kind: SealQuoteDisplayKind,
    quoted_out: &str,
    min_out: &str,
    out_symbol: &str,
) -> String {
    match kind {
        SealQuoteDisplayKind::Deposit => {
            format!("Quote ready: {quoted_out} → min {min_out} shares (expires <120s).")
        }
        SealQuoteDisplayKind::Convert => {
            format!("Quote ready: min {min_out} {out_symbol} shares.")
        }
        SealQuoteDisplayKind::Withdraw => {
            format!("Quote ready: {quoted_out} {out_symbol} (min {min_out}).")
        }
    }
}

pub fn format_recipient_validation(
    validation: Option<&Result<SealAddressSummary, String>>,
    active_pos_label: &str,
) -> String {
    match validation {
        Some(Ok(a)) => format!(
            "Valid SPEC §4.13 address · {} (suite 0x{:02x})",
            a.fingerprint, a.suite
        ),
        Some(Err(e)) => format!("Invalid SEAL address: {e}"),
        None => format!(
            "Active position: {active_pos_label} · Paste a 1,758-char SEAL_… recipient address."
        ),
    }
}

pub fn is_incoming_payment(direction: &str) -> bool {
    direction.eq_ignore_ascii_case("incoming") || direction.eq_ignore_ascii_case("received")
}

pub fn count_recovery_words(raw: &str) -> usize {
    raw.split_whitespace().count()
}
