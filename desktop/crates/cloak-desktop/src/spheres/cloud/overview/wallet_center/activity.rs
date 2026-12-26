//! Read-only payment activity (Antseed on Base, OpenRouter on Tempo) and attention summary.
use super::*;
use cloak_core::shared_wallet::ConnectionState;
use cloak_desktop_service::domains::shared_wallet::ActivityRow;
use cloak_platform::chrome::{CloudSubRoute, WorkSubRoute};
use cloak_ui_kit::StatusPill;

fn matches_activity(row: &ActivityRow, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    let chain = if row.antseed {
        "antseed base eip155:8453"
    } else {
        "openrouter tempo eip155:4217"
    };
    let status = if row.needs_attention {
        "needs attention unresolved"
    } else {
        "resolved"
    };
    let has = |s: &str, tok: &str| s.to_ascii_lowercase().contains(tok);
    let has_opt = |opt: Option<&String>, tok: &str| opt.is_some_and(|v| has(v, tok));
    q.split_whitespace().all(|tok| {
        if tok == "resolved" || tok == "unresolved" {
            return row.needs_attention == (tok == "unresolved");
        }
        chain.contains(tok)
            || status.split_whitespace().any(|s| s.starts_with(tok))
            || has_opt(row.payer.as_ref(), tok)
            || has_opt(row.recipient.as_ref(), tok)
            || has_opt(row.beneficiary.as_ref(), tok)
            || has(&row.amount, tok)
            || has(row.transfer, tok)
            || has(row.delivery, tok)
            || has(row.next, tok)
    })
}

