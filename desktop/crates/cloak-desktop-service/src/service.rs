//! Core `DesktopService` container, constructors (`open_production` + `open_fixture_pilot`),
//! shared Tokio <-> `smol` runtime bridge ownership, and internal projection helpers.
//!
//! Domain methods live in strictly file-disjoint submodules under `crate::domains::*`.

use chrono::Utc;
use cloak_core::agent_home::{CapabilityScope, PolicyDimensions, PolicySnapshot};
use cloak_core::memory_governor::{MemoryGovernor, physical_usable_budget_bytes};
use cloak_core::security_profile::SecurityProfile;
use cloak_platform::{OwnerPresenceAuth, PlatformCapabilities};
use cloak_preferences::{PendingSharePlan, PreferencesDocument};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
#[cfg(any(test, feature = "fixture-pilot"))]
use wallet_clear_sign_core::types::UNCERTAIN_DISPATCH_MESSAGE;
use wallet_clear_sign_core::{project_for_inbox, sha256_prefixed_jcs};

#[cfg(feature = "pack-p2p-serving")]
use crate::domains::antseed::AntseedRuntimeSlot;
use crate::domains::door_gateway::DoorGatewaySlot;
use crate::domains::skycloak::SkycloakDomainState;
pub use crate::domains::types::{
    ChatMessage, ChatReplayState, DEFAULT_EVENT_QUEUE_CAPACITY, DOOR_GATEWAY_POLICY_FILE,
    DOOR_GATEWAY_POLICY_VERSION, DispatchFaultInjector, DoorCoverSnapshot, DoorGatewayConfig,
    DoorGatewayPolicy, DoorGatewaySnapshot, DoorParanoidSnapshot, DoorRewriteSnapshot,
    DrainOutcome, EventSubscriber, HostInterruptionPoint, LifecycleEvent, MAX_DOOR_PORT,
    MIN_DOOR_PORT, PresenceEvidence, ProverLeaseHandle, STREAM_CHUNKS, SaveAckScope, ServiceError,
    ServiceEvent, ServiceEventKind, ServiceSnapshot, TeardownAck, ThreadSaveAck,
};
use crate::domains::workspace_agent::WorkspaceAgentState;
#[cfg(any(test, feature = "fixture-pilot"))]
use crate::fake_worker::FakeCustodyWorker;
use crate::host_readonly::{OAuthCallbackParams, ReadOnlyHostSnapshot, inspect_readonly_host_dir};
#[cfg(any(test, feature = "fixture-pilot"))]
use crate::ledger::AttemptRecord;
use crate::ledger::{HostLedger, ServiceMeta};
#[cfg(any(test, feature = "fixture-pilot"))]
use crate::preferences::fixture_preferences;
use crate::runtime_bridge::RuntimeBridge;

pub(crate) struct ServiceInner {
    pub(crate) ledger: HostLedger,
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub(crate) worker: Option<FakeCustodyWorker>,
    pub(crate) meta: ServiceMeta,
    pub(crate) private_unlock_monotonic: Option<std::time::Instant>,
    pub(crate) ledger_was_fresh: bool,
    #[cfg(target_os = "macos")]
    pub(crate) mac_archive_available: bool,
    pub(crate) fixture_mode: bool,
    pub(crate) os_auth_in_progress: bool,
    pub(crate) presence_lock_epoch: u64,
    pub(crate) boundless_verified: Option<(String, std::time::Instant)>,
    pub(crate) pending_presence_nonces: BTreeSet<String>,
    pub(crate) active_prover: Option<ProverLeaseHandle>,
    pub(crate) governor: MemoryGovernor,
    pub(crate) subscribers: Vec<Arc<Mutex<EventSubscriber>>>,
    pub(crate) next_event_seq: u64,
    pub(crate) chat: ChatReplayState,
    pub(crate) chat_stream_cursor: usize,
    pub(crate) db_path: PathBuf,
    pub(crate) preferences: PreferencesDocument,
    pub(crate) ephemeral_chat_notes:
        BTreeMap<(String, u64), Vec<crate::domains::preferences::EphemeralChatPreference>>,
    pub(crate) pending_share_plan: Option<PendingSharePlan>,
    pub(crate) disposable_apps_home: PathBuf,
    pub(crate) cloak_onefold_data_dir: PathBuf,
    pub(crate) readonly_host_dir: Option<PathBuf>,
    pub(crate) readonly_host_snapshot: ReadOnlyHostSnapshot,
    pub(crate) pending_oauth_callbacks: BTreeMap<String, OAuthCallbackParams>,
    pub(crate) monerium_prod_unlocked_fence: Option<(u64, u64, Uuid)>,
    pub(crate) monerium_loopback_task: Option<tokio::task::JoinHandle<()>>,
    #[cfg(feature = "pack-private-crypto")]
    pub(crate) monerium_loopback_error: Option<String>,
    #[cfg(test)]
    pub(crate) monerium_loopback_override: Option<String>,
    pub(crate) workspace_agent: WorkspaceAgentState,
    pub(crate) skycloak: SkycloakDomainState,
    pub(crate) door_gateway: DoorGatewaySlot,
    #[cfg(feature = "pack-private-crypto")]
    pub(crate) blackthorn_bridge: Arc<crate::domains::blackthorn::ManagedBlackthornBridge>,
    #[cfg(feature = "pack-p2p-serving")]
    pub(crate) antseed: AntseedRuntimeSlot,
    #[cfg(feature = "pack-peer-bridge")]
    pub(crate) peer_workers: Arc<cloak_pack_peer_bridge::workers::PeerWorkerManager>,
    pub(crate) boundless: crate::domains::boundless_sessions::BoundlessRuntimeState,
    pub(crate) local_ipc: Option<crate::ipc::LocalIpcServer>,
}

