//! Local, owner-present wallet operations. No agent entry point or broadcast path.
//! A scan retains public bytes in memory. Root, notes, witnesses and proving state
//! are reconstructed only inside the service and dropped at each operation.
use super::DesktopService;
use cloak_core::starfish_live::{format_value_units, history};
use cloak_core::starfish_proposal::{ASSETS, StarfishProposal};
use cloak_core::starfish_view::WalletView;
use cloak_core::storage::{
    read_bounded_regular_file_if_present, reject_symlink_path, set_owner_only_file_permissions,
};
use cloak_starfish_native::{
    self as native,
    recovery::prepare_recovery,
    replay::WalletState,
    spend::{self, SpendRequest, SpendReview},
    vault::Vault,
};
use rand::{RngCore, rngs::OsRng};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const STALE: &str = "Wallet session changed. Unlock and scan again.";
const BAD_SCAN: &str = "Starfish history could not be verified. Refresh the wallet.";
const BAD_PATH: &str = "Choose a new file in a private folder.";
const BAD_SAVE: &str = "Could not save. Reconcile any reserved notes before retrying.";
type Scope = (u64, u64);
pub type Secret = Zeroizing<String>;

/// Only a live two-provider read in this service constructs a checkpoint.
pub struct Checkpoint {
    history: Vec<u8>,
    scope: Scope,
    fingerprint: String,
    pub frozen: bool,
}

enum Intent {
    Payment(SpendRequest, Box<SpendReview>),
    Exit {
        destination: String,
        evidence: Value,
        digest: [u8; 32],
    },
}

/// No serialization, no caller-supplied review string, no secret in the UI.
pub struct Review {
    checkpoint: Arc<Checkpoint>,
    intent: Intent,
    text: String,
}

impl Review {
    pub fn text(&self) -> &str {
        &self.text
    }
}

pub enum Action {
    Check,
    Create(Secret, Secret, PathBuf),
    Restore(Secret, PathBuf),
    Import(Secret),
    Receive,
    Scan(String),
    Quote(Arc<Checkpoint>, StarfishProposal, String, Option<PathBuf>),
    Approve(Arc<Review>, PathBuf),
}

pub enum Outcome {
    Configured(bool),
    Open(WalletView, Option<Arc<Checkpoint>>),
    Review(Arc<Review>),
    Status(String),
    Saved,
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    read_bounded_regular_file_if_present(path, limit, "Starfish")
        .map_err(|_| BAD_PATH)?
        .ok_or_else(|| "Choose a regular Starfish file.".into())
}

fn save(path: &Path, bytes: &[u8], check: &impl Fn() -> Result<(), String>) -> Result<(), String> {
    reject_symlink_path(path).map_err(|_| BAD_PATH)?;
    let dir = path.parent().ok_or(BAD_PATH)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| BAD_PATH)?;
    set_owner_only_file_permissions(tmp.path()).map_err(|_| BAD_SAVE)?;
    tmp.write_all(bytes).map_err(|_| BAD_SAVE)?;
    tmp.as_file().sync_all().map_err(|_| BAD_SAVE)?;
    check()?;
    tmp.persist_noclobber(path).map_err(|_| BAD_SAVE)?;
    Ok(())
}

fn address_card(root: &[u8; 32]) -> Result<WalletView, String> {
    let (address, fingerprint) = native::receive(root).map_err(|_| "Invalid Tacit V2 root.")?;
    Ok(WalletView {
        address,
        fingerprint,
        summary: "Scan for balances. Share only the full address.".into(),
    })
}

fn scan_view(wallet: &WalletState) -> Result<WalletView, String> {
    let snap = &wallet.snapshot;
    let mut summary = format!(
        "Starfish block {} · Ethereum block {}",
        snap.height, snap.ethereum_block
    );
    if snap.frozen {
        summary.push_str(&format!(" · Frozen · Checkpoint time {}", snap.timestamp));
    }
    for (asset, (shares, notes, estimate)) in ASSETS
        .into_iter()
        .zip(native::balances(wallet).map_err(|_| BAD_SCAN)?)
    {
        summary.push_str(&format!(
            "\n{asset} · {} shares · {notes} notes",
            format_value_units(shares)
        ));
        if let Some(value) = estimate {
            summary.push_str(&format!(
                " · ≈ {} {asset} before fees",
                format_value_units(value)
            ));
        }
    }
    Ok(WalletView {
        address: wallet.wallet.address().encode(),
        fingerprint: wallet.wallet.address().encode_short(),
        summary,
    })
}

fn replay(checkpoint: &Checkpoint, root: &[u8; 32], scope: Scope) -> Result<WalletState, String> {
    if checkpoint.scope != scope {
        return Err(STALE.into());
    }
    let state = native::scan(root, &checkpoint.history).map_err(|_| BAD_SCAN)?;
    if state.wallet.address().encode_short() != checkpoint.fingerprint {
        return Err(STALE.into());
    }
    Ok(state)
}

