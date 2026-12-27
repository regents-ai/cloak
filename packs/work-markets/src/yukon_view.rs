//! Headless declarative view-model projection for `Work -> Yukon`.

use crate::view_dsl::{
    choice_controls, choice_strip, confirm_block, danger_control, ghost_control, pill,
    primary_control, toggle_control,
};
use crate::yukon::{YUKON_LENSES, YukonFetchKind, YukonLoadState, YukonOfflineCache, op_phase_lbl};
use chrono::Utc;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::yukon::{
    YukonCheckoutInspectReply, YukonLeaderboard, YukonLedgerEntry, YukonPreflightReply,
    YukonReceipt, YukonTrack, valid_external_url,
};
use cloak_core::yukon_ops::{YukonOpPhase, YukonSubmissionOp, YukonTracePolicyVerdict};
use cloak_pack_sdk::path_safety::{end_truncate, format_bytes, pick, plural};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewControl, ViewMetric, ViewPage, ViewRow, ViewTone,
};
use std::collections::BTreeSet;
use uuid::Uuid;

pub const SLOT_RESEARCH_SEARCH: u8 = 9;
pub const SLOT_NOTICES: u8 = 0;
pub const SLOT_SEARCH: u8 = 1;
pub const SLOT_TRACKS_VLIST: u8 = 2;
pub const SLOT_FRONTIER_CHART: u8 = 3;
pub const SLOT_PARETO_CHART: u8 = 4;
pub const SLOT_CHECKOUT_INPUTS: u8 = 5;
pub const SLOT_LEDGER_INPUTS: u8 = 6;
pub const SLOT_PREFLIGHT_INPUTS: u8 = 7;
pub const SLOT_RECEIPTS_VLIST: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum YukonSubTab {
    #[default]
    Challenges,
    Runs,
    Submissions,
    Settings,
}

pub const SUB_TABS: &[(YukonSubTab, &str)] = &[
    (YukonSubTab::Challenges, "Challenges"),
    (YukonSubTab::Runs, "Runs"),
    (YukonSubTab::Submissions, "Submissions"),
    (YukonSubTab::Settings, "Settings"),
];

const TRACK_FILTERS: &[(u8, &str)] = &[(0, "All"), (1, "Open"), (2, "Crypto")];

#[derive(Clone)]
pub enum YukonCmd {
    SetTab(YukonSubTab),
    SetFilter(u8),
    StartFetch(YukonFetchKind),
    CancelFetch,
    OpenExt(String),
    OpenChat,
    SetArm(bool),
    InspectCheckout,
    StageCandidate,
    SetLens(u8),
    RefreshResearch,
    Watch(String),
    WatchedOnly,
    TrackOnly,
    ResearchPage(usize),
    InspectResult(Uuid),
    PinReceipt(Uuid, Option<Box<YukonReceipt>>),
    AddLedger,
    DelLedger(Uuid),
    RunPreflight,
    ToggleAck(Uuid),
    ExecOp(Uuid, u8),
    SetViaTor(bool),
    ClearCache,
    CancelClear,
}

#[derive(Default)]
pub struct ResearchFocus {
    pub watched: BTreeSet<String>,
    pub only_watched: bool,
    pub track_only: bool,
    pub page: usize,
    pub selected: Option<Uuid>,
}

