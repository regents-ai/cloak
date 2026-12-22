//! 3-OS Work -> Yukon Research Workbench service authority wrapper.
//!
//! Keeps `DesktopService` lock/posture/storage/runtime authority here while delegating
//! reusable Yukon cache, ledger, ops, and fetch helpers to `cloak-pack-work-markets`.

pub use cloak_core::yukon::{
    YukonCheckoutInspectReply, YukonCheckoutInspectRequest, YukonError, YukonFrontierPoint,
    YukonLeaderboard, YukonLedgerEntry, YukonPreflightReply, YukonPreflightRequest, YukonReceipt,
    YukonReply, YukonTrack, cancel_request, decode_history_bytes, valid_external_url,
};
pub use cloak_core::yukon_ops::{
    YukonOpPhase, YukonProposeSubmissionInput, YukonStageCandidateInput, YukonSubmissionOp,
    YukonTracePolicyVerdict,
};

#[cfg(feature = "pack-work-markets")]
pub use cloak_pack_work_markets::yukon::{
    YukonFetchEvent, YukonFetchKind, YukonLoadState, YukonOfflineCache, YukonOfflineState,
    YukonTrackCache, classify_yukon_load_state, decode_and_ingest_catalog_bytes,
    decode_and_ingest_history_bytes, ingest_catalog_into_cache, ingest_history_into_cache,
};

#[cfg(feature = "pack-work-markets")]
mod enabled {
    use super::*;
    use chrono::Utc;
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::{yukon as yk, yukon_ops as yko};
    use cloak_pack_work_markets::yukon as pack_yk;
    use std::path::Path;
    use uuid::Uuid;

    use crate::domains::types::PresenceEvidence;
    use crate::service::{DesktopService, wire_to_profile};

    pub struct ActiveYukonFetch {
        pub generation: u64,
        pub request_id: String,
        abort: Option<tokio::task::AbortHandle>,
    }

    impl ActiveYukonFetch {
        pub fn cancel(&mut self) {
            cancel_request(&self.request_id);
            if let Some(h) = self.abort.take() {
                h.abort();
            }
        }
        pub fn mark_finished(&mut self) {
            self.abort = None;
        }
    }

    impl Drop for ActiveYukonFetch {
        fn drop(&mut self) {
            self.cancel();
        }
    }

    macro_rules! yukon_unlocked_ops {
        ($(
            pub fn $name:ident(&$this:ident $(, $arg:ident: $ty:ty)*)
                -> Result<$ret:ty, YukonError> [$act:literal] |$d:ident| $body:expr;
        )+) => {
            $(
                pub fn $name(&$this $(, $arg: $ty)*) -> Result<$ret, YukonError> {
                    $this.with_yukon_unlocked($act, |$d| $body)
                }
            )+
        };
    }

    impl DesktopService {
        fn yukon_posture(&self, action: &str) -> Result<(SecurityProfile, bool, u64), YukonError> {
            self.with_inner(|g| {
                if g.meta.locked {
                    return Err(pack_yk::yerr(
                        "yukon_locked",
                        format!("Unlock Cloak before {action}."),
                    ));
                }
                Ok((
                    wire_to_profile(&g.meta.security_profile),
                    g.meta.offline_session_enforced,
                    g.meta.policy_epoch,
                ))
            })
        }

        fn with_yukon_unlocked<T>(
            &self,
            action: &str,
            f: impl FnOnce(&Path) -> Result<T, YukonError>,
        ) -> Result<T, YukonError> {
            self.yukon_posture(action)?;
            f(&self.data_dir())
        }

        fn extend_yukon_private_terms(&self, terms: &mut Vec<String>) {
            let ro = self.with_inner(|g| g.readonly_host_dir.clone());
            pack_yk::extend_private_terms_from_dirs(
                std::iter::once(self.data_dir()).chain(ro),
                terms,
            );
        }

