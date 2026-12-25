//! IMD service authority: lock/posture revalidation, owner presence, local SQLite library
//! lookup, and side-effect-free keychain wallet reads.
//!
//! Reusable IMD snapshot assembly, atomic formatting, watch parsing, and paid-flow helpers
//! live in the optional `cloak-pack-work-markets` pack.

#[cfg(feature = "pack-work-markets")]
pub use cloak_pack_work_markets::imd::{
    ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot, ImdSpendPolicyInput,
    ImdSubmitQuoteInput, imd_compare_atomic, imd_decimal_to_atomic_string,
    imd_format_atomic_display, imd_parse_watch_batch,
};

#[cfg(not(feature = "pack-work-markets"))]
mod disabled {
    use cloak_core::imd::models::ImdRoute;
    use std::cmp::Ordering;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdServiceSnapshot;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdSpendPolicyInput;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdPermit2Input;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdPreflightInput;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdQuoteInput;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ImdSubmitQuoteInput;

    pub fn imd_decimal_to_atomic_string(_raw: &str, _decimals: u8) -> Option<String> {
        None
    }
    pub fn imd_compare_atomic(lhs: &str, rhs: &str) -> Ordering {
        lhs.cmp(rhs)
    }
    pub fn imd_format_atomic_display(
        atomic: &str,
        _decimals: u8,
        _symbol: &str,
        _grouped: bool,
    ) -> String {
        atomic.to_owned()
    }
    pub fn imd_parse_watch_batch(_raw: &str) -> Option<Vec<ImdRoute>> {
        None
    }
}

#[cfg(not(feature = "pack-work-markets"))]
pub use disabled::{
    ImdPermit2Input, ImdPreflightInput, ImdQuoteInput, ImdServiceSnapshot, ImdSpendPolicyInput,
    ImdSubmitQuoteInput, imd_compare_atomic, imd_decimal_to_atomic_string,
    imd_format_atomic_display, imd_parse_watch_batch,
};

#[cfg(feature = "pack-work-markets")]
mod enabled {
    use super::*;
    use std::path::Path;

    use cloak_core::imd::client::{ImdClientError, ImdNetworkPolicy};
    use cloak_core::imd::journal::{ImdJournalError, ImdTokenSpendPolicy};
    use cloak_core::imd::models::{ImdRoute, ImdWatchEntry};
    use cloak_core::imd::paid_flow::{
        ImdOrderStatusSummary, ImdPaidFlowError, ImdPreparedQuote, ImdRemotePreflightResult,
        ImdRequestProposal,
    };
    use cloak_core::imd::wallet::{
        IMD_WALLET_AAD, ImdLocalWalletStatus, ImdOnChainWalletStatus, ImdPermit2TxReceipt,
        ImdWalletCustody as Custody, ImdWalletError,
    };
    use cloak_core::imd::{
        ImdController as Ctrl, ImdDraftCheckReply, ImdInspectReply, ImdPolicyInput,
    };
    use cloak_core::security_profile::SecurityProfile;
    use cloak_core::storage::{
        SecretBackingStatus, SecretStore, read_bounded_regular_file_if_present,
    };
    use cloak_core::taskmarket::{EvmSecp256k1Signer, PaymentSigner, extract_overlap_probe_query};
    use cloak_pack_work_markets::imd::{
        ImdWorkCtx, ImdWorkError, collect_private_context_with_library,
    };

    use crate::domains::door_gateway::discover_live_tor_proxy;
    use crate::domains::wallet_review::custody_bridge::wipe_bytes;
    use crate::service::{DesktopService, PresenceEvidence, ServiceError, wire_to_profile};

    fn rate_limited(s: u64, u: &str) -> ServiceError {
        ServiceError::Runtime(format!(
            "IMD paused requests. Retry after {s}s (until {u})."
        ))
    }

