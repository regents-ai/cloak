//! Local receipt pins and cache clearing for the Yukon workbench.
use super::*;
use cloak_pack_work_markets::yukon::{pin_receipt_into_cache, unpin_receipt_from_cache};

impl YukonPanelView {
    pub(super) fn toggle_pin(
        &mut self,
        track_id: Uuid,
        receipt: Option<YukonReceipt>,
        cx: &mut Cx,
    ) {
        if !self.unlocked(cx) {
            return;
        }
        let previous = self.cache.pinned_receipt(track_id).cloned();
        let saving = receipt.is_some();
        if let Some(receipt) = receipt {
            pin_receipt_into_cache(&mut self.cache, track_id, receipt, Utc::now().to_rfc3339());
        } else {
            unpin_receipt_from_cache(&mut self.cache, track_id);
        }
        match self.service.yukon_save_offline_cache(&self.cache) {
            Ok(()) => {
                self.notices.error = None;
                self.notices.notice =
                    Some(pick(saving, "Saved receipt offline.", "Unpinned receipt.").into());
            }
            Err(err) => {
                unpin_receipt_from_cache(&mut self.cache, track_id);
                if let Some(previous) = previous {
                    self.cache
                        .pinned_receipts
                        .insert(track_id.to_string(), previous);
                }
                self.notices.error = Some(err.message);
            }
        }
        cx.notify();
    }

    pub(super) fn clear_cache(&mut self, cx: &mut Cx) {
        if !self.unlocked(cx) {
            return;
        }
        if !self.ui.clear_armed {
            self.ui.clear_armed = true;
            self.notices.notice = Some(
                "Clear the saved catalog, history and pins? Submission locks will stay in place."
                    .into(),
            );
            return cx.notify();
        }
        self.ui.clear_armed = false;
        self.fetch.cancel();
        self.approve.cancel();
        self.ui.acked.clear();
        (self.ui.insp, self.ui.pre, self.ui.verdict) = (None, None, None);
        match self.service.yukon_clear_offline_data(false) {
            Ok(n) => {
                self.cache = YukonOfflineCache::default();
                (self.ui.track, self.ui.receipt, self.ui.synced_at) = (None, None, None);
                self.ops = self.service.yukon_list_ops(None).unwrap_or_default();
                self.notices.clear();
                self.reclassify();
                self.notices.notice = Some(format!(
                    "Cleared saved Yukon offline cache and {n} non-dispatched local op(s)."
                ));
            }
            Err(e) => self.notices.error = Some(e.message),
        }
        cx.notify();
    }
}