impl ServiceInner {
    pub(crate) fn data_dir(&self) -> PathBuf {
        self.db_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_agent.workspace_root.clone())
    }
}

/// Shared UI-agnostic desktop application service.
#[derive(Clone)]
pub struct DesktopService {
    pub(crate) inner: Arc<Mutex<ServiceInner>>,
    /// Serializes invalidation/teardown/disconnect against the Step 5 dispatch claim.
    pub(crate) dispatch_invalidation_gate: Arc<Mutex<()>>,
    /// Serializes Agent Home & SIWA disk mutations across all open windows.
    pub(crate) agent_home_gate: Arc<Mutex<()>>,
    runtime_bridge: RuntimeBridge,
    platform_caps: PlatformCapabilities,
    pub(crate) owner_presence_auth: Arc<dyn OwnerPresenceAuth>,
    pub(crate) owner_principal_id: Uuid,
    pub(crate) device_id: String,
    pub(crate) aztec_runtime: Arc<Mutex<crate::domains::aztec::AztecRuntimeSlot>>,
    pub(crate) zama_runtime: Arc<Mutex<crate::domains::zama::ZamaRuntimeSlot>>,
}

fn init_memory_governor() -> MemoryGovernor {
    let governor = MemoryGovernor::default();
    let budget = cloak_core::detect_system_memory_gib()
        .filter(|&gib| gib > 0)
        .map_or(2 * 1024 * 1024 * 1024, |gib| {
            let total = gib.saturating_mul(1024 * 1024 * 1024);
            let usable = physical_usable_budget_bytes(total, None);
            if usable > 0 { usable } else { total / 2 }
        });
    governor.set_memory_budget(budget, 0, 0, 0);
    governor
}

fn default_platform_owner_presence_auth() -> Arc<dyn OwnerPresenceAuth> {
    #[cfg(target_os = "macos")]
    let auth = cloak_platform::macos::MacOsTouchIdAuth::default();
    #[cfg(target_os = "windows")]
    let auth = cloak_platform::windows::WindowsHelloAuth;
    #[cfg(target_os = "linux")]
    let auth = cloak_platform::linux::LinuxPolkitPamAuth;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let auth = {
        struct UnsupportedOwnerPresenceAuth;
        impl OwnerPresenceAuth for UnsupportedOwnerPresenceAuth {
            fn verify_presence(
                &self,
                _reason: &str,
                _auth_generation: u64,
            ) -> Result<cloak_platform::OwnerPresenceResult, cloak_platform::PlatformError>
            {
                Err(cloak_platform::PlatformError::Unsupported(
                    std::env::consts::OS,
                ))
            }
        }
        UnsupportedOwnerPresenceAuth
    };
    Arc::new(auth)
}

fn derive_owner_identity(dir: &Path) -> (Uuid, String) {
    use std::env::consts::{ARCH, OS};
    let digest = Sha256::digest(format!(
        "cloak-desktop-owner:v1:{OS}:{ARCH}:{}",
        dir.to_string_lossy()
    ));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    (
        Uuid::from_bytes(bytes),
        format!("cloak-desktop-{OS}-{ARCH}"),
    )
}

#[cfg(not(target_os = "macos"))]
impl DesktopService {
    pub fn mac_archive_available(&self) -> bool {
        false
    }

