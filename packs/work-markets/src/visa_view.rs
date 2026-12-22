//! Headless declarative view-model projection for `Work -> Visa CLI Work`.
//! Preserves Visa purchases strictly OFF (`0 OUSD`, `free()`, `"Purchases are off in Cloak."`).

use crate::catalog::VisaDraft;
use crate::view_dsl::{checkbox, choice_strip, confirm_block, ghost_control, primary_control};
use crate::visa::{
    AGENTS, CONSOLE, DOCS, MCP_PROMPT, VisaAccount, VisaAction, VisaConfirm, VisaInspection,
    VisaNavTarget, VisaOutcome, VisaPage, VisaSnapshot, WALLET, format_ousd, next_step, online_cmd,
    timestamp,
};
use cloak_core::visa::Command::{self, *};
use cloak_pack_sdk::path_safety::{end_truncate, middle_truncate, plural};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewControl, ViewMetric, ViewPage, ViewTone,
};
use uuid::Uuid;

pub const SLOT_SEARCH_BAR: u8 = 0;
pub const SLOT_BRIEF_SCROLL: u8 = 1;
pub const SLOT_DRAFT_TEXTAREA: u8 = 2;
pub const SLOT_FILTER_BAR: u8 = 3;
pub const SLOT_SAVED_DRAFTS_VLIST: u8 = 4;
pub const SLOT_LISTINGS_VLIST: u8 = 5;
pub const SLOT_PAYOUT_EDITOR: u8 = 6;
pub const SLOT_EVENT_FILTER: u8 = 7;
pub const SLOT_EVENTS_VLIST: u8 = 8;

const INSTALL_CMD: &str = r#"npm install -g --prefix "$HOME/.local/share/cloak/visa-cli" --ignore-scripts @visa/cli@5.0.1"#;

#[derive(Clone)]
pub enum VisaCmd {
    Act(VisaAction),
    SetTerms(bool),
    SetDisclosure(bool),
    SelectDraft {
        task_id: String,
        proposal_id: Option<String>,
    },
    DismissProposal(String),
    CheckOp(Uuid),
    OpenPayout(Uuid, Option<u64>),
}

pub enum VisaPendingLink<'a> {
    Static(&'a str),
    Handoff { has_operation: bool },
}

pub struct VisaViewInput<'a> {
    pub page: VisaPage,
    pub online: bool,
    pub connected: bool,
    pub readonly_host: bool,
    pub fixture_mode: bool,
    pub isolated_cli_prefix: bool,
    pub busy: Option<Command>,
    pub terms_ok: bool,
    pub disclosure_ok: bool,
    pub confirm: Option<VisaConfirm>,
    pub pending_link: Option<VisaPendingLink<'a>>,
    pub review_clean: Option<bool>,
    pub error: Option<&'a str>,
    pub notice: Option<&'a str>,
    pub show_choices: bool,
    pub show_fp: bool,
    pub details: bool,
    pub snapshot: Option<&'a VisaSnapshot>,
    pub selected: Option<&'a VisaDraft>,
    pub payout_target: Option<Uuid>,
    pub boundless_summary: Option<&'a str>,
    pub draft_text: &'a str,
    pub dirty: bool,
    pub reserved: bool,
    pub can_submit: bool,
    pub tempo_reserved_count: usize,
    pub allow_save: bool,
    pub allow_stage: bool,
    pub allow_dismiss_proposal: bool,
    pub allow_check: bool,
    pub allow_record_payout: bool,
    pub allow_enable: bool,
    pub allow_connect: bool,
    pub allow_refresh: bool,
    pub allow_install: bool,
    pub allow_disable: bool,
    pub allow_disconnect: bool,
    pub allow_clear_files: bool,
    pub allow_submit: bool,
}

fn pick<T>(cond: bool, yes: T, no: T) -> T {
    if cond { yes } else { no }
}