    impl From<ImdClientError> for ServiceError {
        fn from(e: ImdClientError) -> Self {
            match e {
                ImdClientError::RateLimited {
                    retry_after_secs: s,
                    retry_after_rfc3339: u,
                } => rate_limited(s, &u),
                ImdClientError::Blocked(_) | ImdClientError::PolicyChanged => {
                    Self::ExecutionBlocked(e.to_string())
                }
                _ => Self::Runtime(e.to_string()),
            }
        }
    }

    impl From<ImdJournalError> for ServiceError {
        fn from(e: ImdJournalError) -> Self {
            match e {
                ImdJournalError::Storage(_) => Self::Runtime(e.to_string()),
                _ => Self::ExecutionBlocked(e.to_string()),
            }
        }
    }

    impl From<ImdWalletError> for ServiceError {
        fn from(e: ImdWalletError) -> Self {
            match e {
                ImdWalletError::Journal(j) => j.into(),
                ImdWalletError::Rpc(_) | ImdWalletError::Storage(_) => Self::Runtime(e.to_string()),
                _ => Self::ExecutionBlocked(e.to_string()),
            }
        }
    }

    impl From<ImdPaidFlowError> for ServiceError {
        fn from(e: ImdPaidFlowError) -> Self {
            use ImdPaidFlowError as E;
            match e {
                E::RateLimited {
                    retry_after_secs: s,
                    retry_after_rfc3339: u,
                } => rate_limited(s, &u),
                E::Wallet(w) => w.into(),
                E::Journal(j) => j.into(),
                E::MissingBearerSecret(_) => Self::ExecutionBlocked(
                    "The saved IMD order credential is unavailable on this device.".into(),
                ),
                E::Http { .. } | E::Incompatible(_) | E::Unreachable(_) | E::Storage(_) => {
                    Self::Runtime(e.to_string())
                }
                _ => Self::ExecutionBlocked(e.to_string()),
            }
        }
    }

    impl From<ImdWorkError> for ServiceError {
        fn from(e: ImdWorkError) -> Self {
            match e {
                ImdWorkError::Client(c) => c.into(),
                ImdWorkError::Journal(j) => j.into(),
                ImdWorkError::Wallet(w) => w.into(),
                ImdWorkError::Paid(p) => p.into(),
                ImdWorkError::Blocked(m) => Self::ExecutionBlocked(m),
                ImdWorkError::Runtime(m) => Self::Runtime(m),
            }
        }
    }

    fn read_library_hits(path: &Path, probe: &str) -> rusqlite::Result<Vec<(String, String)>> {
        use rusqlite::{Connection, OpenFlags};

        let q = extract_overlap_probe_query(probe);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let terms = q
            .split_whitespace()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        #[cfg(target_os = "macos")]
        let path = match path.strip_prefix("/") {
            Ok(r) if r.starts_with("tmp") || r.starts_with("var") => Path::new("/private").join(r),
            _ => path.to_owned(),
        };
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = if path.with_file_name("local-rag.sqlite3-wal").is_file() {
            Connection::open_with_flags(path, flags)?
        } else {
            let s = path
                .to_str()
                .ok_or_else(|| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
            let esc = s
                .replace('%', "%25")
                .replace('?', "%3f")
                .replace('#', "%23");
            Connection::open_with_flags(
                format!("file:{esc}?immutable=1"),
                flags | OpenFlags::SQLITE_OPEN_URI,
            )?
        };
        let mut stmt = db.prepare(
            "SELECT c.relative_path, substr(c.content, 1, 131072)
             FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid
             WHERE chunks_fts MATCH ?1 ORDER BY bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) LIMIT 12",
        )?;
        stmt.query_map([terms], |r| {
            Ok((format!("Library: {}", r.get::<_, String>(0)?), r.get(1)?))
        })?
        .collect()
    }

