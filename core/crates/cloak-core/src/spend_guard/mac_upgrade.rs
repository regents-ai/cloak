//! The Mac app used the same Rust ledger under wallet/. Early desktop builds
//! could write a second file. Combine the two before accepting paid requests.
use super::*;

fn add_totals(to: &mut BTreeMap<String, u64>, from: BTreeMap<String, u64>) {
    for (key, value) in from {
        add_micro(to, key, value);
    }
}

impl SpendLedger {
    /// Called only by a writable desktop owner. The old ledger is never rewritten.
    pub fn start_desktop(dir: &Path, capacity: usize) -> Self {
        let mut ledger = Self::open_live(Some(dir.join("spend-ledger.json")), capacity);
        if !ledger.imported_mac_receipts
            && !ledger.is_corrupted()
            && let Err(reason) = ledger.import_mac_receipts(dir)
        {
            ledger.corrupt_state = Some(CorruptLedgerState {
                detected_at: Utc::now(),
                quarantined_file: None,
                reason,
            });
        }
        ledger
    }

    fn import_mac_receipts(&mut self, dir: &Path) -> Result<(), String> {
        let source = dir.join("wallet/spend-receipts.json");
        const UNREADABLE: &str =
            "Couldn’t restore earlier spending. Check the original wallet folder.";
        if !source.try_exists().map_err(|_| UNREADABLE)? {
            return Ok(());
        }
        storage::reject_symlink_path(&source).map_err(|_| UNREADABLE)?;
        storage::with_file_lock::<_, std::io::Error>(&source, || {
            let old = Self::open_readonly(Some(source.clone()), self.max_stored_receipts);
            if old.is_corrupted() || old.disk_stamp.is_none() {
                return Ok(Err(UNREADABLE.to_owned()));
            }
            Ok(self.try_with_locked_disk(|ledger| {
                if ledger.imported_mac_receipts {
                    return Ok(());
                }
                if ledger.is_corrupted() {
                    return Err(UNREADABLE.to_owned());
                }
                ledger.merge_mac_receipts(old)
            }))
        })
        .map_err(|_| UNREADABLE.to_owned())?
    }

    fn merge_mac_receipts(&mut self, mut old: Self) -> Result<(), String> {
        let mut unique = Vec::new();
        for receipt in std::mem::take(&mut old.receipts) {
            if let Some(existing) = self.receipts.iter().find(|r| r.id == receipt.id) {
                if existing.idempotency_key != receipt.idempotency_key
                    || existing.provider != receipt.provider
                    || existing.authorized_max_micro_usd != receipt.authorized_max_micro_usd
                    || existing.app_id != receipt.app_id
                {
                    return Err("The earlier spending record conflicts with this one.".into());
                }
                // The desktop copy may have been reconciled since the upgrade.
                old.uncommit_spend(
                    committed_amount_for_receipt(&receipt),
                    receipt.timestamp,
                    receipt.app_id,
                );
            } else {
                unique.push(receipt);
            }
        }
        let before = self.snapshot_ram_state();
        self.receipts.extend(unique);
        self.receipts
            .sort_by_key(|r| std::cmp::Reverse(r.timestamp));
        // Totals can include receipts beyond the visible history limit.
        add_totals(
            &mut self.daily_committed_micro_usd,
            old.daily_committed_micro_usd,
        );
        add_totals(
            &mut self.monthly_committed_micro_usd,
            old.monthly_committed_micro_usd,
        );
        add_totals(
            &mut self.daily_committed_by_app_micro_usd,
            old.daily_committed_by_app_micro_usd,
        );
        add_totals(
            &mut self.monthly_committed_by_app_micro_usd,
            old.monthly_committed_by_app_micro_usd,
        );
        self.high_water_timestamp = self.high_water_timestamp.max(old.high_water_timestamp);
        self.imported_mac_receipts = true;
        if let Err(error) = self.commit_or_rollback(before) {
            self.imported_mac_receipts = false;
            return Err(error);
        }
        Ok(())
    }
}