    pub fn restore_mac_archive(&self, _generation: u64, _dev: bool) -> Result<(), String> {
        Err("Restore earlier Mac data on the Mac where you saved it.".into())
    }
}

impl DesktopService {
    /// Opens the non-fixture production service backed by SQLite WAL in `dir` and an optional
    /// strictly read-only existing Cloak host directory (`readonly_host_dir`).
    ///
    /// Never seeds offline fixture proposals, never instantiates `FakeCustodyWorker`, and
    /// writes zero bytes to `readonly_host_dir`.
    pub fn open_production(
        dir: &Path,
        readonly_host_dir: Option<&Path>,
    ) -> Result<Self, ServiceError> {
        Self::open(dir, readonly_host_dir, false)
    }

    /// Opens the isolated fixture pilot service (only compiled with `test` or `fixture-pilot`).
    #[cfg(any(test, feature = "fixture-pilot"))]
    pub fn open_fixture_pilot(dir: &Path) -> Result<Self, ServiceError> {
        Self::open(dir, None, true)
    }

    #[cfg(not(any(test, feature = "fixture-pilot")))]
    pub fn open_fixture_pilot(_dir: &Path) -> Result<Self, ServiceError> {
        Err(ServiceError::FixtureDisabled)
    }

    fn open(
        dir: &Path,
        readonly_host_dir: Option<&Path>,
        fixture_mode: bool,
    ) -> Result<Self, ServiceError> {
        let db_path = dir.join("host_ledger.sqlite");
        let (
            (ledger, saved_meta, preferences),
            (runtime_bridge, governor, platform_caps, (owner_principal_id, device_id)),
            (readonly_host_snapshot, mac_archive_available),
        ) = std::thread::scope(|s| -> Result<_, ServiceError> {
            let sys_t = s.spawn(|| {
                (
                    RuntimeBridge::new(),
                    init_memory_governor(),
                    PlatformCapabilities::current(),
                    derive_owner_identity(dir),
                )
            });
            let ro_t = s.spawn(|| {
                #[cfg(target_os = "macos")]
                let arch = !fixture_mode && crate::mac_upgrade::has_archive(dir);
                #[cfg(not(target_os = "macos"))]
                let arch = false;
                // `attach_readonly_host_dir` populates the snapshot when `readonly_host_dir` is Some.
                (inspect_readonly_host_dir(None), arch)
            });
            let ledger = HostLedger::open(&db_path)?;
            let saved_meta = ledger.load_saved_meta()?;
            let preferences = ledger.load_preferences()?;
            let err = || ServiceError::Runtime("Startup initialization failed.".into());
            Ok((
                (ledger, saved_meta, preferences),
                sys_t.join().map_err(|_| err())?,
                ro_t.join().map_err(|_| err())?,
            ))
        })?;
        #[cfg(not(target_os = "macos"))]
        let _ = mac_archive_available;
        let runtime_bridge =
            runtime_bridge.map_err(|err| ServiceError::Runtime(err.to_string()))?;
        // An interrupted first launch can leave a database without any saved settings.
        let is_fresh = saved_meta.is_none();
        let mut meta = saved_meta.unwrap_or_default();
        if !fixture_mode && is_fresh {
            meta.security_profile = profile_to_wire(SecurityProfile::PrivateCloud).to_owned();
        }
        #[cfg(target_os = "macos")]
        let mac_profile_settings = if !fixture_mode
            && !meta.mac_settings_checked
            && readonly_host_dir.is_none_or(|host| host == dir)
        {
            let imported = crate::mac_upgrade::initialize(dir, &meta, is_fresh).map_err(|_| {
                ServiceError::Runtime(
                    "Couldn’t read your previous Mac privacy settings. Check access and reopen Cloak."
                        .into(),
                )
            })?;
            if let Some(imported) = &imported {
                let cfg = &imported.config;
                meta.security_profile =
                    profile_to_wire(cfg.firewall_snapshot.security_profile).to_owned();
                meta.apps_paused = cfg.door_paused;
                meta.offline_session_enforced = cfg.offline_session_enforced;
                if !is_fresh {
                    meta.policy_epoch = meta.policy_epoch.saturating_add(1);
                }
            }
            meta.mac_settings_checked = true;
            // Recovering old restrictions must not switch on earlier profile items.
            imported.filter(|_| is_fresh)
        } else {
            None
        };
        #[cfg(any(test, feature = "fixture-pilot"))]
        let worker = fixture_mode
            .then(|| FakeCustodyWorker::open(&dir.join("fake_custody_worker.sqlite")))
            .transpose()
            .map_err(|err| ServiceError::Worker(err.to_string()))?;
        let now_unix = Utc::now().timestamp();
        let private_unlock_monotonic = (!fixture_mode)
            .then_some(meta.private_unlocked_until_unix)
            .flatten()
            .and_then(|until| {
                let rem = until.saturating_sub(now_unix);
                if rem <= 0 {
                    meta.private_unlocked_until_unix = None;
                    return None;
                }
                let capped = rem.min(crate::domains::types::PRIVATE_UNLOCK_TTL_SECS);
                if capped != rem {
                    meta.private_unlocked_until_unix = Some(now_unix.saturating_add(capped));
                }
                Some(std::time::Instant::now() + std::time::Duration::from_secs(capped as u64))
            });
        if !fixture_mode && !is_fresh {
            meta.service_generation = meta.service_generation.saturating_add(1);
        }
        #[cfg(any(test, feature = "fixture-pilot"))]
        let preferences = match preferences {
            None if fixture_mode => {
                let seeded = fixture_preferences();
                ledger.save_preferences(&seeded)?;
                Some(seeded)
            }
            saved => saved,
        };
        let preferences = preferences.unwrap_or_default();
        #[cfg(target_os = "macos")]
        let preferences = {
            let mut doc = preferences;
            if !fixture_mode
                && readonly_host_dir.is_none_or(|host| host == dir)
                && crate::mac_upgrade::bring_over_profile(
                    dir,
                    &mut doc,
                    mac_profile_settings.as_ref(),
                )
            {
                ledger.save_preferences(&doc)?;
            }
            doc
        };
        // Record the first start only after the settings and profile are ready.
        if is_fresh || !fixture_mode {
            ledger.save_meta(&meta)?;
        }
        let workspace_agent = WorkspaceAgentState::new(
            dir.to_path_buf(),
            readonly_host_dir.map(Path::to_path_buf),
            fixture_mode,
        );
        #[cfg(any(test, feature = "fixture-pilot"))]
        let messages = if fixture_mode {
            Self::fixture_chat_messages()
        } else {
            Vec::new()
        };
        #[cfg(not(any(test, feature = "fixture-pilot")))]
        let messages = Vec::new();
        let inner = ServiceInner {
            ledger,
            #[cfg(any(test, feature = "fixture-pilot"))]
            worker,
            meta,
            private_unlock_monotonic,
            ledger_was_fresh: is_fresh,
            #[cfg(target_os = "macos")]
            mac_archive_available,
            fixture_mode,
            os_auth_in_progress: false,
            presence_lock_epoch: 0,
            boundless_verified: None,
            pending_presence_nonces: BTreeSet::new(),
            active_prover: None,
            governor,
            subscribers: Vec::new(),
            next_event_seq: 0,
            chat: ChatReplayState {
                messages,
                total_chunks_emitted: 0,
                streaming_active: fixture_mode,
            },
            chat_stream_cursor: 0,
            db_path,
            preferences,
            ephemeral_chat_notes: BTreeMap::new(),
            pending_share_plan: None,
            disposable_apps_home: dir.join(if fixture_mode {
                "disposable_apps_home"
            } else {
                "apps_home"
            }),
            cloak_onefold_data_dir: dir.join("cloak_onefold_data"),
            readonly_host_dir: readonly_host_dir.map(Path::to_path_buf),
            readonly_host_snapshot,
            pending_oauth_callbacks: BTreeMap::new(),
            monerium_prod_unlocked_fence: None,
            monerium_loopback_task: None,
            #[cfg(feature = "pack-private-crypto")]
            monerium_loopback_error: None,
            #[cfg(test)]
            monerium_loopback_override: None,
            workspace_agent,
            skycloak: SkycloakDomainState::default(),
            door_gateway: DoorGatewaySlot::new_unattached(),
            #[cfg(feature = "pack-private-crypto")]
            blackthorn_bridge: Arc::new(
                crate::domains::blackthorn::ManagedBlackthornBridge::new_for_dir(dir),
            ),
            #[cfg(feature = "pack-p2p-serving")]
            antseed: AntseedRuntimeSlot::new(dir.to_path_buf()),
            #[cfg(feature = "pack-peer-bridge")]
            peer_workers: cloak_pack_peer_bridge::workers::PeerWorkerManager::open(dir),
            boundless: Default::default(),
            local_ipc: None,
        };
        let svc = Self {
            inner: Arc::new(Mutex::new(inner)),
            dispatch_invalidation_gate: Arc::new(Mutex::new(())),
            agent_home_gate: Arc::new(Mutex::new(())),
            runtime_bridge,
            platform_caps,
            owner_presence_auth: default_platform_owner_presence_auth(),
            owner_principal_id,
            device_id,
            aztec_runtime: crate::domains::aztec::AztecRuntimeSlot::new(),
            zama_runtime: crate::domains::zama::ZamaRuntimeSlot::new(),
        };
        std::thread::scope(|s| {
            s.spawn(|| {
                use cloak_core::starfish_journal as sj;
                if !is_fresh && sj::default_starfish_journal_path(dir).exists() {
                    let _ = sj::reconcile_interrupted_operations(dir, Utc::now());
                }
                svc.reconcile_monerium_on_startup();
                svc.reconcile_zama_on_startup();
            });
            svc.init_door_gateway();
        });
        svc.reconcile_skycloak_on_startup();
        #[cfg(any(test, feature = "fixture-pilot"))]
        if !is_fresh {
            svc.reconcile_on_startup()?;
        } else if fixture_mode {
            svc.seed_pilot_fixtures()?;
        }
        if let Some(host_dir) = readonly_host_dir {
            let _ = svc.attach_readonly_host_dir(host_dir)?;
            svc.sync_door_gateway_from_meta();
        }
        let external_readonly = readonly_host_dir.is_some_and(|ro| {
            let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            ro != dir && canon(dir) != canon(ro)
        });
        if !fixture_mode && !external_readonly {
            svc.resume_payments_on_startup();
            svc.start_local_ipc(dir);
        }
        Ok(svc)
    }