    fn read_wallet_bytes(store: &SecretStore, sealed: &[u8]) -> Result<Vec<u8>, ImdWalletError> {
        #[cfg(not(windows))]
        {
            use chacha20poly1305::{
                ChaCha20Poly1305, KeyInit, Nonce,
                aead::{Aead, Payload},
            };
            use cloak_core::storage::{SecretBacking, reject_symlink_path};

            let kp = store.legacy_local_key_path();
            reject_symlink_path(&kp)?;
            if kp.try_exists()? {
                if SecretStore::envelope_backing(sealed) != Some(SecretBacking::LocalKeyFile) {
                    return Err(ImdWalletError::Storage(
                        "Cannot verify the wallet while legacy key migration is pending.".into(),
                    ));
                }
                let bad = || ImdWalletError::CorruptedWallet("Invalid sealed wallet.".into());
                let nonce = sealed.get(8..20).ok_or_else(bad)?;
                let mut key =
                    read_bounded_regular_file_if_present(&kp, 32, "local key")?.ok_or_else(bad)?;
                let cipher = ChaCha20Poly1305::new_from_slice(&key);
                wipe_bytes(&mut key);
                let payload = Payload {
                    msg: &sealed[20..],
                    aad: IMD_WALLET_AAD,
                };
                return cipher
                    .map_err(|_| bad())?
                    .decrypt(Nonce::from_slice(nonce), payload)
                    .map_err(|_| bad());
            }
        }
        store
            .unprotect(sealed, IMD_WALLET_AAD)
            .map_err(|e| ImdWalletError::CorruptedWallet(e.to_string()))
    }