impl VisaViewInput<'_> {
    fn cmd_allowed(&self, cmd: Command) -> bool {
        match cmd {
            State | Inspect | Review | Compose => true,
            Save => self.allow_save,
            Stage => self.allow_stage,
            DismissProposal => self.allow_dismiss_proposal,
            Check => self.allow_check,
            RecordPayout => self.allow_record_payout,
            Enable => self.allow_enable,
            Connect => self.allow_connect,
            Refresh => self.allow_refresh,
            Install => self.allow_install,
            Disable => self.allow_disable,
            Disconnect => self.allow_disconnect,
            ClearFiles => self.allow_clear_files,
            Submit => self.allow_submit,
            Find | IncludeAll => self.allow_refresh,
        }
    }

    fn act_disabled(&self, action: VisaAction) -> bool {
        use VisaAction::*;
        let busy = self.busy.is_some() && !matches!(action, Stop | Page(_) | Settings | Nav(_));
        let blocked = match action {
            Run(c) => !self.cmd_allowed(c),
            Link(_) | Arm(_) | Confirm | AttachFiles => self.readonly_host,
            _ => false,
        };
        busy || blocked
    }

    fn g(&self, id: &str, label: impl Into<String>, action: VisaAction) -> ViewControl<VisaCmd> {
        ghost_control(id, label, self.act_disabled(action), VisaCmd::Act(action))
    }

    fn p(&self, id: &str, label: impl Into<String>, action: VisaAction) -> ViewControl<VisaCmd> {
        primary_control(id, label, self.act_disabled(action), VisaCmd::Act(action))
    }
}

pub fn build_visa_blocks(i: &VisaViewInput<'_>) -> Vec<ViewBlock<VisaCmd>> {
    use VisaAction::*;
    let mut page = ViewPage::default();
    page.tabs(
        "visa-page",
        choice_strip(VisaPage::ITEMS, i.page, |p| VisaCmd::Act(Page(p))),
    );
    build_status(&mut page, i);
    if let Some(s) = i.snapshot {
        match i.page {
            VisaPage::Overview => build_overview(&mut page, s, i),
            VisaPage::Tasks => build_tasks(&mut page, s, i),
            VisaPage::Activity => build_activity(&mut page, s, i),
        }
    } else if i.busy.is_none() && i.error.is_none() {
        page.rows("visa-check-wrap", |r| {
            r.act(
                "Visa CLI",
                "",
                ViewAction::ghost(
                    "visa-check-install",
                    "Check installation",
                    i.act_disabled(Run(Inspect)),
                    VisaCmd::Act(Run(Inspect)),
                ),
            );
        });
    }
    page.into_blocks()
}

fn build_status(page: &mut ViewPage<VisaCmd>, i: &VisaViewInput<'_>) {
    use VisaAction::*;
    if i.readonly_host {
        page.quiet("Read-only workspace");
    }
    if i.fixture_mode {
        page.quiet("Offline preview. Setup and submission are unavailable.");
    } else if !i.online {
        page.rows("visa-offline-note", |r| {
            r.ctrls(
                "Local records only.",
                "Visa connects directly, outside Tor. Choose Normal Web in Connections and turn off Offline Session to connect.",
                vec![i.g("visa-settings", "Open Settings", Settings)],
            );
        });
    }
    if let Some(cmd) = i.busy {
        let lbl = match cmd {
            Install => "Installing verified Node.js & Visa CLI 5.0.1…",
            Inspect => "Checking Visa CLI…",
            _ => "Updating Visa…",
        };
        let ctrls = if online_cmd(cmd) && cmd != Enable {
            vec![i.g("visa-stop", "Stop", Stop)]
        } else {
            vec![]
        };
        page.rows("visa-busy-bar", |r| {
            r.ctrls(lbl, "", ctrls);
        });
    }
    if let Some(err) = i.error {
        page.banner(
            None,
            ViewTone::ErrorRed,
            err,
            None,
            vec![ViewAction::ghost(
                "visa-reload",
                "Reload",
                i.act_disabled(Run(Inspect)),
                VisaCmd::Act(Run(Inspect)),
            )],
        );
    }
    if let Some(note) = i.notice {
        page.banner(None, ViewTone::InfoBlue, note, None, vec![]);
    }
    let info: Option<(&'static str, String)> = match (&i.pending_link, i.confirm) {
        (Some(VisaPendingLink::Static(u)), _) => Some(("Open external Visa link?", (*u).into())),
        (Some(VisaPendingLink::Handoff { has_operation }), _) => {
            let m = pick(
                *has_operation,
                "Review this submission at app.visacli.sh. Return to Activity and check its status.",
                "Enter card details only at app.visacli.sh. Then return and choose Continue setup.",
            );
            Some(("Continue in browser at app.visacli.sh?", m.into()))
        }
        (_, Some(VisaConfirm::Disconnect)) => Some((
            "Disconnect Visa?",
            "Disconnect this account and clear saved searches?".into(),
        )),
        (_, Some(VisaConfirm::ClearFiles)) => Some((
            "Remove saved files?",
            "Remove saved attachment copies from this draft?".into(),
        )),
        (_, Some(VisaConfirm::Submit)) => i.selected.zip(i.snapshot).and_then(|(d, s)| {
            let a = s.account.as_ref()?;
            let act = pick(
                s.waiting(d).is_some(),
                "Continue the original submission",
                "Submit publicly",
            );
            let mut sum = format!(
                "{act} · {} · Task {} · Version {}\nAgent {} · Wallet {}\n0 OUSD limit. Work may become public.",
                d.task.title, d.task.id, d.revision, a.agent, a.wallet
            );
            for f in &d.files {
                sum += "\nAttachment · ";
                sum += f["name"].as_str().unwrap_or("Saved file");
            }
            Some(("Confirm submission", sum))
        }),
        _ => None,
    };
    if let Some((title, text)) = info {
        let lbl = pick(i.pending_link.is_some(), "Open Visa", "Confirm");
        let dis = i.busy.is_some() || i.readonly_host;
        page.rows("visa-confirm-text-wrap", |r| {
            r.mono("visa-confirm-text", text);
        });
        page.push(confirm_block(
            "visa-confirm-sheet",
            ViewTone::SecurityOrange,
            title,
            None,
            ("visa-cancel", "Cancel", VisaCmd::Act(Cancel)),
            (
                "visa-confirm",
                lbl,
                ViewBtn::Primary,
                dis,
                VisaCmd::Act(Confirm),
            ),
        ));
    }
}