fn digest(value: &Value) -> Result<[u8; 32], String> {
    let bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|_| BAD_SCAN)?);
    Ok(Sha256::digest(&bytes).into())
}

fn recovery(
    session: &mut WalletState,
    destination: &str,
    evidence: &Value,
) -> Result<Value, String> {
    session.snapshot.recovery = Some(evidence.clone());
    prepare_recovery(session, destination).map_err(|e| e.to_string())
}

fn exit_review(
    mut session: WalletState,
    checkpoint: Arc<Checkpoint>,
    destination: String,
    path: &Path,
) -> Result<Outcome, String> {
    let evidence = serde_json::from_slice(&read_file(path, 8192)?)
        .map_err(|_| "Choose the recovery evidence for this checkpoint.")?;
    let result = recovery(&mut session, &destination, &evidence)?;
    let stage = result["stage"].as_str().ok_or(BAD_SCAN)?;
    let count = result["calls"].as_array().ok_or(BAD_SCAN)?.len();
    if count == 0 {
        let status = match stage {
            "waitForBind" => format!("Binding can begin at Unix time {}.", result["bindAt"]),
            "waitForExit" => format!("Exits can begin at Unix time {}.", result["exitAt"]),
            "bindExternally" => {
                "Binding reveals wallet keys. Verify and bind outside Cloak before continuing."
                    .into()
            }
            "noCredits" => "No outstanding credits in this checkpoint.".into(),
            _ => "No remaining notes at this checkpoint.".into(),
        };
        return Ok(Outcome::Status(status));
    }
    let summary = scan_view(&session)?.summary;
    let text = format!(
        "Emergency {stage} · Ethereum · {count} calls · {destination}\n{summary}\nWallet {}\n\
         Verify this destination independently. Exits disclose note details. Nothing will be submitted.",
        checkpoint.fingerprint
    );
    Ok(Outcome::Review(Arc::new(Review {
        checkpoint,
        intent: Intent::Exit {
            destination,
            evidence,
            digest: digest(&result)?,
        },
        text,
    })))
}

struct Lease<'a>(&'a DesktopService, u64);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.acknowledge_prover_quiescence(self.1);
    }
}