pub struct YukonViewInput<'a> {
    pub focus: &'a ResearchFocus,
    pub search: &'a str,
    pub tab: YukonSubTab,
    pub filter: u8,
    pub lens: u8,
    pub arm: bool,
    pub via_tor: bool,
    pub tor_available: bool,
    pub tor_endpoint: Option<&'a str>,
    pub online: bool,
    pub locked: bool,
    pub security_profile: SecurityProfile,
    pub offline_enforced: bool,
    pub policy_epoch: u64,
    pub synced_at: Option<&'a str>,
    pub load_state: &'a YukonLoadState,
    pub busy: bool,
    pub guard_none: bool,
    pub rate_limited: bool,
    pub tracks: &'a [YukonTrack],
    pub selected: Option<&'a YukonTrack>,
    pub receipts: &'a [YukonReceipt],
    pub selected_receipt: Option<&'a YukonReceipt>,
    pub leaderboard: Option<&'a YukonLeaderboard>,
    pub cache: &'a YukonOfflineCache,
    pub ledger: &'a [YukonLedgerEntry],
    pub ops: &'a [YukonSubmissionOp],
    pub insp: Option<&'a YukonCheckoutInspectReply>,
    pub pre: Option<&'a YukonPreflightReply>,
    pub verdict: Option<&'a YukonTracePolicyVerdict>,
    pub acked: &'a BTreeSet<Uuid>,
    pub clear_armed: bool,
    pub has_inputs: bool,
}

fn link_ctrl(id: &str, lbl: &str, url: &str, g_none: bool) -> ViewControl<YukonCmd> {
    let ok = valid_external_url(url);
    let act = ViewAction::ghost(
        id,
        pick(ok, lbl, "Unapproved source"),
        !ok || g_none,
        YukonCmd::OpenExt(url.to_owned()),
    )
    .with_tooltip(url);
    ViewControl::Action(act)
}

pub fn build_yukon_blocks(i: &YukonViewInput<'_>) -> Vec<ViewBlock<YukonCmd>> {
    let mut page = ViewPage::default();
    let tone = match i.load_state {
        YukonLoadState::OfflineCached => ViewTone::LiveGreen,
        YukonLoadState::Partial => ViewTone::InfoBlue,
        YukonLoadState::Failed { .. } => ViewTone::SecurityOrange,
        _ => ViewTone::Neutral,
    };
    let mut pills = vec![pill(format!("Catalog: {}", i.load_state.label()), tone)];
    let sync_pill = match (i.synced_at.filter(|s| !s.trim().is_empty()), i.online) {
        (Some(ts), true) => Some(format!("Synced {ts}")),
        (Some(ts), false) => Some(format!("Offline · Synced {ts}")),
        (None, false) => Some("Offline · Cache readable".into()),
        (None, true) => None,
    };
    if let Some(sync) = sync_pill {
        pills.push(pill(sync, ViewTone::Neutral));
    }
    if let Some(t) = i.selected {
        pills.push(pill(
            format!("Track: {}", end_truncate(&t.title, 28)),
            ViewTone::InfoBlue,
        ));
    }
    page.header(
        "Yukon Research Workbench",
        Some(
            "Discovery, supervised local prep, and explicit owner-confirmed submission review."
                .into(),
        ),
        pills,
    );
    page.slot(SLOT_NOTICES);
    page.tabs(
        "yukon-subtabs",
        choice_strip(SUB_TABS, i.tab, YukonCmd::SetTab),
    );
    match i.tab {
        YukonSubTab::Challenges => build_challenges(&mut page, i),
        YukonSubTab::Runs => build_runs(&mut page, i),
        YukonSubTab::Submissions => build_submissions(&mut page, i),
        YukonSubTab::Settings => build_settings(&mut page, i),
    }
    page.into_blocks()
}

