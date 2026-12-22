//! Pure Tacit / STARFISH V2 note valuation, advisory, vanity-comparison, and readout helpers.

use cloak_core::starfish::QUANTUM_STATUS_NOTICE;
use cloak_core::starfish_journal::{
    self, StarfishJournalView, StarfishOpPhase, StarfishRecoveredNote,
};
use cloak_core::starfish_live::{PqCoverageReport, StarfishLiveSnapshot, VanityBatchResult};
use cloak_pack_sdk::view_model::ViewTone;

pub fn note_valuation_summary(
    note: &StarfishRecoveredNote,
    view: Option<&StarfishJournalView>,
) -> String {
    if let Some(rows) = view
        .and_then(|v| v.valuations_by_bookmark.get(&note.bookmark))
        .filter(|r| !r.is_empty())
    {
        return rows
            .iter()
            .map(|r| {
                format!(
                    "≈ {} (share {} · {})",
                    r.estimated_asset_formatted,
                    r.live_share_price_formatted,
                    r.live_yield_formatted
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
    }
    note.totals
        .iter()
        .map(|(a, raw)| format!("{raw} {a} share units"))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn op_phase_label(phase: StarfishOpPhase) -> &'static str {
    use StarfishOpPhase as P;
    match phase {
        P::Staged => "Staged (V3)",
        P::AwaitingExecution => "Awaiting Execution",
        P::Submitted => "Submitted",
        P::Executed => "Executed",
        P::Confirmed => "Confirmed",
        P::Cancelled => "Cancelled",
        P::Failed => "Failed",
        P::StalePosture => "Stale Posture",
    }
}

pub fn journal_summary_line(view: &StarfishJournalView, reconciled: Option<usize>) -> String {
    let mut parts = vec![format!("{} saved", view.journal.notes.len())];
    if view.active_op_count > 0 {
        parts.push(format!("{} active ops", view.active_op_count));
    } else if !view.journal.operations.is_empty() {
        parts.push(format!("{} logged ops", view.journal.operations.len()));
    }
    if view.needs_reconcile_count > 0 {
        parts.push(format!("{} to reconcile", view.needs_reconcile_count));
    }
    if let Some(n) = reconciled.filter(|&n| n > 0) {
        parts.push(format!("reconciled {n}"));
    }
    if let Some(ep) = view.live_policy_epoch {
        parts.push(format!("policy epoch {ep}"));
    }
    parts.join(" · ")
}

pub fn recovery_advisory(
    snap: Option<&StarfishLiveSnapshot>,
    note_count: usize,
) -> (ViewTone, &'static str, String) {
    let title = "STARFISH V2 Exodus & Successor Advisory";
    let warn = ViewTone::SecurityOrange;
    let Some((s, adv)) = snap.and_then(|s| {
        starfish_journal::build_recovery_advisory(Some(s), note_count).map(|a| (s, a))
    }) else {
        return (ViewTone::InfoBlue, title, QUANTUM_STATUS_NOTICE.into());
    };
    if adv.ready_for_exodus {
        (warn, "STARFISH V2 Escape Hatch Open", adv.next_step)
    } else if s.retired {
        (warn, "Successor Migration", adv.next_step)
    } else if adv.pool_frozen {
        (warn, "STARFISH V2 Paused", adv.next_step)
    } else if adv.dropping_verifier.is_some() {
        let left = s.drop_at_unix.saturating_sub(s.fetched_at_unix);
        (
            warn,
            "Verifier Drop",
            format!("7-day · {left}s left · {}", adv.next_step),
        )
    } else if !(s.ziren_active && s.sp1_active) {
        (
            warn,
            "Reduced Verification",
            "A proof verifier leg is inactive on-chain.".into(),
        )
    } else {
        (
            ViewTone::InfoBlue,
            title,
            format!("Ziren WHIR + SP1 active · {}", adv.next_step),
        )
    }
}

pub fn vanity_is_better(cand: &VanityBatchResult, best: Option<&VanityBatchResult>) -> bool {
    let key = |r: &VanityBatchResult| (r.leading_zero_bits, r.total_zero_bytes);
    best.is_none_or(|b| key(cand) > key(b))
}

pub fn active_verifiers_label(ziren_active: bool, sp1_active: bool) -> &'static str {
    ["None", "Ziren", "SP1", "Ziren + SP1"][usize::from(ziren_active) + 2 * usize::from(sp1_active)]
}

pub fn format_pq_coverage_summary(report: &PqCoverageReport) -> String {
    let mut pq = format!(
        "{} / {} protected",
        report.protected_count, report.total_chains
    );
    if report.contested_count > 0 {
        pq += &format!(" · {} contested", report.contested_count);
    }
    for c in &report.chains {
        pq += &format!("\n{}: {}", c.chain_name, c.status);
    }
    pq
}