impl DesktopService {
    /// Called on a background thread. The owner prompt is separate from both
    /// the Private unlock and the permission to create an Inbox proposal.
    pub fn starfish_wallet(
        &self,
        action: Action,
        scope: Scope,
        current: impl Fn() -> bool,
    ) -> Result<Outcome, String> {
        let check = || {
            let g = self.wallet_lock();
            if !current()
                || (g.meta.service_generation, g.meta.policy_epoch) != scope
                || !g.is_private_unlocked()
                || g.meta.apps_paused
                || g.fixture_mode
                || g.has_external_readonly_host()
            {
                return Err(STALE.to_owned());
            }
            Ok(())
        };
        check()?;
        let dir = self.data_dir();
        if matches!(action, Action::Check) {
            return Ok(Outcome::Configured(Vault::open(&dir)?.exists()?));
        }
        let reason = match &action {
            Action::Create(..) => "Create a Starfish wallet and save its encrypted backup",
            Action::Restore(..) | Action::Import(_) => "Restore a Starfish wallet in this profile",
            Action::Scan(_) => "Scan public Starfish history for your private balances",
            Action::Quote(..) => "Check the Starfish proposal against your wallet",
            Action::Approve(..) => "Authorize the reviewed Starfish proof or recovery export",
            _ => "Show your Starfish receive address",
        };
        self.verify_wallet_owner(scope.0, reason)?;
        check()?;
        if let Action::Scan(id) = &action {
            let snap = self.snapshot().map_err(|_| STALE)?;
            let endpoint = self.probe_private_funds_tor_readiness().0;
            let tor = endpoint
                .as_deref()
                .map(cloak_pack_private_crypto::normalize_tor_endpoint);
            let (bytes, _) = self
                .runtime_bridge()
                .block_on(history::fetch(
                    snap.security_profile,
                    snap.offline_session_enforced,
                    tor,
                    id,
                ))
                .map_err(|e| e.message)?;
            check()?;
            let (root, _, _) = Vault::open(&dir)?.load()?;
            let session = native::scan(&root, &bytes).map_err(|_| BAD_SCAN)?;
            check()?;
            let view = scan_view(&session)?;
            let checkpoint = Checkpoint {
                history: bytes,
                fingerprint: view.fingerprint.clone(),
                scope,
                frozen: session.snapshot.frozen,
            };
            return Ok(Outcome::Open(view, Some(Arc::new(checkpoint))));
        }
        let vault = Vault::open(&dir)?;
        match action {
            Action::Check | Action::Scan(_) => Err(STALE.into()),
            Action::Create(pass, repeat, path) => {
                if vault.exists()? || *pass != *repeat {
                    return Err("Use a new profile and two matching passphrases.".into());
                }
                let mut root = Zeroizing::new([0; 32]);
                OsRng
                    .try_fill_bytes(&mut *root)
                    .map_err(|_| "Randomness unavailable.")?;
                let view = address_card(&root)?;
                let bytes = native::backup::seal(&root, &pass)?;
                save(&path, &bytes, &check)?;
                let saved = read_file(&path, 1024)?;
                if native::backup::open(&saved, &pass)? != root {
                    return Err("Could not verify the backup.".into());
                }
                check()?;
                vault.create(&root)?;
                Ok(Outcome::Open(view, None))
            }
            Action::Restore(pass, path) => {
                let root = native::backup::open(&read_file(&path, 1024)?, &pass)?;
                let view = address_card(&root)?;
                check()?;
                vault.create(&root)?;
                Ok(Outcome::Open(view, None))
            }
            Action::Import(text) => {
                let mut root = Zeroizing::new([0; 32]);
                hex::decode_to_slice(text.as_bytes(), &mut *root).map_err(
                    |_| "Enter exactly 64 hexadecimal characters for the Tacit V2 root.",
                )?;
                let view = address_card(&root)?;
                check()?;
                vault.create(&root)?;
                Ok(Outcome::Open(view, None))
            }
            Action::Receive => Ok(Outcome::Open(address_card(&vault.load()?.0)?, None)),
            Action::Quote(checkpoint, proposal, public_address, evidence) => {
                let (root, reservations, _) = vault.load()?;
                let session = replay(&checkpoint, &root, scope)?;
                check()?;
                if proposal.action == "emergencyExit" {
                    let path = evidence.as_deref().ok_or("Choose recovery evidence.")?;
                    return exit_review(session, checkpoint, public_address, path);
                }
                let request = SpendRequest {
                    refund: (proposal.action == "deposit").then_some(public_address),
                    action: proposal.action,
                    amount: proposal.amount.ok_or("Missing amount.")?,
                    asset: proposal.asset,
                    recipient: proposal.recipient,
                };
                let review =
                    spend::review(&session, &request, &reservations).map_err(|e| e.to_string())?;
                let text = review.confirmation();
                Ok(Outcome::Review(Arc::new(Review {
                    checkpoint,
                    text,
                    intent: Intent::Payment(request, Box::new(review)),
                })))
            }
            Action::Approve(review, path) => {
                if path.try_exists().map_err(|_| BAD_PATH)? {
                    return Err(BAD_PATH.into());
                }
                let lease = self
                    .acquire_prover_lease("starfish-spend", 1 << 30)
                    .map_err(|e| e.to_string())?;
                let _guard = Lease(self, lease.lease_id);
                let active = || {
                    check()?;
                    self.active_prover_lease()
                        .filter(|l| l.lease_id == lease.lease_id && !l.stop_pending)
                        .map(|_| ())
                        .ok_or_else(|| STALE.to_owned())
                };
                let (root, mut reservations, mut calls) = vault.load()?;
                let mut state = replay(&review.checkpoint, &root, scope)?;
                active()?;
                let output = match &review.intent {
                    Intent::Payment(request, approved) => {
                        spend::prove(&state, request, approved, &mut reservations, |next| {
                            active().map_err(anyhow::Error::msg)?;
                            vault
                                .update(&root, next, &calls)
                                .map_err(anyhow::Error::msg)
                        })
                        .map_err(|e| e.to_string())?
                    }
                    Intent::Exit {
                        destination,
                        evidence,
                        digest: expected,
                    } => {
                        let output = recovery(&mut state, destination, evidence)?;
                        if digest(&output)? != *expected {
                            return Err(STALE.into());
                        }
                        for call in output["calls"].as_array().ok_or(BAD_SCAN)? {
                            let hash = hex::encode(digest(call)?);
                            if calls.contains(&hash) {
                                return Err(
                                    "Already prepared. Reconcile your recovery first.".into()
                                );
                            }
                            calls.push(hash);
                        }
                        active()?;
                        vault.update(&root, &reservations, &calls)?;
                        output
                    }
                };
                let bytes = Zeroizing::new(serde_json::to_vec(&output).map_err(|_| BAD_SAVE)?);
                save(&path, &bytes, &active)?;
                Ok(Outcome::Saved)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_or_repeated_exports_never_replace_existing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proof");
        assert!(save(&path, b"interrupted", &|| Err(STALE.into())).is_err());
        assert!(!path.exists());
        save(&path, b"approved", &|| Ok(())).unwrap();
        assert!(save(&path, b"replacement", &|| Ok(())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    #[test]
    fn fixture_profiles_cannot_reveal_or_create_a_real_wallet() {
        let dir = tempfile::tempdir().unwrap();
        let service = DesktopService::open_fixture_pilot(dir.path()).unwrap();
        let scope = (0, 0);
        let action = Action::Import(Secret::new("07".repeat(32)));
        assert!(service.starfish_wallet(action, scope, || true).is_err());
        assert!(!dir.path().join("tacit/starfish-wallet.seal").exists());
    }
}