fn build_challenges(page: &mut ViewPage<YukonCmd>, i: &YukonViewInput<'_>) {
    use YukonCmd::*;
    let dis = i.busy || i.guard_none || i.rate_limited;
    let (fv, fs) = i
        .leaderboard
        .and_then(|l| l.frontier.iter().rfind(|p| p.is_record))
        .map_or_else(
            || {
                (
                    "—".to_owned(),
                    pick(
                        i.selected.is_some(),
                        "Refresh track history",
                        "Load catalog to inspect",
                    )
                    .into(),
                )
            },
            |p| {
                (
                    p.score_text.clone(),
                    format!("Official record · {}", p.solver),
                )
            },
        );
    let (pv, ps) = match i.leaderboard {
        Some(l) if !l.pareto_points.is_empty() => (
            format!(
                "{} / {}",
                l.pareto_points.iter().filter(|p| p.on_frontier).count(),
                l.pareto_points.len()
            ),
            "Non-dominated Pareto points",
        ),
        Some(_) => ("Scalar track".into(), "Single-objective evaluation"),
        None => (
            "—".into(),
            pick(i.selected.is_some(), "History not loaded", "Select a track"),
        ),
    };
    let track_sub = if i.tracks.is_empty() {
        "Refresh to load catalog".to_owned()
    } else {
        plural(i.tracks.len(), "track", "tracks")
    };
    page.metrics(
        None,
        None,
        None,
        vec![
            ViewMetric::new("Tracks", i.tracks.len().to_string(), track_sub),
            ViewMetric::new("Frontier", fv, fs),
            ViewMetric::new("Pareto", pv, ps),
        ],
    );
    let mut bar = choice_controls(
        "yukon-track-filter",
        TRACK_FILTERS,
        i.filter,
        false,
        SetFilter,
    );
    bar.push(link_ctrl(
        "yukon-open-web",
        "Open Yukon ↗",
        "https://www.yukon.org/",
        i.guard_none,
    ));
    if let Some(u) = i.selected.and_then(|t| t.source_url.as_deref()) {
        bar.push(link_ctrl(
            "yukon-open-source",
            "Open Source ↗",
            u,
            i.guard_none,
        ));
    }
    if let Some(tr) = i.selected {
        let hk = YukonFetchKind::History {
            track_id: tr.id,
            eval_key: tr.eval_key.clone(),
        };
        bar.push(ghost_control(
            "yukon-refresh-history",
            "Refresh Track History",
            dis,
            StartFetch(hk),
        ));
    }
    bar.push(primary_control(
        "yukon-refresh-catalog",
        pick(i.busy, "Loading…", "Refresh Challenges"),
        dis,
        StartFetch(YukonFetchKind::Catalog),
    ));
    if i.busy {
        bar.push(danger_control(
            "yukon-cancel-fetch",
            "Cancel",
            false,
            CancelFetch,
        ));
    }
    page.rows("yukon-challenges-bar", |r| {
        r.ctrls("Challenges", "", bar);
    });
    if i.via_tor && !i.tor_available {
        page.quiet("Start Tor to refresh Yukon.");
    }
    if i.has_inputs {
        page.slot(SLOT_SEARCH);
    }
    page.slot(SLOT_TRACKS_VLIST);
    if let Some(tr) = i.selected {
        let tid_s = tr.id.hyphenated().to_string();
        let scope = tr
            .editable_paths
            .as_deref()
            .filter(|p| !p.is_empty())
            .map_or_else(|| "Inspect repository rules".into(), |p| p.join(", "));
        page.sec(
            "yukon-selected-track-detail",
            Some(&format!("Selected Track · {}", tr.title)),
            Some(format!("Track ID: {tid_s}")),
            |r| {
                r.kv("Track & Evaluation", &tr.requirements, &tr.measure)
                    .kv(
                        "Editable Scope",
                        scope,
                        format!("{} cached receipts", i.receipts.len()),
                    );
                for l in tr.summary_lines.iter().take(3) {
                    r.kv("Catalog Note", l, "Public");
                }
            },
        );
        page.slot(SLOT_FRONTIER_CHART).slot(SLOT_PARETO_CHART);
        let pin = i.cache.pinned_receipt(tr.id);
        if let Some(saved) = pin {
            let rc = &saved.receipt;
            let status = if let Some(since) = &saved.missing_since {
                format!("Missing from public history since {since}")
            } else if saved.upstream_edited {
                "The public result changed. Your saved copy is unchanged.".into()
            } else {
                format!("Last seen {}", saved.last_seen_at)
            };
            page.sec(
                "yukon-pinned-receipt",
                Some("Pinned receipt"),
                Some(status),
                |r| {
                    r.kv(
                        format!("{} · {}", rc.solver, rc.decision),
                        format!("Receipt {} · pinned {}", rc.id, saved.pinned_at),
                        rc.score.as_deref().unwrap_or("Unscored"),
                    );
                    r.ctrls(
                        "Offline copy",
                        "",
                        vec![ghost_control(
                            "yukon-unpin",
                            "Unpin",
                            i.locked,
                            PinReceipt(tr.id, None),
                        )],
                    );
                },
            );
        }
        if let Some(rc) = i.selected_receipt {
            page.sec(
                "yukon-selected-receipt-detail",
                Some("Selected Chart Point Receipt"),
                Some("Click any Frontier bar or Pareto row to inspect its public receipt.".into()),
                |r| {
                    let sc = rc.score.as_deref().unwrap_or("Unscored");
                    r.kv(
                        format!("{} · {}", rc.solver, rc.decision),
                        format!(
                            "Receipt {} · {}",
                            rc.id,
                            rc.created_at.as_deref().unwrap_or("timestamp unknown")
                        ),
                        sc,
                    );
                    if let Some(c) = &rc.claimed_score_text {
                        r.kv("Claimed Score", c, "Unverified claim");
                    }
                    if let Some(p) = &rc.promotion_status {
                        r.kv("Promotion Status", p, "Official");
                    }
                    if pin.is_none_or(|p| p.receipt.id != rc.id || p.upstream_edited) {
                        r.ctrls(
                            "Offline copy",
                            "",
                            vec![ghost_control(
                                "yukon-pin",
                                pick(pin.is_some(), "Replace pinned receipt", "Pin receipt"),
                                i.locked,
                                PinReceipt(tr.id, Some(Box::new(rc.clone()))),
                            )],
                        );
                    }
                    for d in rc.details.iter().take(3) {
                        r.kv("Receipt Detail", &d.text, pick(d.mono, "Ref", "Info"));
                    }
                },
            );
        }
    }
}