impl Panel<'_> {
    pub(super) fn attention_summary(&self, cx: &mut Context<WorkspaceWindow>) -> Option<Div> {
        let unresolved = self
            .snapshot
            .activity
            .iter()
            .filter(|r| r.needs_attention)
            .count();
        let issues = self.snapshot.activity_issues.len();
        let unavailable = self
            .snapshot
            .connections
            .iter()
            .filter(|c| c.state == ConnectionState::Unavailable)
            .count();
        let (behind, unverified) = self
            .roots
            .order
            .iter()
            .filter_map(|id| self.roots.by_id.get(id))
            .fold((0usize, 0usize), |(b, u), root| {
                match root.backed_up_count {
                    Some(n) if (n as usize) < root.total => (b + 1, u),
                    None => (b, u + 1),
                    _ => (b, u),
                }
            });
        let parts: Vec<String> = [
            (unresolved, "unresolved payment", "unresolved payments"),
            (
                issues,
                "unreadable activity source",
                "unreadable activity sources",
            ),
            (unavailable, "unavailable app role", "unavailable app roles"),
            (behind, "backup behind", "backups behind"),
            (unverified, "backup unverified", "backups unverified"),
        ]
        .into_iter()
        .filter(|(n, _, _)| *n > 0)
        .map(|(n, s, p)| Format::plural(n, s, p))
        .collect();
        if parts.is_empty() {
            return None;
        }
        let links: Vec<AnyElement> = [
            (
                unresolved > 0 || issues > 0,
                "wallet-attention-activity",
                "Review activity",
                Page::Activity,
            ),
            (
                unavailable > 0,
                "wallet-attention-apps",
                "Review apps",
                Page::Apps,
            ),
            (
                behind > 0 || unverified > 0,
                "wallet-attention-recovery",
                "Review backups",
                Page::Recovery,
            ),
        ]
        .into_iter()
        .filter(|(show, _, _, dest)| *show && self.scope.page != *dest)
        .map(|(_, id, label, dest)| {
            Btn::v_ghost(
                id,
                label,
                move |view: &mut WorkspaceWindow, cx| {
                    view.update_cloud_ui(cx, |ui| {
                        let c = &mut ui.wallet_center;
                        c.select(c.selected, dest);
                    });
                },
                cx,
            )
            .into_any_element()
        })
        .collect();
        let action =
            (!links.is_empty()).then(|| UiSurface::row_wrap().children(links).into_any_element());
        Some(
            PostureBanner::new(NoticeTone::SecurityOrange, "Needs attention")
                .body(parts.join(" · "))
                .maybe_action(action)
                .render(cx),
        )
    }

    pub(super) fn activity(
        &self,
        query: &str,
        reset_gen: u64,
        offset: usize,
        nav: (bool, bool),
        cx: &mut Context<WorkspaceWindow>,
    ) -> Div {
        let mut page = UiSurface::col()
            .gap_2()
            .child(UiSurface::heading_sm("Payment activity"))
            .child(UiSurface::quiet(
                "Read-only Antseed (Base) and OpenRouter (Tempo) records on this device. \
                Archived and legacy receipts stay visible. Open an app to check status or recover.",
                cx,
            ));
        if !self.snapshot.activity_issues.is_empty() {
            let detail = self
                .snapshot
                .activity_issues
                .iter()
                .map(|m| redact_diagnostic_text(m))
                .collect::<Vec<_>>()
                .join(" · ");
            page = page.child(PostureBanner::note(
                NoticeTone::SecurityOrange,
                "Partial activity — some records could not be read",
                detail,
                cx,
            ));
        }
        let has_query = !query.trim().is_empty();
        page = page.child(WalletSearchField {
            parent: cx.weak_entity(),
            page: Page::Activity,
            generation: self.scope.generation,
            epoch: self.scope.epoch,
            reset_gen,
            placeholder: "Search app, original address, chain, or state",
            initial_query: query.to_owned(),
            has_query,
        });

        let total_attention = self
            .snapshot
            .activity
            .iter()
            .filter(|r| r.needs_attention)
            .count();
        let (attention, recent): (Vec<_>, Vec<_>) = self
            .snapshot
            .activity
            .iter()
            .filter(|r| matches_activity(r, query))
            .partition(|r| r.needs_attention);
        if has_query && total_attention > attention.len() {
            let hidden = total_attention - attention.len();
            page = page.child(Row::sub(
                format!(
                    "{} outside this search",
                    Format::plural(hidden, "unresolved payment", "unresolved payments")
                ),
                "Unresolved items stay reachable regardless of history limits.",
                Btn::view(
                    "wallet-activity-show-all",
                    "Show all",
                    Btn::Ghost,
                    false,
                    |this: &mut WorkspaceWindow, cx| this.clear_wallet_search(cx),
                    cx,
                ),
                cx,
            ));
        }

        if self.snapshot.activity.is_empty() {
            let empty_msg = if self.snapshot.activity_issues.is_empty() {
                "No Antseed or OpenRouter payment records on this device."
            } else {
                "No readable Antseed or OpenRouter payment records."
            };
            return page.child(UiSurface::quiet(empty_msg, cx));
        }
        if attention.is_empty() && recent.is_empty() {
            return page.child(Row::sub(
                "No matching activity",
                "Try Antseed, OpenRouter, Base, Tempo, an original address, or a status.",
                Btn::view(
                    "wallet-activity-clear-empty",
                    "Clear search",
                    Btn::Ghost,
                    false,
                    |this: &mut WorkspaceWindow, cx| this.clear_wallet_search(cx),
                    cx,
                ),
                cx,
            ));
        }
        if !attention.is_empty() {
            page = page.child(UiSurface::heading_xs(format!(
                "Needs attention · {}",
                attention.len()
            )));
            for row in attention {
                page = page.child(self.activity_row(row, nav, cx));
            }
        }
        if !recent.is_empty() {
            let start = clamp_page_offset(offset, recent.len());
            page = page.child(UiSurface::heading_xs(format!(
                "Recent history · {}",
                recent.len()
            )));
            for row in recent.iter().copied().skip(start).take(PAGE_SIZE) {
                page = page.child(self.activity_row(row, nav, cx));
            }
            page = page.child(pager(start, recent.len(), cx));
        }
        page
    }

    fn activity_row(
        &self,
        row: &ActivityRow,
        nav: (bool, bool),
        cx: &mut Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let (provider, network, open_label, target, nav_ok, nav_note) = if row.antseed {
            (
                "Antseed",
                "Base",
                "Open Antseed top-up…",
                CloakDestination::work_item(WorkSubRoute::Antseed, "use"),
                nav.0,
                "Antseed top-up view is unavailable (Work hidden or pack disabled).",
            )
        } else {
            (
                "OpenRouter",
                "Tempo",
                "Open OpenRouter credits…",
                CloakDestination::Cloud {
                    sub: CloudSubRoute::OpenRouter,
                },
                nav.1,
                "OpenRouter credits require Normal Web while online.",
            )
        };
        let open_btn = nav_ok.then(|| {
            Btn::v_win_act(
                format!("wallet-act-open-{}", row.id),
                open_label,
                Btn::Ghost,
                move |view: &mut WorkspaceWindow, w, cx| {
                    view.navigate_with_return(
                        "Wallets",
                        CloakDestination::Cloud {
                            sub: CloudSubRoute::Wallets,
                        },
                        target.clone(),
                        w,
                        cx,
                    );
                },
                cx,
            )
        });
        let head = UiSurface::row_wrap()
            .gap_1p5()
            .child(UiSurface::heading_xs(format!(
                "{provider} · {} · {network}",
                row.amount
            )))
            .when(row.needs_attention, |r| {
                r.child(StatusPill::label(
                    "Needs attention",
                    NoticeTone::SecurityOrange,
                    cx,
                ))
            });
        let mut card = UiSurface::outlined_card(format!("wallet-act-row-{}", row.id), cx)
            .when(row.needs_attention, |c| {
                c.border_color(NoticeTone::SecurityOrange.subtle_border(cx))
            })
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(head)
                    .children(open_btn),
            )
            .child(UiSurface::quiet(
                format!(
                    "Transfer: {} · Delivery: {} · {}",
                    row.transfer, row.delivery, row.updated
                ),
                cx,
            ));
        card = match row.payer.as_deref().filter(|s| !s.is_empty()) {
            Some(payer) => card.child(UiSurface::selectable_mono(
                format!("wallet-act-payer-{}", row.id),
                format!("From  {payer}"),
                cx,
            )),
            None => card.child(UiSurface::quiet(
                "From · Original payer unavailable on this record",
                cx,
            )),
        };
        if let Some(recipient) = row.recipient.as_deref().filter(|s| !s.is_empty()) {
            card = card.child(UiSurface::selectable_mono(
                format!("wallet-act-to-{}", row.id),
                format!("To    {recipient}"),
                cx,
            ));
        }
        if let Some(beneficiary) = row.beneficiary.as_deref().filter(|s| !s.is_empty()) {
            card = card.child(UiSurface::quiet(format!("Account · {beneficiary}"), cx));
        }
        if !row.next.is_empty() {
            card = card.child(UiSurface::quiet(format!("Next · {}", row.next), cx));
        }
        if !nav_ok {
            card = card.child(UiSurface::quiet(nav_note, cx));
        }
        card
    }
}
