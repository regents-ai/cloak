//! One active top-up per profile. Preserve completed receipts independently of
//! the encrypted replay material that is discarded once transfer is final.
use super::*;
use crate::spend_guard::{SpendLedger, SpendReceiptStatus};
use crate::storage;
use chrono::DateTime;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const BAD: &str = "The saved Antseed payment could not be verified. Keep it for support.";
pub(super) const PENDING: &str =
    "A previous Antseed top-up still needs attention. Check its status in Wallets.";
pub(super) const SERVICE: &str = "antseed_x402";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Prepared,
    Unknown,
    NeedsSupport,
    Confirmed,
    Unpaid,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopupReceipt {
    pub id: Uuid,
    pub payer_id: Option<Uuid>,
    pub slot: Option<String>,
    pub payer: String,
    pub pay_to: String,
    pub buyer: Option<String>,
    pub amount_micro_usd: u64,
    pub chain_id: u64,
    pub contract: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub retry_at: u64,
    pub transfer: TransferState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_transaction: Option<String>,
    pub transaction: Option<String>,
    pub nonce_hex: String,
    pub valid_before: u64,
    pub valid_after: u64,
    pub from_block: Option<u64>,
}

impl TopupReceipt {
    pub fn credited(&self) -> bool {
        self.credit_transaction.is_some()
    }

    pub fn is_open(&self) -> bool {
        self.transfer != TransferState::Unpaid && !self.credited()
    }

    pub fn message(&self) -> &'static str {
        match self.transfer {
            TransferState::Prepared => "Top-up interrupted before dispatch. Check status.",
            TransferState::Unknown => "Transfer unconfirmed. Check status before paying again.",
            TransferState::NeedsSupport => {
                "Transfer needs verification. Keep this receipt for support."
            }
            TransferState::Confirmed if self.credited() => {
                "Payment confirmed and credits received."
            }
            TransferState::Confirmed => "USDC transferred. Antseed credits still unconfirmed.",
            TransferState::Unpaid => "No payment was made.",
        }
    }

    fn validate(&self) -> Result<(), String> {
        use crate::x402_exact::{
            BASE_MAINNET_CHAIN_ID, BASE_MAINNET_USDC_CONTRACT, is_non_zero_evm_address,
        };
        if self.chain_id != BASE_MAINNET_CHAIN_ID
            || !self
                .contract
                .eq_ignore_ascii_case(BASE_MAINNET_USDC_CONTRACT)
            || !is_non_zero_evm_address(&self.payer)
            || !is_non_zero_evm_address(&self.pay_to)
            || self
                .buyer
                .as_ref()
                .is_some_and(|a| !a.eq_ignore_ascii_case(&self.pay_to))
            || !(ANTSEED_X402_MIN_MICRO_USD..=ANTSEED_X402_MAX_MICRO_USD)
                .contains(&self.amount_micro_usd)
            || self.credit_transaction.as_ref().is_some_and(|tx| {
                self.transfer != TransferState::Confirmed
                    || self.buyer.is_none()
                    || self.payer_id.is_none()
                    || validate_basescan_tx_url(tx).is_none()
                    || self
                        .transaction
                        .as_ref()
                        .is_some_and(|paid| tx.eq_ignore_ascii_case(paid))
            })
            || self.transfer == TransferState::Confirmed
                && self
                    .transaction
                    .as_deref()
                    .and_then(validate_basescan_tx_url)
                    .is_none()
            || self.payer_id.is_some() != self.slot.is_some()
            || self
                .slot
                .as_ref()
                .is_some_and(|s| !crate::shared_wallet::is_antseed(s))
        {
            return Err(BAD.into());
        }
        if self.transfer != TransferState::Prepared && self.transfer != TransferState::Unpaid {
            crate::integration_kit::decode_hex_fixed::<32>(&self.nonce_hex, "authorization")
                .map_err(|_| BAD)?;
            if self.valid_after >= self.valid_before {
                return Err(BAD.into());
            }
        }
        Ok(())
    }

    pub(super) fn associated_data(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&(
            "antseed/topup/v2",
            self.id,
            self.payer_id,
            &self.slot,
            &self.payer,
            &self.pay_to,
            &self.buyer,
            self.amount_micro_usd,
            self.chain_id,
            &self.contract,
            &self.nonce_hex,
            self.valid_after,
            self.valid_before,
            self.from_block,
        ))
        .map_err(|_| BAD.into())
    }
}