fn build_overview(page: &mut ViewPage<VisaCmd>, s: &VisaSnapshot, i: &VisaViewInput<'_>) {
    use VisaAction::*;
    let r = s.inspection.as_ref();
    let det = r.map_or("Check the local installation.", |r| r.detail.as_str());
    let (nlbl, nact) = next_step(s, i.online, i.terms_ok);
    if s.pending().next().is_some() {
        page.rows("visa-prop-banner", |r| {
            r.ctrls(
                "Agent proposals",
                "Review before submitting.",
                vec![i.g(
                    "visa-proposals",
                    "Review proposals",
                    Page(VisaPage::Activity),
                )],
            );
        });
    }
    if let Some(a) = s.account.as_ref().filter(|_| i.connected) {
        if !s.ready() {
            page.rows("visa-fix-sec", |r| {
                r.ctrls("Check Visa CLI", det, vec![i.g("visa-fix", nlbl, nact)]);
            });
        }
        page.metrics(
            None,
            None,
            None,
            vec![
                ViewMetric::new("Last known balance", format_ousd(a.balance), "Wallet"),
                ViewMetric::new("Last known allowance", format_ousd(a.allowance), "Agent"),
            ],
        );
        page.rows("visa-conn-bar", |r| {
            r.ctrls(
                "Actions",
                "",
                vec![
                    i.p("visa-work", "Find work", Page(VisaPage::Tasks)),
                    i.g("visa-refresh", "Refresh", Run(Refresh)),
                    i.g("visa-wallet", "View Visa wallet ↗", Link(WALLET)),
                    i.g("visa-agents", "Manage card & agents ↗", Link(AGENTS)),
                    i.g("visa-drafts", "My drafts", Drafts),
                ],
            );
        });
    } else {
        let browse = match s.workspace.drafts.len() {
            0 => "Browse drafts".to_owned(),
            n => format!("Open drafts ({n})"),
        };
        let mut bar = Vec::new();
        if i.online || !s.ready() {
            bar.push(i.p("visa-next", nlbl, nact));
        }
        if i.online {
            bar.push(i.g("visa-console", "Open Visa Console ↗", Link(CONSOLE)));
            bar.push(i.g("visa-docs", "Read the docs ↗", Link(DOCS)));
        }
        bar.push(i.g("visa-drafts", browse, Drafts));
        page.rows("visa-intro", |r| {
            r.ctrls("Visa CLI Work", det, bar);
        });
        if s.ready() && i.online && (!i.terms_ok || !s.enabled()) {
            let dis = i.busy.is_some() || i.readonly_host;
            page.rows("visa-consent", |r| {
                r.ctrls(
                    "Wallet & Visa terms",
                    "I accept the terms for free (0 OUSD) submissions. Card details stay with Visa.",
                    vec![checkbox(
                        "visa-terms",
                        "I agree",
                        i.terms_ok,
                        dis,
                        VisaCmd::SetTerms(!i.terms_ok),
                    )],
                );
                if !s.enabled() {
                    r.ctrls(
                        "Direct connection",
                        "Visa connects without Tor. Submissions and OUSD transfers are public.",
                        vec![checkbox(
                            "visa-disclosure",
                            "I understand",
                            i.disclosure_ok,
                            dis,
                            VisaCmd::SetDisclosure(!i.disclosure_ok),
                        )],
                    );
                }
            });
        }
        let verify = s.ready() && i.online && s.account.is_none();
        let s2 = pick(
            s.account.is_some(),
            "Saved",
            pick(verify, "Next", "Waiting"),
        );
        page.sec("visa-start", Some("Get started"), None, |r| {
            r.kv("1. Install Visa CLI", pick(s.ready(), "Done", "Next"), "")
                .kv("2. Connect your Visa agent", s2, "")
                .kv(
                    "3. Find tasks",
                    pick(s.account.is_some(), "Next", "Waiting"),
                    "",
                );
        });
    }
    let bsum = i
        .boundless_summary
        .unwrap_or("Quick links to Cloud, Apps, and Taskmarket");
    page.rows("visa-bridge", |r| {
        r.ctrls(
            "Desktop Wallet & Local Agents",
            bsum,
            vec![
                i.g(
                    "visa-bridge-boundless",
                    "Boundless Wallet",
                    Nav(VisaNavTarget::Boundless),
                ),
                i.g(
                    "visa-bridge-apps",
                    "Connected Apps",
                    Nav(VisaNavTarget::Apps),
                ),
                i.g(
                    "visa-bridge-mcp",
                    "Copy Visa MCP Prompt",
                    CopyText(MCP_PROMPT),
                ),
                i.g(
                    "visa-bridge-taskmarket",
                    "Taskmarket",
                    Nav(VisaNavTarget::Taskmarket),
                ),
            ],
        );
    });
    if let Some(a) = &s.account {
        let ag = middle_truncate(&a.agent, 18);
        let wal = if a.wallet.is_empty() {
            "Unverified".into()
        } else {
            middle_truncate(&a.wallet, 18)
        };
        let note = format!(
            "Last checked {}. Visa agents can share a wallet.",
            timestamp(a.refreshed)
        );
        page.sec(
            "visa-account",
            Some(pick(i.connected, "Account & wallet", "Saved account")),
            None,
            |r| {
                if !i.connected {
                    r.kv("Last known balance", "Wallet", format_ousd(a.balance))
                        .kv(
                            "Last known agent allowance",
                            "Agent",
                            format_ousd(a.allowance),
                        );
                }
                r.kv("Agent", &a.name, ag)
                    .kv("Wallet", "Visa", wal)
                    .kv("", note, "");
                if !a.ready_to_submit() {
                    r.kv(
                        "",
                        "Refresh to verify the Visa directory and wallet before submitting.",
                        "",
                    );
                }
            },
        );
    }
    page.quiet("Check card verification in Visa. Purchases are off in Cloak.");
    build_technical(page, r, i);
    if s.enabled || s.account.is_some() || s.setting_up {
        let mut acc = Vec::new();
        if s.enabled {
            if i.online {
                acc.push(i.g("visa-access-agents", "Manage card & agents ↗", Link(AGENTS)));
            }
            acc.push(i.g("visa-disable", "Disable in Cloak", Run(Disable)));
        }
        acc.push(i.g(
            "visa-disconnect",
            "Disconnect…",
            Arm(VisaConfirm::Disconnect),
        ));
        page.rows("visa-access", |r| {
            r.ctrls("Access", "On this device", acc);
        });
    }
}