fn research_overview(page: &mut ViewPage<YukonCmd>, i: &YukonViewInput<'_>) {
    use YukonCmd::*;
    const PAGE: usize = 8;
    let f = i.focus;
    let track = i.selected.map(|t| t.id.to_string());
    let q = i.search.trim().to_lowercase();
    let mut rows: Vec<_> = i
        .ledger
        .iter()
        .filter(|e| {
            let agent = e.recorded_by.as_deref().unwrap_or_default();
            (!f.track_only
                || track
                    .as_ref()
                    .is_none_or(|id| e.track_id.eq_ignore_ascii_case(id)))
                && (!f.only_watched || f.watched.contains(agent))
                && (q.is_empty()
                    || [
                        agent,
                        &e.hypothesis,
                        &e.target_file,
                        &e.notes,
                        &e.status,
                        &e.track_id,
                    ]
                    .iter()
                    .any(|field| field.to_lowercase().contains(&q)))
        })
        .collect();
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    let count = rows.len();
    let running = rows
        .iter()
        .filter(|e| e.status.eq_ignore_ascii_case("running"))
        .count();
    let now = f.page.min(count.saturating_sub(1) / PAGE);
    let ghost = |key: &str, label: &str, cmd| {
        ViewAction::ghost(format!("research-{key}"), label, false, cmd)
    };
    page.sec(
        "research-overview",
        Some("Research activity"),
        Some("Local reports from this device. Results have not been verified by Yukon.".into()),
        |r| {
            if i.has_inputs {
                r.slot(SLOT_RESEARCH_SEARCH);
            }
            let mut actions = vec![ghost("refresh", "Refresh", RefreshResearch)];
            if track.is_some() {
                actions.push(ghost(
                    "scope",
                    if f.track_only {
                        "All tracks"
                    } else {
                        "Selected track"
                    },
                    TrackOnly,
                ));
            }
            if !f.watched.is_empty() {
                actions.push(ghost(
                    "following",
                    if f.only_watched {
                        "Everyone"
                    } else {
                        "Following only"
                    },
                    WatchedOnly,
                ));
            }
            let scope = if f.track_only && track.is_some() {
                "Selected track"
            } else {
                "All tracks"
            };
            let who = if f.only_watched {
                "Following only"
            } else {
                "Everyone"
            };
            r.acts(
                format!(
                    "{} · {running} running",
                    plural(count, "experiment", "experiments")
                ),
                format!("{scope} · {who} · Following {}", f.watched.len()),
                actions,
            );
            if rows.is_empty() {
                r.kv(
                    if i.ledger.is_empty() {
                        "No experiments yet"
                    } else {
                        "No matching experiments"
                    },
                    if i.ledger.is_empty() {
                        "Record a hypothesis below or refresh after a local run."
                    } else {
                        "Try a shorter search or widen the filters."
                    },
                    "",
                );
            }
            for e in rows.iter().skip(now * PAGE).take(PAGE) {
                let agent = e.recorded_by.as_deref().unwrap_or_default();
                let selected = f.selected == Some(e.id);
                let mut actions = vec![ghost(
                    &format!("detail-{}", e.id),
                    if selected { "Close" } else { "Inspect" },
                    InspectResult(e.id),
                )];
                if !agent.is_empty() {
                    actions.push(ghost(
                        &format!("follow-{}", e.id),
                        if f.watched.contains(agent) {
                            "Unfollow"
                        } else {
                            "Follow"
                        },
                        Watch(agent.into()),
                    ));
                }
                let name = if agent.is_empty() {
                    "Unattributed"
                } else {
                    agent
                };
                let result = match e.status.as_str() {
                    "win" => "Local improvement",
                    "deadEnd" => "No improvement",
                    "planned" => "Planned",
                    "running" => "Running",
                    "promoted" => "Promoted",
                    other => other,
                };
                let when = chrono::DateTime::parse_from_rfc3339(&e.created_at)
                    .map(|stamp| {
                        stamp
                            .with_timezone(&Utc)
                            .format("%b %d, %H:%M UTC")
                            .to_string()
                    })
                    .unwrap_or_else(|_| e.created_at.clone());
                let timing = e
                    .median_ms()
                    .map(|v| format!(" · {v:.2} ms median"))
                    .unwrap_or_default();
                r.acts(
                    end_truncate(&e.hypothesis, 64),
                    format!("{name} · {result}{timing} · {when}"),
                    actions,
                );
                if selected {
                    r.kv("Question", &e.hypothesis, "");
                    if !e.notes.is_empty() {
                        r.kv("Report", &e.notes, "");
                    }
                    if let Some(ms) = e.baseline_ms {
                        r.kv(
                            "Baseline",
                            format!("{ms:.2} ms"),
                            plural(e.trials_ms.len(), "trial", "trials"),
                        );
                    }
                    r.kv("Track", &e.track_id, &e.lens);
                    r.act(
                        "Local record",
                        &e.target_file,
                        ghost(&format!("remove-{}", e.id), "Remove", DelLedger(e.id)),
                    );
                }
            }
            if count > PAGE {
                let mut nav = vec![];
                if now > 0 {
                    nav.push(ghost("previous", "Previous", ResearchPage(now - 1)));
                }
                if (now + 1) * PAGE < count {
                    nav.push(ghost("next", "Next", ResearchPage(now + 1)));
                }
                r.acts(
                    format!("Page {} of {}", now + 1, count.div_ceil(PAGE)),
                    "",
                    nav,
                );
            }
        },
    );
}