        pub fn yukon_load_offline_state(
            &self,
            selected_track_id: Option<Uuid>,
        ) -> YukonOfflineState {
            pack_yk::load_offline_state_readonly(&self.data_dir(), selected_track_id)
        }

        pub fn yukon_save_offline_cache(
            &self,
            cache: &YukonOfflineCache,
        ) -> Result<(), YukonError> {
            self.with_yukon_unlocked("saving Yukon offline cache", |d| {
                pack_yk::save_offline_cache_in(d, cache)
            })
        }

        pub fn yukon_clear_offline_data(&self, clear_ledger: bool) -> Result<usize, YukonError> {
            self.with_yukon_unlocked("clearing Yukon offline data", |d| {
                pack_yk::clear_offline_data_in(d, clear_ledger)
            })
        }

        pub fn yukon_start_fetch(
            &self,
            generation: u64,
            kind: YukonFetchKind,
            via_tor: bool,
            tor_socks_proxy: Option<String>,
        ) -> Result<(ActiveYukonFetch, smol::channel::Receiver<YukonFetchEvent>), YukonError>
        {
            let (profile, offline, _) = self.yukon_posture("fetching live Yukon data")?;
            pack_yk::validate_fetch_posture(profile, offline, via_tor, tor_socks_proxy.as_deref())?;
            let (id, req) = pack_yk::build_yukon_request(generation, kind);
            let (tx, rx) = smol::channel::bounded(1);
            let join = self.runtime_bridge().spawn(async move {
                let ev = pack_yk::execute_yukon_fetch(
                    generation,
                    profile,
                    offline,
                    via_tor,
                    tor_socks_proxy,
                    req,
                )
                .await;
                let _ = tx.send(ev).await;
            });
            Ok((
                ActiveYukonFetch {
                    generation,
                    request_id: id,
                    abort: Some(join.abort_handle()),
                },
                rx,
            ))
        }

        pub fn yukon_list_shared_ledger(
            &self,
            track_id: Option<&str>,
        ) -> Result<Vec<YukonLedgerEntry>, YukonError> {
            pack_yk::list_shared_ledger_readonly(&self.data_dir(), track_id)
        }

        pub fn yukon_list_ops(
            &self,
            track_id: Option<Uuid>,
        ) -> Result<Vec<YukonSubmissionOp>, YukonError> {
            pack_yk::list_ops_readonly(&self.data_dir(), track_id)
        }

        yukon_unlocked_ops! {
            pub fn yukon_inspect_checkout(&self, req: YukonCheckoutInspectRequest)
                -> Result<YukonCheckoutInspectReply, YukonError>
                ["inspecting a Yukon checkout"] |_d| yk::inspect_checkout(req);
            pub fn yukon_upsert_shared_ledger(&self, entry: YukonLedgerEntry)
                -> Result<YukonLedgerEntry, YukonError>
                ["updating the Yukon ledger"] |d| yk::upsert_shared_ledger(d, entry);
            pub fn yukon_delete_shared_ledger(&self, entry_id: Uuid) -> Result<bool, YukonError>
                ["deleting a Yukon ledger entry"] |d| yk::delete_shared_ledger(d, entry_id);
            pub fn yukon_stage_candidate(&self, req: YukonStageCandidateInput, by: Option<String>)
                -> Result<YukonSubmissionOp, YukonError>
                ["staging a Yukon candidate"] |d| yko::stage_candidate(d, req, by);
            pub fn yukon_reconcile_submission(&self, op_id: Uuid, r: &[YukonReceipt], sid: Option<Uuid>)
                -> Result<YukonSubmissionOp, YukonError>
                ["reconciling a Yukon submission"] |d| yko::reconcile_submission(d, op_id, r, sid);
            pub fn yukon_withdraw_proposal(&self, op_id: Uuid) -> Result<YukonSubmissionOp, YukonError>
                ["withdrawing a Yukon proposal"] |d| yko::withdraw_proposal(d, op_id);
            pub fn yukon_resolve_needs_attention(&self, op_id: Uuid, rsid: Option<Uuid>, note: &str)
                -> Result<YukonSubmissionOp, YukonError>
                ["resolving a Yukon submission"] |d| yko::resolve_needs_attention(d, op_id, rsid, note);
            pub fn yukon_preflight_scan(&self, req: YukonPreflightRequest)
                -> Result<YukonPreflightReply, YukonError>
                ["running a Yukon preflight scan"] |_d| {
                    let mut req = req;
                    self.extend_yukon_private_terms(&mut req.private_terms);
                    yk::preflight_scan(req)
                };
            pub fn yukon_propose_submission(&self, req: YukonProposeSubmissionInput, terms: &[String], by: Option<String>)
                -> Result<YukonSubmissionOp, YukonError>
                ["proposing a Yukon submission"] |d| {
                    let mut merged = terms.to_vec();
                    self.extend_yukon_private_terms(&mut merged);
                    yko::propose_submission(d, req, &merged, &[], by)
                };
        }

