//! Owner-only account browser, local search, and recovery scope clarity.
use super::*;
use cloak_core::shared_wallet::Connection;
use cloak_core::wallet_access::AgentGrant;
use std::collections::HashMap;

pub(super) struct RootRow<'a> {
    pub(super) label: &'a str,
    pub(super) first_address: &'a str,
    pub(super) backed_up_count: Option<u32>,
    pub(super) total: usize,
    pub(super) archived: usize,
}

pub(super) struct RootIndex<'a> {
    pub(super) order: Vec<Uuid>,
    pub(super) by_id: HashMap<Uuid, RootRow<'a>>,
}

impl<'a> RootIndex<'a> {
    pub(super) fn new(snapshot: &'a Snapshot) -> Self {
        let mut order = Vec::new();
        let mut by_id: HashMap<Uuid, RootRow<'a>> = HashMap::new();
        for a in &snapshot.accounts {
            let Some(wid) = a.wallet_id else { continue };
            if let Some(row) = by_id.get_mut(&wid) {
                row.total += 1;
                row.archived += usize::from(a.archived);
                if a.index == 0 {
                    row.label = a.label.as_str();
                    row.first_address = a.address.as_str();
                    row.backed_up_count = a.backed_up_count;
                }
            } else {
                order.push(wid);
                by_id.insert(
                    wid,
                    RootRow {
                        label: a.label.as_str(),
                        first_address: a.address.as_str(),
                        backed_up_count: a.backed_up_count,
                        total: 1,
                        archived: usize::from(a.archived),
                    },
                );
            }
        }
        Self { order, by_id }
    }
}

struct AccountRefs<'a> {
    connections: HashMap<Uuid, Vec<&'a Connection>>,
    grants: HashMap<Uuid, Vec<&'a AgentGrant>>,
    agents: HashMap<Uuid, &'a str>,
}

impl<'a> AccountRefs<'a> {
    fn new(snapshot: &'a Snapshot) -> Self {
        let mut connections: HashMap<Uuid, Vec<&'a Connection>> = HashMap::new();
        for link in &snapshot.connections {
            if let Some(id) = link.account_id {
                connections.entry(id).or_default().push(link);
            }
        }
        let mut grants: HashMap<Uuid, Vec<&'a AgentGrant>> = HashMap::new();
        for grant in &snapshot.grants {
            grants.entry(grant.account_id).or_default().push(grant);
        }
        let agents = snapshot
            .agents
            .iter()
            .map(|(id, name)| (*id, name.as_str()))
            .collect();
        Self {
            connections,
            grants,
            agents,
        }
    }
}

fn account_label(a: &Account) -> String {
    match a.wallet_id {
        Some(_) => a.label.clone(),
        None => format!("{} · Independent key", a.label),
    }
}

fn backup_coverage(backed_up: Option<u32>, total: usize) -> String {
    match backed_up {
        Some(covered) if (covered as usize) >= total => format!(
            "Verified backup covers all {}",
            Format::plural(total, "address", "addresses")
        ),
        Some(covered) => format!(
            "Last verified backup covers {covered} of {total} addresses — save an updated .cloakseed"
        ),
        None => format!(
            "Backup coverage unknown ({} in this wallet) — save a verified .cloakseed",
            Format::plural(total, "address", "addresses")
        ),
    }
}

fn uses_summary(links: &[&Connection], grant_count: usize, shared_wallet: bool) -> String {
    let mut nets: Vec<&str> = Vec::new();
    let mut labels: Vec<&str> = Vec::new();
    for link in links {
        if !link.asset_network.is_empty() && !nets.contains(&link.asset_network) {
            nets.push(link.asset_network);
        }
        if !labels.contains(&link.label.as_str()) {
            labels.push(link.label.as_str());
        }
    }
    let mut parts = Vec::new();
    if !nets.is_empty() {
        parts.push(nets.join(" · "));
    }
    if !labels.is_empty() {
        parts.push(format!("Used by {}", labels.join(", ")));
    } else if grant_count == 0 {
        parts.push("No apps connected".into());
    }
    if grant_count > 0 {
        parts.push(format!(
            "{} (Base)",
            Format::plural(grant_count, "agent grant", "agent grants")
        ));
    }
    parts.push(if shared_wallet {
        ".cloakseed".into()
    } else {
        ".cloakvault".into()
    });
    parts.join(" · ")
}

