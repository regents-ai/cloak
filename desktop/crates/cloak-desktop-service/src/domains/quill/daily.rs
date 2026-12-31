//! Keep chat permissions and network access in the desktop service.
use super::{DesktopService, ServiceInner, available, broadcast_workspace_update, resolve_text};
use crate::domains::coinbase::{CoinbaseScope, check_posture};
pub use cloak_core::predict::{
    BANKROLLS, Board, Evidence, Feed, Lane, Limit, Row,
    daily::{Change, Daily},
    desk,
};
use cloak_core::predict::{daily::Ticket, desk::Action};

pub(super) fn view(g: &ServiceInner, mode: desk::Mode, verified: bool) -> Board {
    let blocked = check_posture(&g.meta, None, true)
        .err()
        .map(|e| e.to_string());
    let q = &g.skycloak.quill;
    q.daily.view(
        mode,
        q.paused,
        blocked,
        verified,
        resolve_text(&g.workspace_agent),
    )
}

pub(super) fn change(g: &mut ServiceInner, change: Change) -> Result<(), String> {
    let q = &mut g.skycloak.quill;
    if matches!(change, Change::Clear) {
        // Keep a journal suggestion independent of the cleared markets.
        for turn in q.pending.values_mut() {
            turn.match_markets = false;
        }
    }
    q.daily
        .change(change, q.paused, resolve_text(&g.workspace_agent))
}

pub struct Request {
    ticket: Ticket,
    scope: CoinbaseScope,
    action: desk::Action,
    pub tab: Option<desk::Mode>,
}

impl DesktopService {
    /// Only a pending proposal for this exact handoff, under the current session policy.
    pub fn quill_desktop_reply(&self, target: &str) -> Option<String> {
        let epoch = {
            let g = self.lock_inner();
            if !available(&g) || g.meta.apps_paused {
                return None;
            }
            check_posture(&g.meta, None, true).ok()?;
            g.meta.policy_epoch
        };
        let reply = cloak_core::regents_mcp::prediction_reply(&self.data_dir(), target, epoch)?;
        let g = self.lock_inner();
        (available(&g) && !g.meta.apps_paused && g.meta.policy_epoch == epoch).then_some(reply)
    }

    pub fn quill_begin_refresh(&self) -> Option<Request> {
        self.quill_begin_read(Action::Catalogue)
    }

    pub fn quill_begin_read(&self, action: Action) -> Option<Request> {
        let mut g = self.lock_inner();
        if !available(&g) {
            return None;
        }
        let q = &mut g.skycloak.quill;
        let ticket = q.daily.begin(&action, q.paused)?;
        let scope = CoinbaseScope {
            expected_generation: g.meta.service_generation,
            expected_policy_epoch: g.meta.policy_epoch,
        };
        let req = Request {
            ticket,
            scope,
            action,
            tab: None,
        };
        broadcast_workspace_update(&mut g, None);
        Some(req)
    }

    pub fn quill_refresh_markets(&self, req: Request) {
        let check = |g: &ServiceInner| {
            if !available(g) || !g.skycloak.quill.daily.current(req.ticket) {
                return Err("Market refresh cancelled.".to_owned());
            }
            check_posture(&g.meta, Some(req.scope), true).map_err(|e| e.to_string())
        };
        let (mut desk, known) = self.lock_inner().skycloak.quill.daily.snapshot(&req.action);
        if let Some(tab) = req.tab {
            desk.browse_from(tab, &req.action);
        }
        let result = desk.read(&self.data_dir(), &req.action, known, || {
            check(&self.lock_inner())
        });
        if matches!(req.action, Action::PaperH100)
            && let Some(paper) = desk.paper.as_mut()
        {
            super::h100::assess(self, paper, || check(&self.lock_inner()).is_ok());
        }
        let mut g = self.lock_inner();
        let allowed = check(&g).map(|_| ());
        let inner = &mut *g;
        inner.skycloak.quill.daily.complete(
            req.ticket,
            &req.action,
            desk,
            allowed,
            result,
            resolve_text(&inner.workspace_agent),
        );
        broadcast_workspace_update(&mut g, None);
    }

    pub(crate) fn forget_prediction_connection(&self) {
        let mut g = self.lock_inner();
        g.skycloak.quill.daily.disconnect();
        broadcast_workspace_update(&mut g, None);
    }
}