fn build_technical(
    page: &mut ViewPage<VisaCmd>,
    r: Option<&VisaInspection>,
    i: &VisaViewInput<'_>,
) {
    use VisaAction::*;
    let show = |o| pick(o, "Hide", "Show");
    page.rows("visa-tech", |rows| {
        rows.ctrls(
            "Setup & technical details",
            "Visa CLI",
            vec![i.g("visa-details", show(i.details), Details)],
        );
        if !i.details {
            return;
        }
        if let Some(r) = r {
            let ver = format!(
                "Found {} · Expected {}",
                r.version.as_deref().unwrap_or("—"),
                r.expected_version
            );
            let nst = if r.ready {
                "Verified Node.js runtime"
            } else if r.can_install {
                "Auto-installed with verified SHA-256 on Install Visa CLI"
            } else {
                "macOS & Linux only"
            };
            rows.ctrls(
                "Visa CLI version",
                ver,
                vec![i.g("visa-inspect", "Check again", Run(Inspect))],
            )
            .kv("Node.js runtime", "Pinned v26.15.1 LTS", nst);
            if let Some(fp) = &r.fingerprint {
                rows.ctrls(
                    "Fingerprint",
                    "SHA-256",
                    vec![i.g("visa-fp", show(i.show_fp), Fingerprint)],
                );
                if i.show_fp {
                    rows.mono("visa-hash", fp);
                }
            }
        }
        if i.isolated_cli_prefix {
            rows.kv(
                "",
                "Use the installer in Overview for this build’s private Visa CLI folder.",
                "",
            );
        }
        for (id, title, text) in [
            ("visa-install", "Manual install", INSTALL_CMD),
            ("visa-prompt", "Coding-agent prompt", MCP_PROMPT),
        ] {
            if !(i.isolated_cli_prefix && id == "visa-install") {
                rows.ctrls(title, "", vec![i.g(id, "Copy", CopyText(text))])
                    .mono(format!("{id}-text"), text);
            }
        }
    });
}