    fn read_wallet_status(dir: &Path) -> Result<ImdLocalWalletStatus, ImdWalletError> {
        let store = SecretStore::new(dir);
        let path = Custody::wallet_seal_path(dir);
        let Some(sealed) = read_bounded_regular_file_if_present(&path, 64 * 1024, "IMD wallet")?
        else {
            return Ok(ImdLocalWalletStatus {
                configured: false,
                address: None,
                backing: store.backing_status(),
            });
        };
        let bytes = read_wallet_bytes(&store, &sealed)?;
        let bad = || ImdWalletError::CorruptedWallet("Invalid wallet key.".into());
        let key = String::from_utf8(bytes).map_err(|e| {
            wipe_bytes(&mut e.into_bytes());
            bad()
        })?;
        let t = key.trim();
        let hex = t
            .strip_prefix("0x")
            .or_else(|| t.strip_prefix("0X"))
            .unwrap_or(t);
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            wipe_bytes(&mut key.into_bytes());
            return Err(bad());
        }
        let signer = EvmSecp256k1Signer::from_private_key_hex(key).map_err(|_| bad())?;
        let backing = SecretStore::envelope_backing(&sealed).ok_or_else(bad)?;
        Ok(ImdLocalWalletStatus {
            configured: true,
            address: Some(signer.payer_address().to_owned()),
            backing: SecretBackingStatus::from_backing(backing),
        })
    }

    fn private_ctx(
        c: &ImdWorkCtx,
        brief: &str,
        url: Option<&str>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let probe = format!("{brief}\n{}", url.unwrap_or_default());
        collect_private_context_with_library(&c.dir, c.host.as_deref(), &probe, |p, q| {
            read_library_hits(p, q).unwrap_or_default()
        })
    }

    impl DesktopService {
        fn live_imd_ctx(
            &self,
            via_tor: bool,
            require_unlocked: bool,
        ) -> Result<ImdWorkCtx, ServiceError> {
            let g = self.lock_inner();
            if require_unlocked {
                g.require_wallet_unlocked()?;
            }
            let dir = g
                .db_path
                .parent()
                .unwrap_or(&g.workspace_agent.workspace_root)
                .to_path_buf();
            let host = g.readonly_host_dir.clone();
            let locked = g.meta.locked;
            let profile = if locked {
                SecurityProfile::LocalOnly
            } else {
                wire_to_profile(&g.meta.security_profile)
            };
            let offline = locked || g.meta.offline_session_enforced;
            let tor_avail = !locked && g.meta.tor_available;
            let (svc_gen, epoch) = (g.meta.service_generation, g.meta.policy_epoch);
            drop(g);
            let tor_socks_proxy = discover_live_tor_proxy(&dir, host.as_deref(), tor_avail);
            Ok(ImdWorkCtx {
                dir,
                host,
                pi: ImdPolicyInput {
                    security_profile: profile,
                    offline_session_enforced: offline,
                    via_tor,
                    tor_socks_proxy,
                },
                svc_gen,
                epoch,
            })
        }

        fn live_imd_policy(
            &self,
            via_tor: bool,
        ) -> impl Fn() -> ImdNetworkPolicy + Send + Sync + 'static {
            let svc = self.clone();
            let (svc_gen, epoch) =
                self.with_inner(|g| (g.meta.service_generation, g.meta.policy_epoch));
            move || match svc.live_imd_ctx(via_tor, true) {
                Ok(c) if (c.svc_gen, c.epoch) == (svc_gen, epoch) => c.pi.to_network_policy(),
                _ => ImdNetworkPolicy {
                    profile: SecurityProfile::LocalOnly,
                    offline: true,
                    via_tor,
                    tor_ready: false,
                },
            }
        }

        fn verify_imd_presence(
            &self,
            p: &PresenceEvidence,
            exp_gen: u64,
            exp_ep: u64,
        ) -> Result<(), ServiceError> {
            let mut g = self.lock_inner();
            g.require_wallet_unlocked()?;
            if g.meta.service_generation != exp_gen || g.meta.policy_epoch != exp_ep {
                return Err(ServiceError::StaleRevisionOrGeneration {
                    expected_rev: exp_ep,
                    got_rev: g.meta.policy_epoch,
                    expected_gen: exp_gen,
                    got_gen: g.meta.service_generation,
                });
            }
            if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, p, true) {
                return Err(ServiceError::PresenceFailed(
                    "Verify your identity again to approve this IMD action.".into(),
                ));
            }
            Ok(())
        }

        /// Reads local state without recovery, lock files, wallet migration or quote expiry.
        pub fn imd_local_snapshot(
            &self,
            via_tor: bool,
        ) -> Result<ImdServiceSnapshot, ServiceError> {
            let c = self.live_imd_ctx(via_tor, false)?;
            Ok(c.build_local_snapshot(read_wallet_status(&c.dir)))
        }

        pub fn imd_add_watch_target(
            &self,
            raw: &str,
            label: Option<&str>,
        ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            Ctrl::add_watch_target(&c.dir, raw, label).map_err(ServiceError::ExecutionBlocked)
        }

        pub fn imd_remove_watch_target(
            &self,
            kind: &str,
            value: &str,
        ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            Ctrl::remove_watch_target(&c.dir, kind, value).map_err(ServiceError::Runtime)
        }

        pub fn imd_check_draft_disclosure(
            &self,
            output_kind: &str,
            brief: &str,
            url: Option<&str>,
        ) -> Result<ImdDraftCheckReply, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            let (terms, corpus) = private_ctx(&c, brief, url);
            Ctrl::check_draft_disclosure(output_kind, brief, url, &terms, &corpus)
                .map_err(ServiceError::ExecutionBlocked)
        }

        pub async fn imd_inspect_route(
            &self,
            route: ImdRoute,
            via_tor: bool,
            req_id: Option<String>,
        ) -> Result<ImdInspectReply, ServiceError> {
            let c = self.live_imd_ctx(via_tor, true)?;
            let live = self.live_imd_policy(via_tor);
            Ok(
                Ctrl::inspect_or_cached_live(&c.dir, &route, &c.pi, live, req_id.as_deref())
                    .await?,
            )
        }

        pub fn imd_create_wallet(
            &self,
            backup: cloak_core::credentials::NewWalletBackup,
        ) -> Result<ImdLocalWalletStatus, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            let entry = backup
                .create_work_key(&c.dir, cloak_core::vault::WalletKind::Imd)
                .map_err(|e| ServiceError::Worker(e.to_string()))?;
            self.lock_inner().require_wallet_unlocked()?;
            Ok(Custody::import_wallet_entry_in(&c.dir, &entry)?)
        }

        pub fn imd_save_spend_policy(
            &self,
            input: ImdSpendPolicyInput,
        ) -> Result<ImdTokenSpendPolicy, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            Ok(c.save_spend_policy(input)?)
        }

        pub async fn imd_fetch_onchain_status(
            &self,
            via_tor: bool,
            rpc_url: Option<String>,
        ) -> Result<ImdOnChainWalletStatus, ServiceError> {
            let c = self.live_imd_ctx(via_tor, true)?;
            Ok(
                c.fetch_onchain_status(rpc_url.as_deref(), self.live_imd_policy(via_tor))
                    .await?,
            )
        }

        pub async fn imd_approve_permit2(
            &self,
            input: ImdPermit2Input,
            presence: &PresenceEvidence,
        ) -> Result<ImdPermit2TxReceipt, ServiceError> {
            self.verify_imd_presence(
                presence,
                input.expected_service_generation,
                input.expected_policy_epoch,
            )?;
            let live = self.live_imd_policy(input.via_tor);
            let c = self.live_imd_ctx(input.via_tor, true)?;
            Ok(c.approve_permit2(input, live).await?)
        }

        pub async fn imd_run_remote_preflight(
            &self,
            i: ImdPreflightInput,
        ) -> Result<ImdRemotePreflightResult, ServiceError> {
            let c = self.live_imd_ctx(i.via_tor, true)?;
            let (terms, corpus) = private_ctx(&c, &i.brief, i.public_source_url.as_deref());
            let live = self.live_imd_policy(i.via_tor);
            Ok(c.run_remote_preflight(&i, &terms, &corpus, live).await?)
        }

        pub async fn imd_request_paid_quote(
            &self,
            i: ImdQuoteInput,
        ) -> Result<ImdPreparedQuote, ServiceError> {
            let c = self.live_imd_ctx(i.via_tor, true)?;
            Ok(c.request_paid_quote(&i, self.live_imd_policy(i.via_tor))
                .await?)
        }

        pub async fn imd_submit_approved_quote(
            &self,
            i: ImdSubmitQuoteInput,
            presence: &PresenceEvidence,
        ) -> Result<ImdOrderStatusSummary, ServiceError> {
            self.verify_imd_presence(
                presence,
                i.expected_service_generation,
                i.expected_policy_epoch,
            )?;
            let live = self.live_imd_policy(i.via_tor);
            let c = self.live_imd_ctx(i.via_tor, true)?;
            Ok(c.submit_approved_quote(&i, live).await?)
        }

        pub fn imd_dismiss_proposal(
            &self,
            proposal_id: &str,
            reason: &str,
        ) -> Result<Vec<ImdRequestProposal>, ServiceError> {
            let c = self.live_imd_ctx(false, true)?;
            Ok(c.dismiss_proposal(proposal_id, reason)?)
        }

        pub async fn imd_reconcile_order(
            &self,
            op_id: &str,
            via_tor: bool,
        ) -> Result<ImdOrderStatusSummary, ServiceError> {
            let c = self.live_imd_ctx(via_tor, true)?;
            Ok(c.reconcile_order(op_id, self.live_imd_policy(via_tor))
                .await?)
        }

        pub async fn imd_recover_orders_by_payer(
            &self,
            via_tor: bool,
        ) -> Result<usize, ServiceError> {
            let c = self.live_imd_ctx(via_tor, true)?;
            Ok(c.recover_orders_by_payer(self.live_imd_policy(via_tor))
                .await?)
        }
    }
}