fn build_runs(page: &mut ViewPage<YukonCmd>, i: &YukonViewInput<'_>) {
    use YukonCmd::*;
    if !i.locked {
        research_overview(page, i);
    }
    page.banner(
        None,
        ViewTone::Neutral,
        "Supervised Local Prep & Research Ledger (Never Auto-Runs CLI)",
        Some(
            "Cloak never executes the yukon CLI or coding agents automatically. All local timings are unverified dev estimates."
                .into(),
        ),
        vec![],
    );
    let b_ttl = i.selected.map_or_else(
        || "Research Brief · General Yukon".into(),
        |t| format!("Research Brief · {}", t.title),
    );
    page.sec(
        "yukon-local-handoff",
        Some("Supervised Execution & Isolated Local Chat"),
        Some(
            "Launches a clean Local Chat thread excluding your personal AI Profile & Memory."
                .into(),
        ),
        |r| {
            r.act(
                b_ttl,
                "Switching back from Chat returns to this exact selected track.",
                ViewAction::primary(
                    "yukon-open-isolated-chat",
                    "Open Isolated Local Chat",
                    false,
                    OpenChat,
                ),
            );
        },
    );
    page.sec(
        "yukon-checkout-inspector",
        Some("Local Checkout Inspector & Candidate Freeze"),
        Some(
            "Only regular files are allowed. Cloak rejects symbolic links, hard links, .env files, and .git metadata."
                .into(),
        ),
        |r| {
            if i.has_inputs {
                r.slot(SLOT_CHECKOUT_INPUTS);
                let mut acts = vec![
                    toggle_control("yukon-scope-arm", "Pinned ARM (solution-arm)", i.arm, false, SetArm(true)),
                    toggle_control("yukon-scope-x86", "Pinned x86 (solution)", !i.arm, false, SetArm(false)),
                    primary_control("yukon-inspect-checkout-btn", "Inspect Checkout", false, InspectCheckout),
                ];
                if let Some(insp) = i.insp {
                    acts.push(ghost_control(
                        "yukon-stage-candidate-btn",
                        "Freeze & Stage Candidate",
                        !insp.preflight_findings.is_empty(),
                        StageCandidate,
                    ));
                }
                r.ctrls("Scope & Inspection", "", acts);
            }
            if let Some(insp) = i.insp {
                let f = plural(insp.files.len(), "file", "files");
                let m = pick(
                    insp.manifest_verified,
                    "SHA-256 verified",
                    "Unpinned editablePaths",
                );
                r.kv(
                    format!("Inspected Scope · {}", insp.scope_label),
                    format!("{f} · {} · Manifest {m}", format_bytes(insp.total_bytes as u64)),
                    pick(insp.preflight_findings.is_empty(), "0 secrets", "Secrets blocked"),
                );
                for f in insp.preflight_findings.iter().take(6) {
                    r.kv(
                        format!("Secret Finding · {}", f.kind),
                        format!("{}:{} (raw value never stored)", f.path, f.line),
                        "Blocked",
                    );
                }
            }
        },
    );
    page.sec(
        "yukon-shared-ledger",
        Some("Record a local experiment"),
        Some("Persisted locally in yukon/ledger.json; readable offline.".into()),
        |r| {
            if i.has_inputs {
                r.ctrls(
                    "Research lens",
                    "",
                    choice_controls("yukon-ledger-lens", YUKON_LENSES, i.lens, false, SetLens),
                );
                r.slot(SLOT_LEDGER_INPUTS);
                r.act(
                    "Save Hypothesis",
                    "",
                    ViewAction::primary(
                        "yukon-add-ledger-btn",
                        "Record Hypothesis to Local Ledger",
                        false,
                        AddLedger,
                    ),
                );
            }
        },
    );
}

