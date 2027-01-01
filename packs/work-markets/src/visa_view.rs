//! Headless declarative view-model projection for `Work -> Visa CLI Work` (`@visa/cli@5.1.2`).
//! Supports free bounty & campaign earning, overdue reward settlement, owner-confirmed campaign
//! posting/management (real OUSD escrow), and experimental in-memory one-time card checkout.

use crate::catalog::VisaDraft;
use crate::view_dsl::{checkbox, choice_strip, confirm_block, ghost_control, primary_control};
use crate::visa::{
    AGENTS, CONSOLE, DOCS, MCP_PROMPT, VisaAccount, VisaAction, VisaConfirm, VisaInspection,
    VisaNavTarget, VisaOutcome, VisaPage, VisaSnapshot, WALLET, card_pay_state_label,
    format_daily_cap_bucket, format_ousd, format_usd, next_step, online_cmd, timestamp,
};
use cloak_core::visa::{
    CampaignVisibility, CardPayOutcome, CardPayState,
    Command::{self, *},
    EphemeralCard, Outcome, WorkerAccess,
};
use cloak_pack_sdk::path_safety::{end_truncate, middle_truncate, pick, plural};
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
pub const SLOT_CAMPAIGN_FORM: u8 = 9;
pub const SLOT_CARD_PAY_FORM: u8 = 10;

const INSTALL_CMD: &str = r#"npm install -g --prefix "$HOME/.local/share/cloak/visa-cli" --ignore-scripts @visa/cli@5.1.2"#;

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
    CheckCampaignOp(Uuid),
    InspectCampaign(String),
    CheckCardOp(Uuid),
    CancelCardOp(Uuid),
    OpenPayout(Uuid, Option<u64>),
}