fn build_tasks(page: &mut ViewPage<VisaCmd>, s: &VisaSnapshot, i: &VisaViewInput<'_>) {
    use VisaAction::*;
    let (work, busy) = (&s.workspace, i.busy.is_some());
    if i.online {
        page.slot(SLOT_SEARCH_BAR);
        if !i.connected {
            page.quiet("Connect in Overview to find tasks.");
        }
    }
    if let Some(ts) = work.searched {
        let q = if work.query.is_empty() {
            "All topics"
        } else {
            &work.query
        };
        let sc = pick(
            work.unrestricted,
            "All tasks · Draft only",
            "Verified search",
        );
        let cnt = plural(work.results.len(), "result", "results");
        let part = pick(work.partial, " · Partial results", "");
        page.quiet(format!(
            "Last search · {q} · {sc} · {cnt}{part} · {}",
            timestamp(Some(ts))
        ));
    }
    let saved = i.selected;
    let files = saved.map_or(&[][..], |d| d.files.as_slice());
    let waiting = saved.and_then(|d| s.waiting(d)).is_some();
    let listing = saved.and_then(|d| work.results.iter().find(|l| l.task.id == d.task.id));
    let changed = listing.zip(saved).is_some_and(|(l, d)| l.task != d.task);
    let mut actions = Vec::new();
    if let Some(d) = saved.filter(|d| d.task.source.is_some() || listing.is_some()) {
        let t = listing.map_or(&d.task, |l| &l.task);
        page.quiet(format!(
            "{} · {} · Reward {} · Due {}",
            pick(changed, "Updated task", "Task"),
            t.id,
            format_ousd(t.reward),
            timestamp(t.due)
        ));
        page.slot(SLOT_BRIEF_SCROLL);
        if changed && !i.reserved && files.is_empty() {
            let dis = busy || i.dirty || !i.allow_save || i.draft_text.trim().is_empty();
            actions.push(ghost_control(
                "visa-update-brief",
                "Save with updated task",
                dis || i.act_disabled(UpdateBrief),
                VisaCmd::Act(UpdateBrief),
            ));
        }
    }
    if files.is_empty() {
        let dis = busy || !i.allow_save || i.reserved;
        let no_save =
            dis || !i.dirty || i.draft_text.trim().is_empty() || i.draft_text.len() > 64 * 1024;
        let save_dis = no_save || i.act_disabled(Run(Save));
        actions.push(if i.dirty {
            primary_control("visa-save", "Save draft", save_dis, VisaCmd::Act(Run(Save)))
        } else {
            ghost_control("visa-save", "Save draft", save_dis, VisaCmd::Act(Run(Save)))
        });
        if !i.reserved && i.draft_text.is_empty() && !i.dirty && i.allow_stage {
            actions.push(i.g("visa-attach", "Attach files…", AttachFiles));
        }
    } else if !i.reserved {
        actions.push(i.g("visa-remove", "Remove copies", Arm(VisaConfirm::ClearFiles)));
    }
    let no_rev = busy
        || i.dirty
        || saved.is_none_or(|d| {
            d.revision == 0 || (files.is_empty() && i.draft_text.trim().is_empty())
        });
    actions.push(ghost_control(
        "visa-review",
        "Review",
        no_rev || i.act_disabled(Run(Review)),
        VisaCmd::Act(Run(Review)),
    ));
    actions.push(ghost_control(
        "visa-reopen",
        "Saved drafts",
        busy || i.dirty || i.act_disabled(Run(State)),
        VisaCmd::Act(Run(State)),
    ));
    if saved.is_some_and(|d| !d.task.flagged) && !i.reserved && i.review_clean.is_none() {
        actions.push(ghost_control(
            "visa-compose",
            "Draft in local Chat",
            busy || i.act_disabled(ComposeChat),
            VisaCmd::Act(ComposeChat),
        ));
    }
    if saved.is_some() && i.allow_save {
        actions.push(i.g(
            "visa-new",
            pick(i.dirty, "Edit as copy", "New draft"),
            NewDraft,
        ));
    }
    if i.can_submit && i.confirm.is_none() {
        let lbl = pick(waiting, "Continue (0 OUSD)", "Submit (0 OUSD)");
        actions.push(i.p("visa-submit", lbl, Arm(VisaConfirm::Submit)));
    }
    let name = match saved {
        Some(d) if d.revision > 0 => format!("{} · Version {}", d.task.title, d.revision),
        Some(d) => d.task.title.clone(),
        None => "New draft".into(),
    };
    let hint = match saved {
        _ if i.can_submit => "Check the reviewed work and task details before confirming.",
        _ if i.draft_text.len() > 64 * 1024 => "Keep draft text under 64 KB.",
        _ if i.dirty => "Unsaved. Save before locking or closing the window.",
        _ if i.reserved && !waiting => "Check the original submission in Activity.",
        _ if changed && i.reserved => "Task changed. Check the original submission in Activity.",
        _ if changed && !files.is_empty() => {
            "This task changed. Remove saved copies before saving a text draft with the updated task."
        }
        _ if changed => "The task changed. Read the updated details before saving a new version.",
        Some(d) if d.task.source.is_some() && listing.is_none() => {
            "Find this task again to check its current terms."
        }
        _ if listing.is_some_and(|l| !l.free()) => {
            "Draft only. This listing is not eligible for a free submission."
        }
        _ if i.review_clean == Some(true) && !i.connected => {
            "Connect in Overview before submitting."
        }
        _ if i.review_clean == Some(true)
            && !s.account.as_ref().is_some_and(VisaAccount::ready_to_submit) =>
        {
            "Refresh the account in Overview to check the Visa wallet."
        }
        _ if waiting => "Review the original draft to continue the same submission.",
        Some(d) if d.task.source.is_none() => {
            "Local draft. Choose a task from search results to submit work."
        }
        _ => "Save and review locally before submitting.",
    };
    page.rows("visa-runtime-group", |r| {
        if i.tempo_reserved_count > 0 {
            r.kv(
                "Tempo",
                "Existing Visa submissions",
                plural(i.tempo_reserved_count, "reserved task", "reserved tasks"),
            );
        }
        if files.is_empty() {
            r.slot(SLOT_DRAFT_TEXTAREA);
        } else {
            r.kv(
                "",
                "Review checks saved files for changes and flags. Check the originals before sharing. Contents are hidden here.",
                "",
            );
            for f in files {
                let nm = f["name"].as_str().unwrap_or("Saved file");
                let sz = f["size"]
                    .as_u64()
                    .map_or_else(|| "Size unknown".into(), |n| format!("{n} bytes"));
                r.kv(nm, "Saved attachment", sz);
            }
        }
        r.ctrls(name, hint, actions);
    });
    let (flt_d, flt_r) = (
        i.show_choices && work.drafts.len() > 5,
        work.results.len() > 5,
    );
    if flt_d || flt_r || !work.results.is_empty() {
        page.slot(SLOT_FILTER_BAR);
    }
    if i.show_choices {
        page.slot(SLOT_SAVED_DRAFTS_VLIST);
    }
    if !work.results.is_empty() {
        page.slot(SLOT_LISTINGS_VLIST);
    }
}

