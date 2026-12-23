//! Public Starfish archive and pool readouts.

use cloak_core::starfish::STARFISH_MAINNET_LANDER;
use cloak_core::starfish_journal::{StarfishJournalView, StarfishOpPhase, StarfishRecoveredNote};
use cloak_core::starfish_live::{PqCoverageReport, StarfishLiveSnapshot, VanityBatchResult};
use cloak_pack_sdk::view_model::ViewTone;

pub fn bookmark_source(note: &StarfishRecoveredNote) -> &'static str {
    if note.example {
        "Example"
    } else if note.lander == STARFISH_MAINNET_LANDER {
        "Beta"
    } else {
        "Alpha"
    }
}

pub fn destination_total(note: &StarfishRecoveredNote, view: &StarfishJournalView) -> String {
    match view.destination_totals_by_bookmark.get(&note.bookmark) {
        Some(total) if !total.is_empty() => format!("Block total to destination · {total}"),
        _ => "No public total".into(),
    }
}

pub fn op_phase_label(phase: StarfishOpPhase) -> &'static str {
    use StarfishOpPhase as P;
    match phase {
        P::Staged => "Prepared",
        P::AwaitingExecution => "Awaiting approval",
        P::Submitted => "Submitted",
        P::Executed => "Executed",
        P::Confirmed => "Confirmed",
        P::Cancelled => "Cancelled",
        P::Failed => "Failed",
        P::StalePosture => "Review expired",
    }
}

pub fn journal_summary_line(view: &StarfishJournalView, reconciled: Option<usize>) -> String {
    let mut parts = vec![format!("{} saved", view.journal.notes.len())];
    if view.active_op_count > 0 {
        parts.push(format!("{} active", view.active_op_count));
    } else if !view.journal.operations.is_empty() {
        parts.push(format!("{} recorded", view.journal.operations.len()));
    }
    if view.needs_reconcile_count > 0 {
        parts.push(format!("{} need review", view.needs_reconcile_count));
    }
    if let Some(n) = reconciled.filter(|&n| n > 0) {
        parts.push(format!("reconciled {n}"));
    }
    parts.join(" · ")
}

pub fn recovery_advisory(snap: Option<&StarfishLiveSnapshot>) -> (ViewTone, String, String) {
    let Some(snap) = snap else {
        return (
            ViewTone::InfoBlue,
            "Starfish Beta".into(),
            "Check Ethereum via Tor or open a public archive offline.".into(),
        );
    };
    let adv = cloak_core::starfish_journal::build_recovery_advisory(snap);
    let tone = if adv.severity == "ok" {
        ViewTone::InfoBlue
    } else {
        ViewTone::SecurityOrange
    };
    (tone, adv.headline, adv.next_step)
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
