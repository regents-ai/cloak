//! Explicit app links and time-limited permissions. Proposals are never executable here.
use super::*;
use cloak_core::shared_wallet::ConnectionState;
use std::collections::HashMap;

fn connection_state_label(state: ConnectionState) -> &'static str {
    match state {
        ConnectionState::Chosen => "Chosen",
        ConnectionState::Inherited => "Inherited",
        ConnectionState::Disconnected => "Disconnected",
        ConnectionState::Unconfigured => "Unconfigured",
        ConnectionState::Unavailable => "Unavailable",
    }
}

fn amount(micro: u64) -> String {
    format!("{}.{:06} USDC", micro / 1_000_000, micro % 1_000_000)
}

fn requester(name: &str, id: Uuid) -> String {
    let name: String = name
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(80)
        .collect();
    format!("{name} · {id}")
}

impl Panel<'_> {
    pub(super) fn connections(
        &self,
        selected: Option<&Account>,
        offset: usize,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Div {
        let links = &self.snapshot.connections;
        let by_id: HashMap<Uuid, &Account> =
            self.snapshot.accounts.iter().map(|a| (a.id, a)).collect();
        let start = clamp_page_offset(offset, links.len());
        let mut page = UiSurface::col()
            .gap_2()
            .child(UiSurface::heading_sm("App connections"))
            .child(UiSurface::quiet(
                "Connecting an app assigns one role only — it does not grant local agent access \
                or change on-chain approvals. Unchecked on-chain allowances are unknown here. \
                Using one address across apps can link activity.",
                cx,
            ));
        for link in links.iter().skip(start).take(PAGE_SIZE) {
            let old = link.account_id.and_then(|id| by_id.get(&id).copied());
            let state_label = connection_state_label(link.state);
            let current = match (link.state, old) {
                (ConnectionState::Chosen | ConnectionState::Inherited, Some(a)) => {
                    format!("{state_label} · {} · {}", a.label, a.address)
                }
                (ConnectionState::Unavailable, _) => {
                    "Unavailable · Bound account is archived or missing. Choose another account \
                    or disconnect."
                        .to_owned()
                }
                (ConnectionState::Disconnected, _) => {
                    "Disconnected · No active account until you connect one.".to_owned()
                }
                (ConnectionState::Unconfigured, _) => {
                    "Unconfigured · Choose an account to connect this role.".to_owned()
                }
                (_, None) => state_label.to_owned(),
            };
            let mut title = if link.asset_network.is_empty() {
                link.label.clone()
            } else {
                format!("{} · {}", link.label, link.asset_network)
            };
            if self.snapshot.preferred_antseed.as_deref() == Some(link.app.as_str()) {
                title.push_str(" · Preferred");
            }
            let mut actions = UiSurface::row_wrap();
            if let Some(account) = selected
                && link.account_id != Some(account.id)
            {
                let id = account.id;
                let app = link.app.clone();
                actions = actions.child(self.change(
                    format!("wallet-link-{app}"),
                    "Use account",
                    format!(
                        "Connect {} ({}) to {} ({})?\nCurrent · {current}\nReusing an address \
                        may link activity across apps. No funds move and agent access stays \
                        separate.",
                        link.label, link.asset_network, account.label, account.address
                    ),
                    move || Mutation::Connect {
                        app: app.clone(),
                        account_id: id,
                    },
                    cx,
                ));
            }
            if link.account_id.is_some() || link.state == ConnectionState::Unavailable {
                let app = link.app.clone();
                actions = actions.child(self.change(
                    format!("wallet-unlink-{app}"),
                    "Disconnect",
                    format!(
                        "Disconnect {}?\nCurrent · {current}\nExisting funds, on-chain approvals, \
                        and agent permissions stay separate.",
                        link.label
                    ),
                    move || Mutation::Disconnect { app: app.clone() },
                    cx,
                ));
            }
            page = page.child(Row::sub(title, current, actions, cx));
        }
        page.child(pager(start, links.len(), cx))
            .when(cfg!(feature = "pack-private-crypto"), |page| {
                page.child(Row::sub(
                    "Tacit Starfish",
                    "For a new Starfish setup, choose an Ethereum account in Private → Tacit \
                     and sign the wallet message locally. Existing Starfish wallets stay unchanged.",
                    Btn::v_win_act(
                        "wallet-open-starfish",
                        "Open Tacit…",
                        Btn::Ghost,
                        |v: &mut WorkspaceWindow, w, cx| {
                            v.navigate_destination(
                                CloakDestination::PrivateFunds { sub: Rail::Tacit },
                                w,
                                cx,
                            );
                        },
                        cx,
                    ),
                    cx,
                ))
            })
    }

    fn identity(&self, app_id: Uuid) -> String {
        let name = self
            .snapshot
            .agents
            .iter()
            .find(|(id, _)| *id == app_id)
            .map_or("Unavailable app", |(_, name)| name.as_str());
        requester(name, app_id)
    }

    pub(super) fn agent_access(
        &self,
        page: Page,
        selected: Option<&Account>,
        offset: usize,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Div {
        let s = self.snapshot;
        let sections = [
            (Page::Agents, "Grant access", s.agents.len()),
            (Page::Grants, "Permissions", s.grants.len()),
            (Page::Proposals, "Proposals", s.pending.len()),
        ];
        let mut tabs = UiSurface::row_wrap();
        let mut total = 0;
        for (i, (destination, label, count)) in sections.into_iter().enumerate() {
            if page == destination {
                total = count;
            }
            tabs = tabs.child(Btn::v_choice(
                ("wallet-agents-tab", i),
                format!("{label} ({count})"),
                page == destination,
                move |v: &mut WorkspaceWindow, cx| {
                    v.update_cloud_ui(cx, |ui| {
                        let c = &mut ui.wallet_center;
                        c.select(c.selected, destination);
                    })
                },
                cx,
            ));
        }
        let start = clamp_page_offset(offset, total);
        let mut body = UiSurface::col().gap_2().child(tabs).child(UiSurface::quiet(
            "Separate from app connections. Unlock Private to use agent tools. Access lasts 24 \
            hours. Agents cannot see keys, sign, or transfer funds.",
            cx,
        ));
        match page {
            Page::Agents => {
                body = body.child(UiSurface::quiet(
                    "Address only shares the selected Base address. Allow proposals also \
                    accepts unsigned Base USDC drafts for your review.",
                    cx,
                ));
                if total == 0 {
                    body = body.child(UiSurface::quiet(
                        "Connect an app or resume a paused app to grant access.",
                        cx,
                    ));
                }
                for (app_id, name) in s.agents.iter().skip(start).take(PAGE_SIZE) {
                    let app_id = *app_id;
                    let app = requester(name, app_id);
                    let mut buttons = UiSurface::row_wrap();
                    if let Some(a) = selected {
                        let account_id = a.id;
                        for (access, label, scope) in [
                            (Access::Receive, "Address only", "read this Base address"),
                            (
                                Access::Propose,
                                "Allow proposals",
                                "read this Base address and propose unsigned USDC payments",
                            ),
                        ] {
                            buttons = buttons.child(self.change(
                                format!("wallet-grant-{label}-{app_id}"),
                                label,
                                format!(
                                    "Allow {app} to {scope} for 24 hours?\n{}\nThis \
                                    replaces this app’s permission for this account. \
                                    Spending is disabled.",
                                    a.address
                                ),
                                move || Mutation::Grant {
                                    app_id,
                                    account_id,
                                    access,
                                },
                                cx,
                            ));
                        }
                    }
                    body = body.child(Row::sub(app, "Connected app", buttons, cx));
                }
            }
            Page::Grants => {
                if total == 0 {
                    body = body.child(UiSurface::quiet("No active permissions.", cx));
                }
                for grant in s.grants.iter().skip(start).take(PAGE_SIZE) {
                    let (account_id, app_id) = (grant.account_id, grant.app_id);
                    let app = self.identity(app_id);
                    let access = match grant.access {
                        Access::Receive => "Address only",
                        Access::Propose => "Address + USDC proposals",
                    };
                    body = body.child(Row::sub(
                        app.clone(),
                        format!(
                            "{access} · {} · Expires {}",
                            grant.address,
                            grant.expires_at.format("%Y-%m-%d %H:%M UTC")
                        ),
                        self.change(
                            format!("wallet-revoke-{app_id}-{account_id}"),
                            "Revoke",
                            format!("Revoke access for {app} to {}?", grant.address),
                            move || Mutation::Revoke { app_id, account_id },
                            cx,
                        ),
                        cx,
                    ));
                }
            }
            Page::Proposals => {
                body = body.child(UiSurface::quiet(
                    "All accounts · Unsigned agent drafts only (not payment receipts — see \
                    Activity for payments). Verify the destination independently. Dismissing \
                    never sends money.",
                    cx,
                ));
                if total == 0 {
                    body = body.child(UiSurface::quiet("No pending proposals.", cx));
                }
                for draft in s.pending.iter().skip(start).take(PAGE_SIZE) {
                    let id = draft.id;
                    let value = amount(draft.amount_micro_usdc);
                    body = body.child(
                        UiSurface::card(format!("wallet-proposal-{id}"), cx)
                            .child(UiSurface::heading_sm(format!("{value} · Base · Unsigned")))
                            .child(UiSurface::quiet(
                                format!(
                                    "{} · {}",
                                    self.identity(draft.app_id),
                                    draft.created_at.format("%Y-%m-%d %H:%M UTC")
                                ),
                                cx,
                            ))
                            .child(UiSurface::selectable_mono(
                                format!("wallet-source-{id}"),
                                format!("From  {}", draft.address),
                                cx,
                            ))
                            .child(UiSurface::selectable_mono(
                                format!("wallet-destination-{id}"),
                                format!("To    {}", draft.recipient),
                                cx,
                            ))
                            .child(self.change(
                                format!("wallet-dismiss-{id}"),
                                "Dismiss",
                                format!("Dismiss the draft for {value} to {}?", draft.recipient),
                                move || Mutation::Dismiss { id },
                                cx,
                            )),
                    );
                }
            }
            _ => {}
        }
        body.child(pager(start, total, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Uuid, amount, requester};
    #[test]
    fn drafts_keep_base_units_and_identity() {
        assert_eq!(amount(1), "0.000001 USDC");
        assert_eq!(amount(u64::MAX), "18446744073709.551615 USDC");
        assert_eq!(
            requester("My\n\u{202e}app", Uuid::nil()),
            format!("Myapp · {}", Uuid::nil())
        );
    }
}