    pub(crate) fn from_ipc_parts(
        inner: Arc<Mutex<ServiceInner>>,
        weak: &crate::ipc::WeakDesktopService,
    ) -> Self {
        Self {
            inner,
            dispatch_invalidation_gate: Arc::clone(&weak.dispatch_invalidation_gate),
            agent_home_gate: Arc::clone(&weak.agent_home_gate),
            runtime_bridge: weak.runtime_bridge.clone(),
            platform_caps: weak.platform_caps.clone(),
            owner_presence_auth: Arc::clone(&weak.owner_presence_auth),
            owner_principal_id: weak.owner_principal_id,
            device_id: weak.device_id.clone(),
            aztec_runtime: Arc::clone(&weak.aztec_runtime),
            zama_runtime: Arc::clone(&weak.zama_runtime),
        }
    }

    fn start_local_ipc(&self, data_dir: &Path) {
        let weak = crate::ipc::WeakDesktopService {
            inner: Arc::downgrade(&self.inner),
            dispatch_invalidation_gate: Arc::clone(&self.dispatch_invalidation_gate),
            agent_home_gate: Arc::clone(&self.agent_home_gate),
            runtime_bridge: self.runtime_bridge.clone(),
            platform_caps: self.platform_caps.clone(),
            owner_presence_auth: Arc::clone(&self.owner_presence_auth),
            owner_principal_id: self.owner_principal_id,
            device_id: self.device_id.clone(),
            aztec_runtime: Arc::clone(&self.aztec_runtime),
            zama_runtime: Arc::clone(&self.zama_runtime),
        };
        if let Ok(server) =
            crate::ipc::LocalIpcServer::start(data_dir, &self.runtime_bridge.handle(), weak)
        {
            self.inner.lock().expect("service lock").local_ipc = Some(server);
        }
    }