        pub fn yukon_approve_proposal(
            &self,
            op_id: Uuid,
            expected_candidate_sha256: &str,
            presence: &PresenceEvidence,
            expected_gen: u64,
            expected_epoch: u64,
            ttl_secs: i64,
        ) -> Result<YukonSubmissionOp, YukonError> {
            if expected_candidate_sha256.trim().is_empty() {
                return Err(pack_yk::yerr(
                    "invalid_params",
                    "Reviewed candidate digest is required before approving.",
                ));
            }
            let (profile, offline, epoch) = {
                let mut g = self.lock_inner();
                if g.meta.locked {
                    return Err(pack_yk::yerr(
                        "yukon_locked",
                        "Cloak is locked; Yukon approval was not minted.",
                    ));
                }
                if g.meta.service_generation != expected_gen
                    || g.meta.policy_epoch != expected_epoch
                {
                    return Err(pack_yk::yerr(
                        "yukon_posture_changed",
                        "Session or security posture changed during confirmation; Yukon approval was not minted.",
                    ));
                }
                if !g.is_presence_authorized(
                    self.owner_principal_id,
                    &self.device_id,
                    presence,
                    true,
                ) {
                    return Err(pack_yk::yerr(
                        "yukon_presence_required",
                        "Fresh verified OS owner presence is required before approving a Yukon submission.",
                    ));
                }
                (
                    wire_to_profile(&g.meta.security_profile),
                    g.meta.offline_session_enforced,
                    g.meta.policy_epoch,
                )
            };
            let policy = yko::policy_snapshot_from_posture(profile, offline, epoch, Utc::now())?;
            let current = pack_yk::list_ops_readonly(&self.data_dir(), None)?
                .into_iter()
                .find(|op| op.op_id == op_id)
                .ok_or_else(|| pack_yk::yerr("yukon_not_found", "Proposal not found."))?;
            if current.phase != YukonOpPhase::PendingOwnerApproval {
                return Err(pack_yk::yerr(
                    "yukon_invalid_phase",
                    "Proposal is no longer awaiting owner approval.",
                ));
            }
            if current.candidate_sha256 != expected_candidate_sha256 {
                return Err(pack_yk::yerr(
                    "artifact_digest_mismatch",
                    "Proposal changed during confirmation. Review the updated proposal again.",
                ));
            }
            yko::approve_proposal(
                &self.data_dir(),
                op_id,
                &policy,
                self.owner_principal_id,
                &self.device_id,
                ttl_secs,
                policy.captured_at,
            )
        }

        pub fn yukon_verify_trace_policy(
            &self,
            cli_version: &str,
            policy_json: &str,
        ) -> Result<YukonTracePolicyVerdict, YukonError> {
            yko::parse_yukon_trace_policy(cli_version, policy_json)
        }
    }
}

#[cfg(feature = "pack-work-markets")]
pub use enabled::ActiveYukonFetch;