fn build_submissions(page: &mut ViewPage<YukonCmd>, i: &YukonViewInput<'_>) {
    use YukonCmd::*;
    let matching: Vec<_> = i
        .ops
        .iter()
        .filter(|op| i.selected.is_none_or(|t| op.track_id == t.id))
        .take(12)
        .collect();
    page.banner(
        None,
        ViewTone::SecurityOrange,
        "Public Submission Review & Owner Confirmation Gate",
        Some(
            concat!(
                "Strictly separate from discovery and local prep. External dispatch requires ",
                "Privacy Shield preflight, verified trace-capture OFF, and explicit owner approval.",
            )
            .into(),
        ),
        vec![],
    );
    page.sec(
        "yukon-trace-preflight",
        Some("Trace Privacy & Public Note Preflight"),
        Some("Never executes the yukon CLI automatically; validates policy JSON and scrubs notes offline.".into()),
        |r| {
            if i.has_inputs {
                r.slot(SLOT_PREFLIGHT_INPUTS);
                r.act(
                    "Run Preflight",
                    "Verify Yukon CLI trace-capture policy & scan submission attribution/note offline",
                    ViewAction::primary(
                        "yukon-verify-preflight-btn",
                        "Run Trace Policy & Privacy Preflight",
                        false,
                        RunPreflight,
                    ),
                );
            }
            match i.verdict {
                Some(v) => r.kv(
                    format!("Trace Policy Verdict (CLI {})", v.cli_version),
                    pick(
                        v.verified_off,
                        "Trace capture verified OFF — trace privacy prerequisite satisfied.",
                        "Trace capture is ON or unverified — external submission stays blocked.",
                    ),
                    pick(v.verified_off, "Verified OFF", "Blocked"),
                ),
                None => r.kv(
                    "Trace Capture Disclosure",
                    "Unknown until verified via structured CLI policy JSON above.",
                    "Unverified",
                ),
            };
            if let Some(p) = i.pre {
                let note = p
                    .scrubbed_notes
                    .as_deref()
                    .map_or_else(|| "No note provided.".into(), |n| end_truncate(n, 84));
                r.kv(
                    "Privacy Shield Note Preflight",
                    note,
                    format!(
                        "{} scrubbed · {}",
                        p.scrubbed_count,
                        plural(p.findings.len(), "secret", "secrets")
                    ),
                );
            }
        },
    );
    let trace_ok = i.verdict.is_some_and(|v| v.verified_off);
    page.sec(
        "yukon-submission-ops",
        Some("Staged Candidates & Owner Approval Queue"),
        Some("At-most-once dispatch locks; never auto-retries ambiguous network attempts.".into()),
        |r| {
            if matching.is_empty() {
                r.kv(
                    "Submission Operations (yukon/ops.json)",
                    "No staged candidates or proposals yet. Inspect & stage a clean checkout in Runs.",
                    "0 ops",
                );
                return;
            }
            for (ix, op) in matching.into_iter().enumerate() {
                let (oid, ack) = (op.op_id, i.acked.contains(&op.op_id));
                let attr = match (&op.model, &op.harness) {
                    (Some(m), Some(h)) => format!("{m} / {h}"),
                    _ => "Attribution pending".into(),
                };
                let ttl = format!(
                    "{} · {} · {}…",
                    op.track_title,
                    op_phase_lbl(op.phase),
                    end_truncate(&op.candidate_sha256, 18)
                );
                let mut detail = format!(
                    "{} · {} · {attr}",
                    format_bytes(op.total_bytes as u64),
                    plural(op.files.len(), "file", "files")
                );
                if let Some(d) = op.approval_digest.as_deref() {
                    let gate = if op.is_approval_expired(Utc::now()) {
                        "Approval EXPIRED — re-approve required"
                    } else if trace_ok {
                        "Trace policy OFF · CLI submit off by default"
                    } else {
                        "Verify trace policy OFF above before external submit"
                    };
                    detail.push_str(&format!(
                        " · ApprovalBindingV3 {}… · {gate}",
                        end_truncate(d, 18)
                    ));
                }
                if let Some(n) = &op.status_note {
                    detail.push_str(&format!(" · {n}"));
                }
                let mut ctrls = Vec::new();
                if op.phase == YukonOpPhase::PendingOwnerApproval {
                    ctrls.push(ViewControl::Checkbox {
                        id: format!("yukon-owner-ack-{ix}"),
                        label: concat!(
                            "Owner confirmation: I reviewed the frozen candidate SHA-256, ",
                            "attribution, and public disclosure scope.",
                        )
                        .into(),
                        checked: ack,
                        disabled: false,
                        cmd: ToggleAck(oid),
                    });
                }
                let specs = [
                    (
                        op.phase == YukonOpPhase::Staged,
                        0u8,
                        "propose",
                        "Attach Attribution & Propose",
                        ViewBtn::Primary,
                        false,
                    ),
                    (
                        op.phase == YukonOpPhase::PendingOwnerApproval,
                        1,
                        "approve",
                        "Approve Locally (ApprovalBindingV3)",
                        ViewBtn::Primary,
                        !ack || !i.online,
                    ),
                    (
                        op.phase.is_dispatched_or_later(),
                        2,
                        "reconcile",
                        "Reconcile Against History",
                        ViewBtn::Primary,
                        false,
                    ),
                    (
                        op.phase == YukonOpPhase::NeedsAttention,
                        3,
                        "resolve",
                        "Mark Verified Manually",
                        ViewBtn::Ghost,
                        false,
                    ),
                    (
                        !op.phase.is_dispatched_or_later() && op.phase != YukonOpPhase::Withdrawn,
                        4,
                        "withdraw",
                        "Withdraw",
                        ViewBtn::Ghost,
                        false,
                    ),
                ];
                for (show, kind, slug, lbl, style, dis) in specs {
                    if show {
                        ctrls.push(ViewControl::Action(ViewAction::new(
                            format!("yukon-{slug}-op-{ix}"),
                            lbl,
                            style,
                            dis,
                            ExecOp(oid, kind),
                        )));
                    }
                }
                r.push(ViewRow::controls(ttl, detail, ctrls));
            }
        },
    );
    page.slot(SLOT_RECEIPTS_VLIST);
}