    /// Returns the active owner-only local IPC endpoint when running in production daemon mode.
    pub fn local_ipc_endpoint(&self) -> Option<String> {
        self.inner
            .lock()
            .expect("service lock")
            .local_ipc
            .as_ref()
            .map(|srv| srv.endpoint().to_owned())
    }

    /// Explicitly stops the local IPC listener and removes its socket/descriptor files.
    pub fn shutdown_local_ipc(&self) {
        self.teardown_peer_workers("Cloak service shut down.");
        let _ = self.inner.lock().expect("service lock").local_ipc.take();
    }

    /// Unconditionally stops every active governed CLI subagent without holding the service mutex.
    pub fn teardown_peer_workers(&self, reason: &str) {
        #[cfg(feature = "pack-peer-bridge")]
        {
            let mgr = Arc::clone(&self.inner.lock().expect("service lock").peer_workers);
            let _ = mgr.stop_all(reason);
        }
        #[cfg(not(feature = "pack-peer-bridge"))]
        {
            let _ = reason;
        }
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn fixture_chat_messages() -> Vec<ChatMessage> {
        let mut messages = Vec::with_capacity(64);
        for i in 0..48u64 {
            messages.push(ChatMessage {
                id: i * 2 + 1,
                role: "user".into(),
                content: format!(
                    "Fixture history turn #{}: summarize local policy boundary and check receipt #{}.",
                    i + 1,
                    1000 + i
                ),
                streaming: false,
            });
            messages.push(ChatMessage {
                id: i * 2 + 2,
                role: "assistant".into(),
                content: format!(
                    "Local reply #{}: Offline fixture mode active. All routing remains local with zero external calls.",
                    i + 1
                ),
                streaming: false,
            });
        }
        messages.push(ChatMessage {
            id: 200,
            role: "assistant".into(),
            content: "Live replay stream initialized. ".into(),
            streaming: true,
        });
        messages
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn seed_pilot_fixtures(&self) -> Result<(), ServiceError> {
        use wallet_clear_sign_core::fixtures;

        let p1 = fixtures::fixture_p1_rev7();
        let (p2, p2_op) = fixtures::fixture_p2_private_two_tx();
        let p3 = fixtures::fixture_p3_simulated_confirm();
        let p4 = fixtures::fixture_p4_safe_v141_batch();
        let positions = fixtures::fixture_initial_positions();

        let mut g = self.inner.lock().expect("service lock");
        g.ledger.save_positions(&positions)?;
        drop(g);

        let _ = self.admit_proposal("agent.pilot.fixture-1", "idem-p1-r7", p1, "req-p1")?;
        let _ = self.admit_proposal("owner.local.desktop", "idem-p2-r1", p2, "req-p2")?;
        let _ = self.admit_proposal("agent.pilot.fixture-2", "idem-p3-r1", p3, "req-p3")?;
        let _ = self.admit_proposal("agent.pilot.safe-1", "idem-p4-r1", p4, "req-p4")?;

        let mut g = self.inner.lock().expect("service lock");
        let now = Utc::now().to_rfc3339();
        let p2_attempt = AttemptRecord {
            attempt_id: p2_op
                .attempt_id
                .clone()
                .unwrap_or_else(|| "att-fixture-p2-001".into()),
            proposal_id: "p2".into(),
            revision: 1,
            attempt_index: 1,
            stage: "outcome_unknown".into(),
            worker_session_gen: g.meta.service_generation,
            worker_opaque_ref: Some("fixture-zcash-ref-p2".into()),
            expected_tx_refs: p2_op
                .transactions
                .iter()
                .map(|t| t.tx_ref.clone())
                .collect(),
            tx_observations: p2_op.transactions.clone(),
            reserved_principal: None,
            reserved_fee: None,
            actual_fee: None,
            held_positions: Vec::new(),
            chain_instance_gen: p2_op.chain_instance_generation.clone(),
            nonce_allocated: None,
            rpc_caller_disconnected: false,
            last_error: Some(UNCERTAIN_DISPATCH_MESSAGE.into()),
            created_at: now.clone(),
            updated_at: now,
        };
        g.ledger.upsert_attempt_and_positions(
            &p2_attempt,
            &[],
            Some("authorized"),
            "fixture_p2_seeded",
            "Seeded private two-transaction fixture p2.",
        )?;
        Ok(())
    }

    pub fn runtime_bridge(&self) -> &RuntimeBridge {
        &self.runtime_bridge
    }

    pub fn platform_capabilities(&self) -> PlatformCapabilities {
        self.platform_caps.clone()
    }

    pub fn is_fixture_mode(&self) -> bool {
        self.inner.lock().expect("service lock").fixture_mode
    }

    pub fn db_path(&self) -> PathBuf {
        self.inner.lock().expect("service lock").db_path.clone()
    }

    pub fn data_dir(&self) -> PathBuf {
        self.inner.lock().expect("service lock").data_dir()
    }

    pub fn subscribe(&self, capacity: usize) -> Arc<Mutex<EventSubscriber>> {
        self.subscribe_at(capacity, None)
    }

    /// Subscribes to service events (`WorkspaceUpdated { thread_id, event_seq }`, `SaveAck`, and
    /// durable ledger events) starting from an optional durable ledger cursor.
    pub fn subscribe_events(&self, cursor: Option<u64>) -> Arc<Mutex<EventSubscriber>> {
        self.subscribe_at(DEFAULT_EVENT_QUEUE_CAPACITY, cursor)
    }

    fn subscribe_at(&self, capacity: usize, cursor: Option<u64>) -> Arc<Mutex<EventSubscriber>> {
        let mut inner = self.inner.lock().expect("service lock");
        let live_cursor = inner.ledger.last_audit_seq().unwrap_or(0);
        let subscriber = EventSubscriber::new(capacity, cursor.unwrap_or(live_cursor));
        let subscriber = Arc::new(Mutex::new(subscriber));
        inner.subscribers.push(Arc::clone(&subscriber));
        subscriber
    }

    /// Lock-order-safe subscriber drain: releases `subscriber.lock()` on `ResyncNeeded`, then
    /// acquires `self.inner` -> `build_snapshot_locked` -> `subscriber.lock()` (same lock order
    /// as `broadcast_event`: zero AB-BA deadlock and zero snapshot-vs-push race). If snapshot
    /// building fails, `subscriber.overflowed` remains `true` for automatic retry.
    pub fn drain_subscriber(
        &self,
        subscriber: &Arc<Mutex<EventSubscriber>>,
    ) -> Result<Vec<ServiceEvent>, ServiceError> {
        let outcome = {
            let mut sub = subscriber.lock().expect("subscriber lock");
            sub.drain_events()
        };
        match outcome {
            DrainOutcome::Events(events) => Ok(events),
            DrainOutcome::ResyncNeeded { .. } => {
                let g = self.inner.lock().expect("service lock");
                let snap = build_snapshot_locked(&g)?;
                let seq = snap.cursor_seq;
                let sgen = snap.service_generation;
                let mut sub = lock_unpoisoned(subscriber);
                sub.apply_snapshot_resync(seq);
                drop(g);
                Ok(vec![ServiceEvent {
                    seq,
                    service_generation: sgen,
                    kind: ServiceEventKind::SnapshotResync {
                        snapshot: Box::new(snap),
                    },
                }])
            }
        }
    }

    pub fn notify_workspace_updated(&self, thread_id: Option<String>) {
        let mut g = self.inner.lock().expect("service lock");
        broadcast_workspace_update(&mut g, thread_id);
    }

    /// Attaches ONE event-driven, owner-only IPC activation receiver to `lock` (idempotent across
    /// windows; zero idle polling). Incoming activation signals immediately wake subscribers via
    /// `Weak<Mutex<ServiceInner>>` without keeping `RuntimeBridge` alive.
    pub fn attach_instance_lock(
        &self,
        lock: Arc<crate::host_readonly::SingleInstanceLock>,
    ) -> Result<(), crate::host_readonly::HostReadOnlyError> {
        let inner_weak = Arc::downgrade(&self.inner);
        let on_signal: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(arc) = inner_weak.upgrade()
                && let Ok(mut g) = arc.lock()
            {
                broadcast_workspace_update(&mut g, None);
            }
        });
        lock.start_ipc_listener(&self.runtime_bridge.handle(), on_signal)
    }