fn matches_search(refs: &AccountRefs<'_>, account: &Account, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    let label_lc = account.label.to_ascii_lowercase();
    let addr_lc = account.address.to_ascii_lowercase();
    let custody = if account.wallet_id.is_some() {
        "shared wallet .cloakseed"
    } else {
        "independent key .cloakvault"
    };
    let status = if account.archived {
        "archived"
    } else if account.default {
        "default active"
    } else {
        "active"
    };
    let uses = refs
        .connections
        .get(&account.id)
        .map_or(&[][..], Vec::as_slice);
    let grants = refs.grants.get(&account.id).map_or(&[][..], Vec::as_slice);
    q.split_whitespace().all(|tok| {
        label_lc.contains(tok)
            || addr_lc.contains(tok)
            || custody.contains(tok)
            || status.contains(tok)
            || uses.iter().any(|link| {
                link.label.to_ascii_lowercase().contains(tok)
                    || link.asset_network.to_ascii_lowercase().contains(tok)
                    || link.app.eq_ignore_ascii_case(tok)
            })
            || grants.iter().any(|g| {
                "base".contains(tok)
                    || (g.access == Access::Propose && "usdc".contains(tok))
                    || refs
                        .agents
                        .get(&g.app_id)
                        .is_some_and(|name| name.to_ascii_lowercase().contains(tok))
            })
    })
}