fn build_settings(page: &mut ViewPage<YukonCmd>, i: &YukonViewInput<'_>) {
    use YukonCmd::*;
    let tor_sub = i.tor_endpoint.map_or_else(
        || "Managed Tor is not running (never falls back to hardcoded port 9050).".into(),
        |ep| format!("Live managed Tor endpoint detected ({ep})."),
    );
    let pos = match i.security_profile {
        SecurityProfile::LocalOnly => "Local only (network paused)",
        SecurityProfile::AnonCloud => "Anonymous Cloud (public Yukon reads paused)",
        SecurityProfile::PrivateCloud => pick(
            i.offline_enforced,
            "Offline Session active",
            "Cloud allowed",
        ),
    };
    let store = format!(
        "Catalog: {} · Histories: {} · Ledger: {} · Ops: {}",
        i.cache.catalog_fetched_at.as_deref().unwrap_or("Not saved"),
        i.cache.histories.len(),
        i.ledger.len(),
        i.ops.len()
    );
    let clear_desc = "Removes cached tracks/histories and non-dispatched local ops. Preserves dispatched recovery locks.";
    page.sec(
        "yukon-settings-transport",
        Some("Yukon Transport & Privacy Controls"),
        Some("Public catalog/history reads follow Settings security posture and optional managed Tor.".into()),
        |r| {
            r.kv("Global Security Posture", pos, format!("Epoch {}", i.policy_epoch))
                .ctrls(
                    "Route Public Yukon Reads via Managed Tor",
                    tor_sub,
                    choice_controls(
                        "yukon-tor",
                        &[(false, "Direct HTTPS"), (true, "Via Managed Tor")],
                        i.via_tor,
                        false,
                        SetViaTor,
                    ),
                )
                .kv("Offline Storage Summary", store, i.load_state.label());
            if !i.clear_armed {
                r.act(
                    "Clear Saved Yukon Offline Cache",
                    clear_desc,
                    ViewAction::ghost("yukon-clear-cache-btn", "Clear Saved Cache", i.locked, ClearCache),
                );
            }
        },
    );
    if i.clear_armed {
        page.push(confirm_block(
            "yukon-clear-confirm",
            ViewTone::ErrorRed,
            "Confirm Clear Saved Yukon Offline Cache",
            Some(clear_desc.into()),
            ("yukon-clear-cancel", "Cancel", CancelClear),
            (
                "yukon-clear-cache-btn",
                "Confirm Clear Cache",
                ViewBtn::Danger,
                i.locked,
                ClearCache,
            ),
        ));
    }
}