    pub fn snapshot(&self) -> Result<ServiceSnapshot, ServiceError> {
        let g = self.inner.lock().expect("service lock");
        build_snapshot_locked(&g)
    }
}

pub(crate) fn profile_to_wire(p: SecurityProfile) -> &'static str {
    p.as_str()
}

pub(crate) fn wire_to_profile(s: &str) -> SecurityProfile {
    SecurityProfile::ALL
        .into_iter()
        .find(|profile| profile.as_str() == s)
        .unwrap_or(SecurityProfile::LocalOnly)
}

pub(crate) fn build_policy_snapshot(meta: &ServiceMeta) -> Result<PolicySnapshot, ServiceError> {
    let dims = PolicyDimensions {
        security_profile: wire_to_profile(&meta.security_profile),
        apps_paused: meta.apps_paused,
        offline_session_enforced: meta.offline_session_enforced,
        tor_running: meta.tor_available,
        ..PolicyDimensions::default()
    };
    let posture_hash = sha256_prefixed_jcs(&dims)?;
    Ok(PolicySnapshot {
        policy_epoch: meta.policy_epoch,
        posture_hash,
        dimensions: dims,
        hard_blocked_scopes: CapabilityScope::HARD_BLOCKED.to_vec(),
        captured_at: Utc::now(),
    })
}