pub enum VisaPendingLink<'a> {
    Static(&'a str),
    External(&'a str),
    Handoff { has_operation: bool },
}

pub struct VisaActiveHandoffView<'a> {
    pub summary: &'a str,
    pub checklist: &'a [String],
    pub operation: Option<Uuid>,
    pub retry_after_seconds: Option<u64>,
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
    pub confirm: Option<&'a VisaConfirm>,
    pub confirm_summary: Option<&'a str>,
    pub pending_link: Option<VisaPendingLink<'a>>,
    pub active_handoff: Option<VisaActiveHandoffView<'a>>,
    pub ephemeral_card: Option<&'a EphemeralCard>,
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
            Find | IncludeAll | Settle | PostCampaign | CheckCampaign | CampaignStatus
            | ManageCampaign | CardPay | CheckCardPay | CardCheckoutResult | CancelPayment => {
                self.allow_refresh
            }
        }
    }

    fn act_disabled(&self, action: &VisaAction) -> bool {
        use VisaAction::*;
        let busy = self.busy.is_some()
            && !matches!(
                action,
                Stop | Page(_) | Settings | Nav(_) | ClearEphemeralCard | DismissActiveHandoff
            );
        let blocked = match action {
            Run(c) => !self.cmd_allowed(*c),
            Link(_) | ExternalUrl(_) | OpenActiveHandoff | Arm(_) | Confirm | AttachFiles => {
                self.readonly_host
            }
            _ => false,
        };
        busy || blocked
    }

    fn g(&self, id: &str, label: impl Into<String>, action: VisaAction) -> ViewControl<VisaCmd> {
        let dis = self.act_disabled(&action);
        ghost_control(id, label, dis, VisaCmd::Act(action))
    }

    fn p(&self, id: &str, label: impl Into<String>, action: VisaAction) -> ViewControl<VisaCmd> {
        let dis = self.act_disabled(&action);
        primary_control(id, label, dis, VisaCmd::Act(action))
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
            VisaPage::Campaigns => build_campaigns(&mut page, s, i),
            VisaPage::CardPay => build_card_pay(&mut page, s, i),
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
                    i.act_disabled(&Run(Inspect)),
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
            Install => "Installing verified Node.js & Visa CLI 5.1.2…",
            Inspect => "Checking Visa CLI…",
            PostCampaign => "Posting campaign to Taskmarket…",
            CardPay | CheckCardPay => "Contacting Visa for experimental card checkout…",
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
                i.act_disabled(&Run(Inspect)),
                VisaCmd::Act(Run(Inspect)),
            )],
        );
    }
    if let Some(note) = i.notice {
        page.banner(None, ViewTone::InfoBlue, note, None, vec![]);
    }
    if let Some(h) = &i.active_handoff {
        let mut ctrls = vec![i.p(
            "visa-handoff-open",
            "Open approval link in Visa ↗",
            OpenActiveHandoff,
        )];
        if let Some(op) = h.operation {
            let dis = i.busy.is_some() || !i.allow_check;
            ctrls.push(ghost_control(
                "visa-handoff-check",
                "Check status",
                dis,
                match i.page {
                    VisaPage::Campaigns => VisaCmd::CheckCampaignOp(op),
                    VisaPage::CardPay => VisaCmd::CheckCardOp(op),
                    _ => VisaCmd::CheckOp(op),
                },
            ));
        }
        ctrls.push(i.g("visa-handoff-hide", "Hide", DismissActiveHandoff));
        let sub = match h.retry_after_seconds {
            Some(secs) => format!("{} · Suggested re-check in {secs}s.", h.summary),
            None => h.summary.to_owned(),
        };
        page.rows("visa-active-handoff", |r| {
            r.ctrls("Waiting for your approval in Visa", sub, ctrls);
            if !h.checklist.is_empty() {
                r.mono("visa-handoff-checklist", h.checklist.join("\n"));
            }
        });
    }
    let info: Option<(&'static str, String)> = match (&i.pending_link, i.confirm) {
        (Some(VisaPendingLink::Static(u)), _) | (Some(VisaPendingLink::External(u)), _) => {
            Some(("Open external link?", (*u).into()))
        }
        (Some(VisaPendingLink::Handoff { has_operation }), _) => {
            let m = pick(
                *has_operation,
                "Review this approval at app.visacli.sh. Return here and check its status.",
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
        (_, Some(VisaConfirm::SettleTask { title, .. })) => Some((
            "Collect overdue task reward?",
            format!("Ask Visa to settle '{title}' after its review window elapsed. 0 OUSD fee."),
        )),
        (_, Some(VisaConfirm::PostCampaign)) => Some((
            "Post campaign with real OUSD budget?",
            i.confirm_summary
                .unwrap_or("Confirm the exact OUSD campaign budget before posting.")
                .to_owned(),
        )),
        (_, Some(VisaConfirm::SettleEntry { task_id, worker })) => Some((
            "Pay campaign entry?",
            format!(
                "Pay worker {} from the pre-approved OUSD budget on campaign {task_id}. Payments are final.",
                middle_truncate(worker, 22)
            ),
        )),
        (_, Some(VisaConfirm::RejectEntry { task_id, worker })) => Some((
            "Reject campaign entry?",
            format!(
                "Turn down worker {} on campaign {task_id}. They receive nothing and cannot re-enter.",
                middle_truncate(worker, 22)
            ),
        )),
        (_, Some(VisaConfirm::CloseCampaign { task_id })) => Some((
            "End campaign?",
            format!(
                "Stop new entries on campaign {task_id} and return unspent OUSD to your Visa wallet."
            ),
        )),
        (_, Some(VisaConfirm::CardPay)) => Some((
            "Request experimental one-time Visa card?",
            i.confirm_summary
                .unwrap_or("Confirm the merchant URL and maximum USD amount.")
                .to_owned(),
        )),
        (_, Some(VisaConfirm::ReportCardOutcome { outcome, confirmed_not_pressed, .. })) => {
            let msg = match outcome {
                CardPayOutcome::Paid => "Report to Visa that the merchant checkout completed and was paid.",
                CardPayOutcome::Declined => "Report to Visa that the merchant declined the one-time card.",
                CardPayOutcome::NotSent if *confirmed_not_pressed => {
                    "Confirm you NEVER pressed the merchant Pay button and mark this card checkout Not sent."
                }
                CardPayOutcome::NotSent => {
                    "Report that you did not submit the card to the merchant checkout page."
                }
            };
            Some(("Confirm checkout result", msg.into()))
        }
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
        if let Some(cap) = &a.daily_cap {
            page.sec(
                "visa-daily-cap",
                Some("Visa daily cap headroom (advisory)"),
                None,
                |r| {
                    r.kv(
                        "Account daily cap",
                        "All agents",
                        format_daily_cap_bucket(&cap.owner),
                    )
                    .kv(
                        "Agent daily cap",
                        cap.agent_source.as_deref().unwrap_or("Agent"),
                        format_daily_cap_bucket(&cap.agent),
                    );
                },
            );
        }
        if !a.owner_steps.is_empty() {
            page.sec(
                "visa-owner-steps",
                Some("Owner actions needed in Visa"),
                None,
                |r| {
                    for (ix, step) in a.owner_steps.iter().enumerate() {
                        let sub = match &step.due_at {
                            Some(due) => format!("{} · Due {due}", step.message),
                            None => step.message.clone(),
                        };
                        let mut acts = Vec::new();
                        if let Some(url) = &step.url {
                            acts.push(ViewAction::ghost(
                                format!("visa-owner-step-{ix}"),
                                "Open in Visa ↗",
                                i.act_disabled(&ExternalUrl(url.clone())),
                                VisaCmd::Act(ExternalUrl(url.clone())),
                            ));
                        }
                        r.acts(&step.capability, sub, acts);
                    }
                },
            );
        }
        page.rows("visa-conn-bar", |r| {
            r.ctrls(
                "Actions",
                "",
                vec![
                    i.p("visa-work", "Find work", Page(VisaPage::Tasks)),
                    i.g("visa-go-campaigns", "Campaigns", Page(VisaPage::Campaigns)),
                    i.g(
                        "visa-go-card-pay",
                        "Card Pay (Beta)",
                        Page(VisaPage::CardPay),
                    ),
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
        .unwrap_or("Boundless Wallet, Connected Apps, Taskmarket, or copy the Visa MCP prompt.");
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
    page.quiet(concat!(
        "Check card verification in Visa. Posting campaigns uses real OUSD; ",
        "card pay is experimental and requires Touch ID + Visa approval.",
    ));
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
        let kind_note = match listing.and_then(|l| l.mode.as_deref()) {
            Some("campaign") => match listing.and_then(|l| l.places_left) {
                Some(n) => format!("Campaign · {} left", plural(n as usize, "spot", "spots")),
                None => "Campaign · flat per-entry reward".into(),
            },
            _ => pick(changed, "Updated task", "Task").into(),
        };
        page.quiet(format!(
            "{kind_note} · {} · Reward {} · Due {}",
            t.id,
            format_ousd(t.reward),
            timestamp(t.due)
        ));
        if let Some(url) = listing.and_then(|l| l.task_url.as_ref()) {
            actions.push(i.g(
                "visa-open-task-url",
                "Open public task ↗",
                ExternalUrl(url.clone()),
            ));
        }
        page.slot(SLOT_BRIEF_SCROLL);
        if changed && !i.reserved && files.is_empty() {
            let dis = busy || i.dirty || !i.allow_save || i.draft_text.trim().is_empty();
            actions.push(ghost_control(
                "visa-update-brief",
                "Save with updated task",
                dis || i.act_disabled(&UpdateBrief),
                VisaCmd::Act(UpdateBrief),
            ));
        }
    }
    if files.is_empty() {
        let dis = busy || !i.allow_save || i.reserved;
        let no_save =
            dis || !i.dirty || i.draft_text.trim().is_empty() || i.draft_text.len() > 64 * 1024;
        let save_dis = no_save || i.act_disabled(&Run(Save));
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
        no_rev || i.act_disabled(&Run(Review)),
        VisaCmd::Act(Run(Review)),
    ));
    actions.push(ghost_control(
        "visa-reopen",
        "Saved drafts",
        busy || i.dirty || i.act_disabled(&Run(State)),
        VisaCmd::Act(Run(State)),
    ));
    if saved.is_some_and(|d| !d.task.flagged) && !i.reserved && i.review_clean.is_none() {
        actions.push(ghost_control(
            "visa-compose",
            "Draft in local Chat",
            busy || i.act_disabled(&ComposeChat),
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
                    VisaOutcome::Submitted if sub.settled => {
                        "Submitted · Overdue reward settled".into()
                    }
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
                if sub.outcome == VisaOutcome::Submitted && sub.matches_account && !sub.settled {
                    let act = VisaAction::Arm(VisaConfirm::SettleTask {
                        op: id,
                        title: sub.title.clone(),
                    });
                    acts.push(ViewAction::ghost(
                        format!("visa-settle-{ix}"),
                        "Collect overdue reward",
                        chk_dis || i.act_disabled(&act),
                        VisaCmd::Act(act),
                    ));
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

fn build_campaigns(page: &mut ViewPage<VisaCmd>, s: &VisaSnapshot, i: &VisaViewInput<'_>) {
    use VisaAction::*;
    page.banner(
        None,
        ViewTone::InfoBlue,
        concat!(
            "Post a Taskmarket campaign backed by real OUSD escrow from your Visa wallet. ",
            "Approve the full budget first, then pay or reject entries, or end early for a refund.",
        ),
        None,
        vec![],
    );
    if i.connected {
        page.slot(SLOT_CAMPAIGN_FORM);
    } else {
        page.quiet("Connect a verified Visa agent in Overview to post or manage campaigns.");
    }
    if let Some(d) = &s.campaign_detail {
        let title = format!("Campaign {}", middle_truncate(&d.task_id, 20));
        page.sec("visa-campaign-detail", Some(&title), None, |r| {
            if let Some(p) = &d.progress {
                r.kv(
                    "Progress",
                    format!(
                        "Paid {} · Waiting {} · Rejected {}",
                        p.paid, p.waiting, p.rejected
                    ),
                    format!("Held {}", format_ousd(p.held_micros)),
                );
            }
            if let Some(sum) = &d.summary {
                r.kv("Status", sum, "");
            }
            if d.entries.is_empty() {
                r.kv(
                    "Waiting entries",
                    "No entries waiting for your decision.",
                    "",
                );
            }
            for (ix, e) in d.entries.iter().enumerate() {
                let pay = Arm(VisaConfirm::SettleEntry {
                    task_id: d.task_id.clone(),
                    worker: e.worker.clone(),
                });
                let rej = Arm(VisaConfirm::RejectEntry {
                    task_id: d.task_id.clone(),
                    worker: e.worker.clone(),
                });
                let sub = format!(
                    "{} · {}",
                    e.submitted_at.as_deref().unwrap_or("Entered"),
                    end_truncate(&e.work_summary, 120)
                );
                r.acts(
                    middle_truncate(&e.worker, 22),
                    sub,
                    vec![
                        ViewAction::primary(
                            format!("visa-camp-pay-{ix}"),
                            "Pay entry",
                            i.act_disabled(&pay),
                            VisaCmd::Act(pay),
                        ),
                        ViewAction::ghost(
                            format!("visa-camp-rej-{ix}"),
                            "Reject",
                            i.act_disabled(&rej),
                            VisaCmd::Act(rej),
                        ),
                    ],
                );
            }
        });
    }
    if s.campaigns.is_empty() {
        page.quiet("No posted campaigns on this device yet.");
        return;
    }
    let busy = i.busy.is_some();
    page.sec("visa-campaigns-list", Some("Your campaigns"), None, |r| {
        for (ix, cs) in s.campaigns.iter().enumerate() {
            let c = &cs.record;
            let vis = pick(
                c.visibility == CampaignVisibility::Public,
                "Public",
                "Unlisted",
            );
            let who = pick(
                c.worker_access == WorkerAccess::VerifiedOnly,
                "Verified",
                "Any worker",
            );
            let st = if c.closed {
                "Ended"
            } else {
                match c.outcome {
                    Outcome::Submitted => "Posted",
                    Outcome::Waiting => "Waiting in Visa",
                    Outcome::Declined => "Declined",
                    Outcome::Unknown => "Unknown",
                }
            };
            let sub = format!(
                "{st} · {} × {} = {} · {vis} · {who}",
                format_ousd(Some(c.entry_price_micros)),
                c.entries,
                format_ousd(Some(c.total_budget_micros)),
            );
            let mut acts = Vec::new();
            if cs.matches_account && matches!(c.outcome, Outcome::Waiting | Outcome::Unknown) {
                acts.push(ViewAction::ghost(
                    format!("visa-camp-chk-{ix}"),
                    "Check status",
                    busy || !i.allow_check,
                    VisaCmd::CheckCampaignOp(c.id),
                ));
            }
            if let Some(tid) = &c.task_id {
                acts.push(ViewAction::ghost(
                    format!("visa-camp-insp-{ix}"),
                    "Inspect entries",
                    busy || !i.allow_refresh,
                    VisaCmd::InspectCampaign(tid.clone()),
                ));
                if cs.matches_account && !c.closed {
                    let close = Arm(VisaConfirm::CloseCampaign {
                        task_id: tid.clone(),
                    });
                    acts.push(ViewAction::ghost(
                        format!("visa-camp-close-{ix}"),
                        "End campaign",
                        i.act_disabled(&close),
                        VisaCmd::Act(close),
                    ));
                }
            }
            if let Some(url) = &c.task_url {
                let open = ExternalUrl(url.clone());
                acts.push(ViewAction::ghost(
                    format!("visa-camp-url-{ix}"),
                    "Open page ↗",
                    i.act_disabled(&open),
                    VisaCmd::Act(open),
                ));
            }
            r.acts(end_truncate(&c.description_preview, 80), sub, acts);
        }
    });
}

fn build_card_pay(page: &mut ViewPage<VisaCmd>, s: &VisaSnapshot, i: &VisaViewInput<'_>) {
    use VisaAction::*;
    page.banner(
        None,
        ViewTone::SecurityOrange,
        concat!(
            "Experimental Visa Card Checkout: one-time card backed by your saved Visa card. ",
            "Requires Touch ID + Visa approval. Card details stay in memory only and never touch disk.",
        ),
        None,
        vec![],
    );
    if i.connected {
        page.slot(SLOT_CARD_PAY_FORM);
    } else {
        page.quiet("Connect a verified Visa agent in Overview to try experimental card checkout.");
    }
    if let Some(card) = i.ephemeral_card {
        let exp = format!("{}/{}", card.exp_month, card.exp_year);
        let opt_fields: [(&str, Option<&str>); 10] = [
            ("Card number", Some(&card.number)),
            ("Expiry", Some(&exp)),
            ("Security code", Some(&card.security_code)),
            ("Name", card.name.as_deref()),
            ("ZIP code", card.zip_code.as_deref()),
            ("Email", card.email.as_deref()),
            ("Street", card.street_address.as_deref()),
            ("City", card.city.as_deref()),
            ("State", card.state.as_deref()),
            ("Phone", card.phone.as_deref()),
        ];
        let op = card.operation;
        let awaiting = s
            .card_payments
            .iter()
            .any(|p| p.record.id == op && p.record.awaiting_not_sent_confirm);
        let hdr = format!(
            "One-time card (memory only) · {} · max {}",
            card.merchant_name,
            format_usd(card.max_micro_usd)
        );
        page.sec("visa-ephemeral-card", Some(&hdr), None, |r| {
            for (ix, (label, val)) in opt_fields
                .into_iter()
                .filter_map(|(k, v)| Some((k, v?)))
                .enumerate()
            {
                let copy = CopyDynamic(val.to_owned());
                r.acts(
                    label,
                    val,
                    vec![ViewAction::ghost(
                        format!("visa-card-copy-{ix}"),
                        "Copy",
                        false,
                        VisaCmd::Act(copy),
                    )],
                );
            }
            let rep = |outcome, confirmed| {
                Arm(VisaConfirm::ReportCardOutcome {
                    op,
                    outcome,
                    confirmed_not_pressed: confirmed,
                })
            };
            let ns_lbl = pick(awaiting, "Confirm never pressed Pay", "Mark not sent");
            r.ctrls(
                "After submitting on the merchant checkout page",
                concat!(
                    "If the checkout showed an ambiguous error after pressing Pay, do NOT ",
                    "report a result and do NOT retry — check your Visa card statement first.",
                ),
                vec![
                    i.p(
                        "visa-card-paid",
                        "Mark paid",
                        rep(CardPayOutcome::Paid, false),
                    ),
                    i.g(
                        "visa-card-declined",
                        "Mark declined",
                        rep(CardPayOutcome::Declined, false),
                    ),
                    i.g(
                        "visa-card-notsent",
                        ns_lbl,
                        rep(CardPayOutcome::NotSent, awaiting),
                    ),
                    i.g(
                        "visa-card-clear",
                        "Clear card from memory",
                        ClearEphemeralCard,
                    ),
                ],
            );
        });
    }
    if s.card_payments.is_empty() {
        page.quiet("No experimental card checkouts recorded on this device yet.");
        return;
    }
    let busy = i.busy.is_some();
    page.sec(
        "visa-card-history",
        Some("Card checkout records (metadata only)"),
        None,
        |r| {
            for (ix, ps) in s.card_payments.iter().enumerate() {
                let p = &ps.record;
                let sub = format!(
                    "{} · max {} · {} · {}",
                    card_pay_state_label(p.state),
                    format_usd(p.max_micro_usd),
                    end_truncate(&p.target_url, 64),
                    timestamp(Some(p.updated)),
                );
                let mut acts = Vec::new();
                if ps.matches_account
                    && matches!(
                        p.state,
                        CardPayState::AwaitingApproval
                            | CardPayState::HandedOver
                            | CardPayState::Unknown
                    )
                {
                    let lbl = pick(
                        p.state == CardPayState::AwaitingApproval,
                        "Check & collect card",
                        "Check status",
                    );
                    acts.push(ViewAction::ghost(
                        format!("visa-card-chk-{ix}"),
                        lbl,
                        busy || !i.allow_check,
                        VisaCmd::CheckCardOp(p.id),
                    ));
                }
                if ps.matches_account && p.state == CardPayState::AwaitingApproval {
                    acts.push(ViewAction::ghost(
                        format!("visa-card-cancel-{ix}"),
                        "Cancel payment",
                        busy || !i.allow_refresh,
                        VisaCmd::CancelCardOp(p.id),
                    ));
                }
                r.acts(&p.merchant_name, sub, acts);
            }
        },
    );
}