impl From<&TopupReceipt> for AntseedPendingTopupSummary {
    fn from(r: &TopupReceipt) -> Self {
        Self {
            nonce_hex: r.nonce_hex.clone(),
            payer: r.payer.clone(),
            pay_to: r.pay_to.clone(),
            amount_micro_usd: r.amount_micro_usd,
            amount_usd_display: crate::x402_exact::format_usdc_micro_decimal(r.amount_micro_usd),
            valid_before: r.valid_before,
            created_at: r.created_at.to_rfc3339(),
            retry_after_secs: r.retry_at.saturating_sub(unix_now_secs().unwrap_or(0)),
            last_message: r.message().into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Journal {
    schema_version: u32,
    #[serde(skip)]
    legacy: bool,
    pub(super) rows: Vec<TopupReceipt>,
    // Inside the platform's existing secret envelope. No key or signature in any summary.
    pub(super) replay: Option<Vec<u8>>,
}

impl Journal {
    pub(super) fn active(&self) -> Option<&TopupReceipt> {
        self.rows.last().filter(|r| r.is_open())
    }
    pub(super) fn current_mut(&mut self, id: Uuid) -> Result<&mut TopupReceipt, String> {
        self.rows
            .last_mut()
            .filter(|r| r.is_open() && r.id == id)
            .ok_or_else(|| PENDING.into())
    }
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != 2
            || self.rows.iter().rev().skip(1).any(TopupReceipt::is_open)
            || self.replay.is_some()
                && self
                    .active()
                    .is_none_or(|r| r.transfer != TransferState::Unknown || r.payer_id.is_none())
        {
            return Err(BAD.into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for r in &self.rows {
            r.validate()?;
            if !ids.insert(r.id) {
                return Err(BAD.into());
            }
        }
        Ok(())
    }

    pub(super) fn save(&self, dir: &Path) -> Result<(), String> {
        self.validate()?;
        TypedStore::new(pending_topup_path(dir))
            .save_atomic(self)
            .map_err(|_| "Could not save Antseed payment status.".into())
    }
}

// Legacy receipts have no stable gateway reference. Never import the old
// plaintext header into a resumable payment or derive identities from today's roles.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Legacy {
    schema_version: u32,
    nonce_hex: String,
    payer: String,
    pay_to: String,
    amount_micro_usd: u64,
    valid_after: u64,
    valid_before: u64,
    created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    V2(Journal),
    V1(Legacy),
}

fn load(dir: &Path) -> Result<Journal, String> {
    let rows = match TypedStore::<Stored>::new(pending_topup_path(dir))
        .load_opt_read_only()
        .map_err(|_| BAD)?
    {
        Some(Stored::V2(doc)) => {
            doc.validate()?;
            return Ok(doc);
        }
        Some(Stored::V1(r)) if r.schema_version == 1 => {
            let identity = Sha256::digest(r.nonce_hex.as_bytes());
            let mut bytes = [0; 16];
            bytes.copy_from_slice(&identity[..16]);
            vec![TopupReceipt {
                id: Uuid::from_bytes(bytes),
                payer_id: None,
                slot: None,
                payer: r.payer,
                pay_to: r.pay_to,
                buyer: None,
                amount_micro_usd: r.amount_micro_usd,
                created_at: r.created_at,
                updated_at: r.created_at,
                retry_at: 0,
                chain_id: crate::x402_exact::BASE_MAINNET_CHAIN_ID,
                contract: crate::x402_exact::BASE_MAINNET_USDC_CONTRACT.into(),
                nonce_hex: r.nonce_hex,
                valid_before: r.valid_before,
                valid_after: r.valid_after,
                from_block: None,
                transaction: None,
                credit_transaction: None,
                transfer: TransferState::Unknown,
            }]
        }
        Some(_) => return Err(BAD.into()),
        None => vec![],
    };
    let journal = Journal {
        schema_version: 2,
        legacy: !rows.is_empty(),
        rows,
        replay: None,
    };
    journal.validate()?;
    Ok(journal)
}

pub(super) fn edit<T>(
    dir: &Path,
    f: impl FnOnce(&mut Journal) -> Result<T, String>,
) -> Result<T, String> {
    let path = pending_topup_path(dir);
    storage::make_owner_only_dir(path.parent().ok_or(BAD)?).map_err(|_| BAD)?;
    storage::with_file_lock(&path, || -> std::io::Result<_> {
        Ok(load(dir).and_then(|mut j| f(&mut j)))
    })
    .map_err(|_| BAD)?
}

pub fn topup_history(dir: &Path) -> Result<Vec<TopupReceipt>, String> {
    Ok(load(dir)?.rows)
}

pub fn read_pending_x402_topup_readonly(dir: &Path) -> Result<Option<TopupReceipt>, String> {
    Ok(load(dir)?.active().cloned())
}

pub(super) fn sync(dir: &Path, r: &TopupReceipt) -> Result<(), String> {
    if r.payer_id.is_none() {
        return Ok(());
    }
    let mut ledger = SpendLedger::open_live(Some(dir.join("spend-ledger.json")), 200);
    if ledger.is_corrupted() {
        return Err(BAD.into());
    }
    let Some(entry) = ledger.all_receipts().into_iter().find(|v| v.id == r.id) else {
        if r.transfer == TransferState::Prepared {
            return Ok(());
        }
        return Err(BAD.into());
    };
    if entry.service != SERVICE
        || entry.idempotency_key != format!("antseed-x402:{}", r.id)
        || entry.asset != "USDC"
        || entry.provider != "antseed"
        || entry.network != Some(crate::spend_guard::PaymentNetworkId::Base)
        || entry.chain_id != Some(r.chain_id)
        || entry.authorized_max_micro_usd != r.amount_micro_usd
        || entry.recipient.as_deref() != Some(&r.pay_to)
    {
        return Err(BAD.into());
    }
    match r.transfer {
        TransferState::Prepared | TransferState::Unpaid => {
            if entry.status == SpendReceiptStatus::Settled {
                return Err(BAD.into());
            }
            ledger.reconcile_reservation(r.id, None, None, None, true)?;
        }
        TransferState::Confirmed => {
            if matches!(
                entry.status,
                SpendReceiptStatus::Released | SpendReceiptStatus::Failed
            ) {
                return Err(BAD.into());
            }
            ledger.reconcile_reservation(
                r.id,
                Some(r.amount_micro_usd),
                Some(0),
                r.transaction.clone(),
                false,
            )?;
        }
        TransferState::Unknown | TransferState::NeedsSupport => {
            if entry.status == SpendReceiptStatus::Reserved {
                ledger.try_mark_ambiguous(r.id)?;
            }
        }
    }
    Ok(())
}

/// A Prepared row is written under the same exclusion as the possible-dispatch
/// state, so reaching it on reentry proves no signed bytes could have left.
pub fn reconcile_antseed_local(dir: &Path) -> Result<(), String> {
    if !pending_topup_path(dir).try_exists().map_err(|_| BAD)? {
        return Ok(());
    }
    edit(dir, |j| {
        let Some(row) = j.rows.last_mut() else {
            return Ok(());
        };
        if row.transfer == TransferState::Prepared {
            sync(dir, row)?;
            row.transfer = TransferState::Unpaid;
            row.updated_at = Utc::now();
            j.save(dir)?;
        } else if row.payer_id.is_none() {
            // Migrate the historical evidence while dropping non-resumable plaintext.
            if j.legacy {
                j.save(dir)?;
            }
        } else if row.is_open()
            || SpendLedger::open_readonly(Some(dir.join("spend-ledger.json")), 200)
                .all_receipts()
                .iter()
                .any(|h| {
                    h.id == row.id
                        && matches!(
                            h.status,
                            SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous
                        )
                })
        {
            sync(dir, row)?;
        }
        Ok(())
    })
}