pub(crate) fn build_snapshot_locked(g: &ServiceInner) -> Result<ServiceSnapshot, ServiceError> {
    let proposals = g.ledger.list_proposals()?;
    let inbox = proposals
        .iter()
        .map(|p| project_for_inbox(&p.plan, &p.review_state, &p.updated_at))
        .collect();
    let positions = g.ledger.list_positions()?;
    let audit = g.ledger.list_audit_events()?;
    let cursor_seq = audit.last().map_or(0, |a| a.sequence);
    Ok(ServiceSnapshot {
        cursor_seq,
        service_generation: g.meta.service_generation,
        policy_epoch: g.meta.policy_epoch,
        accounting_revision: g.meta.accounting_revision,
        security_profile: wire_to_profile(&g.meta.security_profile),
        apps_paused: g.meta.apps_paused,
        offline_session_enforced: g.meta.offline_session_enforced,
        tor_available: g.meta.tor_available,
        locked: g.meta.locked,
        lock_reason: g.meta.lock_reason.clone(),
        private_unlocked: g.is_private_unlocked(),
        private_unlocked_until_unix: g.effective_private_unlocked_until_unix(),
        os_auth_in_progress: g.os_auth_in_progress,
        clipboard_has_owned_secret: g.meta.owned_clipboard_token.is_some(),
        inbox,
        positions,
        recent_audit: audit,
    })
}