impl Panel<'_> {
    pub(super) fn address(
        &self,
        account: &Account,
        explicit_selection: bool,
        page: Page,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let id = account.id;
        let addr = account.address.clone();
        let expected = self.scope;
        let root_info = account
            .wallet_id
            .and_then(|wid| self.roots.by_id.get(&wid).map(|row| (wid, row)));
        let mut actions = UiSurface::row_wrap().child(Btn::view(
            "wallet-copy",
            "Copy address",
            Btn::Secondary,
            false,
            move |view: &mut WorkspaceWindow, cx| {
                if view.wallet_scope(cx) == Some(expected) {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                }
            },
            cx,
        ));
        if page != Page::Accounts {
            actions = actions.child(Btn::v_ghost(
                "wallet-select",
                "Change account",
                |view: &mut WorkspaceWindow, cx| {
                    view.update_cloud_ui(cx, |ui| {
                        let center = &mut ui.wallet_center;
                        center.select(center.selected, Page::Accounts);
                    });
                },
                cx,
            ));
        } else {
            if let Some((wallet_id, root)) = root_info {
                let next = root.total + 1;
                let root_name = root.label;
                actions = actions
                    .child(self.change(
                        "wallet-new-address",
                        "Add address",
                        format!(
                            "Derive address #{next} from {root_name}’s existing recovery root? \
                            It shares this wallet’s .cloakseed backup. Save a new backup \
                            afterward to cover all {next} addresses."
                        ),
                        move || Mutation::NewAddress { wallet_id },
                        cx,
                    ))
                    .child(self.edit_button(Form::Backup(wallet_id), cx));
            }
            if !account.default {
                actions = actions.child(self.change(
                    "wallet-default",
                    "Make default",
                    format!(
                        "Suggest {} ({}) for future connections? Existing connections keep \
                        their accounts and no spending authority is granted.",
                        account.label, account.address
                    ),
                    move || Mutation::Default { account_id: id },
                    cx,
                ));
            }
            actions = actions.child(if explicit_selection {
                self.change(
                    "wallet-archive",
                    "Archive",
                    format!(
                        "Archive {} ({})? Check balances, open payments, approvals, and deposits \
                        first. Funds stay on-chain. Connected apps disconnect, any default \
                        clears, and agent permissions revoke. Unarchiving restores visibility only.",
                        account.label, account.address
                    ),
                    move || Mutation::Archive { account_id: id },
                    cx,
                )
            } else {
                Btn::view(
                    "wallet-archive",
                    "Archive",
                    Btn::Secondary,
                    true,
                    |_, _| {},
                    cx,
                )
            });
        }

        let status_prefix = match (explicit_selection, account.default) {
            (true, true) => "Selected · Default",
            (true, false) => "Selected",
            (false, true) => "Default (not explicitly selected)",
            (false, false) => "Active account (not explicitly selected)",
        };
        let custody = match root_info {
            Some((_, root)) => format!(
                "{status_prefix} · Shared wallet address {} of {} · {}",
                account.index + 1,
                root.total,
                backup_coverage(account.backed_up_count, root.total)
            ),
            None => format!("{status_prefix} · Independent key · .cloakvault backup"),
        };
        let note = match page {
            Page::Apps => {
                "Target for ‘Use account’ below. Connecting changes one role only without moving \
                funds or granting agent access."
            }
            Page::Agents | Page::Grants | Page::Proposals => {
                "Target for new 24-hour local agent permissions below."
            }
            Page::Accounts if !explicit_selection => {
                "Select an account below before archiving. Selecting here never changes an app’s \
                existing payer."
            }
            Page::Accounts => {
                "Selecting an account inspects it here without changing any app’s payer."
            }
            Page::Activity | Page::Recovery => "",
        };
        let links: Vec<&Connection> = self
            .snapshot
            .connections
            .iter()
            .filter(|c| c.account_id == Some(account.id))
            .collect();
        let grants = self
            .snapshot
            .grants
            .iter()
            .filter(|g| g.account_id == account.id)
            .count();

        UiSurface::card("wallet-current", cx)
            .child(UiSurface::heading_sm(account_label(account)))
            .child(UiSurface::quiet(custody, cx))
            .when(!note.is_empty(), |c| c.child(UiSurface::quiet(note, cx)))
            .child(UiSurface::selectable_mono(
                "wallet-current-address",
                account.address.clone(),
                cx,
            ))
            .child(UiSurface::quiet(
                uses_summary(&links, grants, account.wallet_id.is_some()),
                cx,
            ))
            .child(actions)
    }

    pub(super) fn accounts(
        &self,
        selected_id: Option<Uuid>,
        query: &str,
        reset_gen: u64,
        offset: usize,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Div {
        let mut list = UiSurface::col().gap_2();
        let accounts = &self.snapshot.accounts;
        if accounts.is_empty() {
            list = list
                .child(UiSurface::heading_sm("Set up Personal"))
                .child(UiSurface::quiet(
                    "New wallet creates a shared wallet and verifies an encrypted .cloakseed \
                    backup. Import phrase adds an English BIP39 seed. Restore independent \
                    .cloakvault keys under Recovery.",
                    cx,
                ));
        }
        list = list.child(
            UiSurface::row_wrap()
                .child(self.edit_button(Form::Create, cx))
                .child(self.edit_button(Form::Import, cx))
                .child(self.edit_button(Form::Restore, cx)),
        );
        if accounts.is_empty() {
            return list;
        }
        let refs = AccountRefs::new(self.snapshot);
        let has_query = !query.trim().is_empty();
        let filtered: Vec<&Account> = accounts
            .iter()
            .filter(|a| matches_search(&refs, a, query))
            .collect();
        let heading = if has_query {
            format!("All accounts · {} of {}", filtered.len(), accounts.len())
        } else {
            format!("All accounts · {}", accounts.len())
        };
        list = list
            .child(UiSurface::quiet(
                "New wallet creates a separate root. Use Add address above to derive from an \
                existing shared wallet. Restore adds without replacing existing accounts.",
                cx,
            ))
            .child(UiSurface::heading_xs(heading))
            .child(WalletSearchField {
                parent: cx.weak_entity(),
                page: Page::Accounts,
                generation: self.scope.generation,
                epoch: self.scope.epoch,
                reset_gen,
                placeholder: "Search label, address, app, asset, or network",
                initial_query: query.to_owned(),
                has_query,
            });

        let start = clamp_page_offset(offset, filtered.len());
        if filtered.is_empty() {
            return list.child(Row::sub(
                "No matching accounts",
                "Try a label, address, app, asset, or network.",
                Btn::view(
                    "wallet-accounts-clear-empty",
                    "Clear search",
                    Btn::Ghost,
                    false,
                    |this: &mut WorkspaceWindow, cx| this.clear_wallet_search(cx),
                    cx,
                ),
                cx,
            ));
        }

        for a in filtered.iter().copied().skip(start).take(PAGE_SIZE) {
            let id = a.id;
            let deliberate = selected_id == Some(id);
            let button = if a.archived {
                self.change(
                    format!("wallet-recover-{id}"),
                    "Unarchive",
                    format!(
                        "Restore {} ({}) to visibility? Prior connections and agent permissions \
                        stay revoked until reconnected.",
                        a.label, a.address
                    ),
                    move || Mutation::Unarchive { account_id: id },
                    cx,
                )
            } else {
                Btn::view(
                    format!("wallet-select-{id}"),
                    if deliberate { "Selected" } else { "Select" },
                    Btn::Ghost,
                    deliberate,
                    move |view: &mut WorkspaceWindow, cx| {
                        view.update_cloud_ui(cx, |ui| ui.wallet_center.selected = Some(id))
                    },
                    cx,
                )
            };
            let mut title = account_label(a);
            if deliberate {
                title.push_str(" · Selected");
            }
            if a.default {
                title.push_str(" · Default");
            }
            if a.archived {
                title.push_str(" · Archived");
            }
            let links = refs.connections.get(&id).map_or(&[][..], Vec::as_slice);
            let grants = refs.grants.get(&id).map_or(0, Vec::len);
            let detail = format!(
                "{}\n{}",
                a.address,
                uses_summary(links, grants, a.wallet_id.is_some())
            );
            list = list.child(Row::sub(title, detail, button, cx));
        }
        list.child(pager(start, filtered.len(), cx))
    }

    pub(super) fn recovery(&self, offset: usize, cx: &mut Context<WorkspaceWindow>) -> Div {
        let mut page = UiSurface::col()
            .gap_2()
            .child(UiSurface::heading_sm("Shared wallets · .cloakseed"))
            .child(UiSurface::quiet(
                "Key backups restore addresses only. App connections, agent permissions, unsigned \
                drafts, and payment history stay on this device. After device loss, check each \
                provider before replacing a suspected payment. Independent .cloakvault keys stay \
                separate below.",
                cx,
            ));

        let total = self.roots.order.len();
        let start = clamp_page_offset(offset, total);
        for &wallet_id in self.roots.order.iter().skip(start).take(PAGE_SIZE) {
            let Some(root) = self.roots.by_id.get(&wallet_id) else {
                continue;
            };
            let count = Format::plural(root.total, "address", "addresses");
            let title = if root.archived > 0 {
                format!("{} · {count} ({} archived)", root.label, root.archived)
            } else {
                format!("{} · {count}", root.label)
            };
            let sub = format!(
                "{} · {}",
                root.first_address,
                backup_coverage(root.backed_up_count, root.total)
            );
            page = page.child(Row::sub(
                title,
                sub,
                self.edit_button(Form::Backup(wallet_id), cx),
                cx,
            ));
        }
        page = page.child(pager(start, total, cx));

        let legacy_total = self
            .snapshot
            .accounts
            .iter()
            .filter(|a| a.wallet_id.is_none())
            .count();
        if legacy_total > 0 {
            page = page.child(UiSurface::quiet(
                format!(
                    "{} in this profile — back up, verify, or restore entries with .cloakvault \
                    below.",
                    Format::plural(legacy_total, "independent key", "independent keys")
                ),
                cx,
            ));
        }

        page = page.child(UiSurface::heading_sm("Other recovery methods"));
        for (id, title, hint, sub) in [
            (
                "private",
                "Shielded EVM",
                "12 words or original signing device plus pool records",
                Rail::PrivacyPools,
            ),
            (
                "zcash",
                "Zcash",
                "24 words and birthday height (separate from EVM backups)",
                Rail::Zcash,
            ),
            (
                "tacit",
                "Tacit Starfish",
                "Original Ethereum account, Tacit root, or .cloakstar backup",
                Rail::Tacit,
            ),
            (
                "seal",
                "SEAL",
                "Save recovery words, gas signer, and protocol backup separately",
                Rail::Seal,
            ),
            (
                "aztec",
                "Aztec",
                "Use an encrypted .cloakaztec backup",
                Rail::Aztec,
            ),
        ] {
            if !cfg!(feature = "pack-private-crypto")
                && !matches!(sub, Rail::PrivacyPools | Rail::Zcash)
            {
                continue;
            }
            page = page.child(Row::sub(
                title,
                hint,
                Btn::v_win_act(
                    format!("wallet-recovery-{id}"),
                    "Open…",
                    Btn::Ghost,
                    move |view: &mut WorkspaceWindow, w, cx| {
                        view.navigate_destination(CloakDestination::PrivateFunds { sub }, w, cx);
                    },
                    cx,
                ),
                cx,
            ));
        }
        page
    }
}