fn build_activity(page: &mut ViewPage<VisaCmd>, s: &VisaSnapshot, i: &VisaViewInput<'_>) {
    let busy = i.busy.is_some();
    let no_dis = busy || !i.allow_dismiss_proposal;
    let pending: Vec<_> = s.pending().collect();
    if !pending.is_empty() {
        page.sec("visa-pending", Some("Agent proposals"), None, |r| {
            for (ix, p) in pending.into_iter().enumerate() {
                let cur = s.proposal_current(p);
                let mut acts = Vec::new();
                if cur {
                    acts.push(ViewAction::ghost(
                        format!("visa-proposal-{ix}"),
                        "Open",
                        busy || i.dirty,
                        VisaCmd::SelectDraft {
                            task_id: p.task_id.clone(),
                            proposal_id: Some(p.id.clone()),
                        },
                    ));
                }
                acts.push(ViewAction::ghost(
                    format!("visa-dismiss-{ix}"),
                    "Dismiss",
                    no_dis,
                    VisaCmd::DismissProposal(p.id.clone()),
                ));
                let sub = if cur {
                    format!(
                        "{} · {} · 0 OUSD",
                        end_truncate(&p.rationale, 120),
                        end_truncate(&p.exact_effect, 120)
                    )
                } else {
                    "Expired or changed. Request a new proposal.".into()
                };
                r.acts(&p.task_title, sub, acts);
            }
        });
    }
    if !s.submissions.is_empty() {
        let chk_dis = busy || !i.allow_check;
        let pay_ok = !busy && i.allow_record_payout;
        page.sec("visa-submissions", Some("Submissions"), None, |r| {
            for (ix, sub) in s.submissions.iter().enumerate() {
                let (id, rec) = (sub.id, s.workspace.recorded_payouts.get(&sub.id).copied());
                let lbl = match sub.outcome {
                    VisaOutcome::Submitted => rec.map_or_else(
                        || "Submitted · Payout unconfirmed".into(),
                        |m| format!("Submitted · Recorded payout {}", format_ousd(Some(m))),
                    ),
                    VisaOutcome::Declined => "Declined".into(),
                    _ if !sub.matches_account => {
                        "Reconnect the original agent to check status.".into()
                    }
                    VisaOutcome::Waiting => {
                        "Waiting for owner · Check status after visiting Visa.".into()
                    }
                    VisaOutcome::Unknown => "Outcome unknown · Check before trying again.".into(),
                };
                let mut acts = Vec::new();
                if sub.matches_account
                    && matches!(sub.outcome, VisaOutcome::Waiting | VisaOutcome::Unknown)
                {
                    acts.push(ViewAction::ghost(
                        format!("visa-check-{ix}"),
                        "Check status",
                        chk_dis,
                        VisaCmd::CheckOp(id),
                    ));
                    if s.workspace
                        .drafts
                        .get(&sub.task)
                        .is_some_and(|d| s.waiting(d) == Some(id))
                    {
                        acts.push(ViewAction::ghost(
                            format!("visa-continue-{ix}"),
                            "Review draft",
                            busy || i.dirty,
                            VisaCmd::SelectDraft {
                                task_id: sub.task.clone(),
                                proposal_id: None,
                            },
                        ));
                    }
                }
                if sub.outcome == VisaOutcome::Submitted && i.payout_target != Some(id) {
                    let pl = pick(rec.is_some(), "Edit payout", "Record payout");
                    acts.push(ViewAction::ghost(
                        format!("visa-payout-open-{ix}"),
                        pl,
                        !pay_ok,
                        VisaCmd::OpenPayout(id, rec),
                    ));
                }
                r.acts(&sub.title, lbl, acts);
                if sub.outcome == VisaOutcome::Submitted && i.payout_target == Some(id) {
                    r.slot(SLOT_PAYOUT_EDITOR);
                }
            }
        });
    }
    if s.activity.is_empty() {
        page.quiet("No local activity yet.");
        return;
    }
    if s.activity.len() > 5 {
        page.slot(SLOT_EVENT_FILTER);
    }
    page.slot(SLOT_EVENTS_VLIST);
}
