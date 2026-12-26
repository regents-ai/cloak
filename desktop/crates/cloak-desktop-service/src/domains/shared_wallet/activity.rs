//! Disposable owner view. No credential lookup, ledger mutation or polling.
use cloak_core::antseed_x402::{TransferState as Transfer, topup_history};
use cloak_core::openrouter_credits::{OpenRouterCreditJournal, OpenRouterPurchasePhase as Phase};
use cloak_core::x402_exact::{format_usdc_micro_decimal as amount, is_non_zero_evm_address};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ActivityRow {
    pub id: String,
    pub antseed: bool,
    pub payer: Option<String>,
    pub recipient: Option<String>,
    pub beneficiary: Option<String>,
    pub amount: String,
    pub transfer: &'static str,
    pub delivery: &'static str,
    pub updated: String,
    pub next: &'static str,
    pub needs_attention: bool,
}

pub(super) fn read(dir: &Path) -> (Vec<ActivityRow>, Vec<String>) {
    let mut rows = Vec::new();
    let mut issues = Vec::new();
    let time = |at: chrono::DateTime<chrono::Utc>| at.format("%Y-%m-%d %H:%M UTC").to_string();
    let address = |s: String| is_non_zero_evm_address(&s).then_some(s);
    match topup_history(dir) {
        Ok(history) => {
            for r in history {
                let needs_attention = r.is_open();
                let (transfer, delivery, next) = match r.transfer {
                    Transfer::Confirmed if r.credited() => ("Paid", "Credited", ""),
                    Transfer::Confirmed => (
                        "Paid",
                        "Waiting for credits",
                        "Verify delivery with Antseed",
                    ),
                    Transfer::Unpaid => ("No payment", "No credits", ""),
                    Transfer::NeedsSupport => (
                        "Needs help",
                        "Unconfirmed",
                        "Check status or contact Antseed",
                    ),
                    Transfer::Unknown | Transfer::Prepared => {
                        ("Unconfirmed", "Pending", "Check status")
                    }
                };
                rows.push((
                    r.updated_at,
                    ActivityRow {
                        id: format!("antseed-{}", r.id),
                        antseed: true,
                        payer: address(r.payer),
                        recipient: address(r.pay_to),
                        beneficiary: r.buyer.and_then(address),
                        amount: format!("{} USDC", amount(r.amount_micro_usd)),
                        transfer,
                        delivery,
                        updated: time(r.updated_at),
                        next,
                        needs_attention,
                    },
                ));
            }
        }
        Err(_) => issues.push("Antseed history unavailable. Keep the original receipt.".into()),
    }
    match OpenRouterCreditJournal::list_readonly(dir) {
        Ok(history) => {
            for r in history {
                let needs_attention = r.is_unresolved();
                let transfer = r.transfer_label();
                let delivery = r.delivery_label();
                let next = match r.phase {
                    _ if r.evidence_conflict => "Contact OpenRouter before paying again",
                    Phase::NeedsSupport => "Check the original purchase or contact OpenRouter",
                    _ if needs_attention => "Check purchase status",
                    _ => "",
                };
                rows.push((
                    r.updated_at,
                    ActivityRow {
                        id: format!("router-{}", r.id),
                        antseed: false,
                        payer: address(r.payer),
                        recipient: address(r.recipient),
                        beneficiary: None,
                        amount: format!("{} {}", amount(r.total_micro_usd), r.token.symbol()),
                        transfer,
                        delivery,
                        updated: time(r.updated_at),
                        next,
                        needs_attention,
                    },
                ));
            }
        }
        Err(_) => issues.push("OpenRouter history unavailable. Keep the original receipt.".into()),
    }
    rows.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    (rows.into_iter().map(|(_, r)| r).collect(), issues)
}