pub(crate) fn broadcast_event(g: &mut ServiceInner, event: ServiceEvent) {
    if g.meta.locked
        && matches!(
            event.kind,
            ServiceEventKind::LifecycleChanged { locked: true, .. }
        )
    {
        g.cancel_locked_context_prompt();
    }
    g.subscribers.retain(|sub| Arc::strong_count(sub) > 1);
    for sub in &g.subscribers {
        if let Ok(mut s) = sub.lock() {
            s.push_event(event.clone());
        }
    }
}

fn event_at_current_cursor(inner: &ServiceInner, kind: ServiceEventKind) -> ServiceEvent {
    ServiceEvent {
        seq: inner.ledger.last_audit_seq().unwrap_or(0),
        service_generation: inner.meta.service_generation,
        kind,
    }
}

pub(crate) fn broadcast_workspace_update(g: &mut ServiceInner, thread_id: Option<String>) {
    let event_seq = g.next_event_seq.saturating_add(1);
    let kind = ServiceEventKind::WorkspaceUpdated {
        thread_id,
        event_seq,
    };
    let event = event_at_current_cursor(g, kind);
    g.next_event_seq = event_seq;
    broadcast_event(g, event);
}

pub(crate) fn broadcast_save_ack(g: &mut ServiceInner, ack: ThreadSaveAck) {
    let event = event_at_current_cursor(g, ServiceEventKind::SaveAck { ack });
    broadcast_event(g, event);
}

pub(crate) fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type ServiceSlotEntries<T> = Vec<(std::sync::Weak<Mutex<ServiceInner>>, T)>;

pub(crate) struct ServiceSlotMap<T>(std::sync::OnceLock<Mutex<ServiceSlotEntries<T>>>);

impl<T: Clone> ServiceSlotMap<T> {
    pub(crate) const fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }

    pub(crate) fn prune(&self) {
        if let Some(reg) = self.0.get() {
            lock_unpoisoned(reg).retain(|(weak, _)| weak.strong_count() > 0);
        }
    }

    pub(crate) fn get(&self, svc: &DesktopService) -> Option<T> {
        let target = Arc::downgrade(&svc.inner);
        lock_unpoisoned(self.0.get()?)
            .iter()
            .find(|(weak, _)| std::sync::Weak::ptr_eq(weak, &target))
            .map(|(_, s)| s.clone())
    }

    pub(crate) fn get_or_init(&self, svc: &DesktopService, init: impl FnOnce(&Path) -> T) -> T {
        let (target, data_dir) = (Arc::downgrade(&svc.inner), svc.data_dir());
        let mut g = lock_unpoisoned(self.0.get_or_init(|| Mutex::new(Vec::new())));
        g.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, slot)) = g
            .iter()
            .find(|(weak, _)| std::sync::Weak::ptr_eq(weak, &target))
        {
            return slot.clone();
        }
        let slot = init(&data_dir);
        g.push((target, slot.clone()));
        slot
    }
}

pub(crate) struct BoundedPathCache<V>(
    std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, V>>>,
);

impl<V: Clone> BoundedPathCache<V> {
    pub(crate) const fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }

    pub(crate) fn get(&self, key: &Path) -> Option<V> {
        lock_unpoisoned(self.0.get()?).get(key).cloned()
    }

    pub(crate) fn insert(&self, key: PathBuf, value: V) {
        let mut g = lock_unpoisoned(
            self.0
                .get_or_init(|| Mutex::new(std::collections::HashMap::new())),
        );
        if g.len() >= 16 && !g.contains_key(&key) {
            g.clear();
        }
        g.insert(key, value);
    }
}

pub(crate) struct AtomicFlagResetGuard<'a>(pub(crate) &'a std::sync::atomic::AtomicBool);

impl Drop for AtomicFlagResetGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}
