//! Tacit V2 Ziren stage 1 only. See z0r0z/tacit at 7bacc0a480fa,
//! contracts/starfish/{node/src/serve.rs,ziren-block/host/src/bin/prove_input.rs}.
//! No listener, keys, settlement calls, V1 device prover, or pool work.

use super::confined_worker::{ConfinedStdioChild, ConfinedWorkerSpec, spawn_confined_prover};
use super::{DesktopService, wire_to_profile};
use crate::service::BoundedPathCache;
use chrono::Utc;
use cloak_core::sidecar_integrity::{
    expected_sidecar_sha256, locate_bundled_manifest, verify_sidecar_against_manifest,
    verify_sidecar_before_spawn,
};
use cloak_core::starfish::{
    STARFISH_EXAMPLE_LANDER, STARFISH_MAINNET_LANDER, STARFISH_MAINNET_RELATION,
};
use cloak_core::starfish_journal::{
    StageStarfishOpRequest, StarfishOpExpectation, StarfishOpKind, consume_operation_for_execution,
    stage_operation,
};
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, open_regular_file_no_follow,
    read_bounded_regular_file_if_present, reject_symlink_path,
};
use cloak_core::trust_bundle::sha256_file_hex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

// contracts/starfish/programs/pins.json. The host executable has a separate
// platform-specific SHA-256 in Cloak's bundled manifest.
const PROGRAM_KEY: &str = "0x00f874bec98d06bcadc18db0b98f7f82fc618cab7302705a6b830fe8fc903b28";
const GUEST_SHA: &str = "cd3dcae9f47f90de19c5b32f79dcc369c0d8cbd98e51ed0120d743235f30204c";
const MAX_BINARY: u64 = 256 << 20;
const MAX_TASK: u64 = 16 << 20;
// Tacit's docs/REPRODUCE-BETA.md reports a ~53 GB stage-one peak on one spend.
const MEMORY_RESERVATION: u64 = 54 << 30;
const TIMEOUT: Duration = Duration::from_secs(3600);
const PUBLIC_BYTES: usize = 18 * 32;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProverAction {
    Check,
    Install,
    Start,
}

#[derive(Clone)]
pub enum ProverStatus {
    Unavailable,
    Installable,
    Ready(String),
}

fn io_error(e: io::Error) -> String {
    format!("Could not access the local prover files ({:?}).", e.kind())
}

fn checked_file(path: &Path, limit: u64) -> Result<(fs::File, fs::Metadata), String> {
    let (file, meta) = open_regular_file_no_follow(path, "Starfish file")
        .map_err(io_error)?
        .ok_or("File missing.")?;
    if meta.len() == 0 || meta.len() > limit {
        return Err("File is empty or too large.".into());
    }
    Ok((file, meta))
}

fn feed_meta(h: &mut Sha256, m: &fs::Metadata) -> Option<()> {
    let t = m
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    h.update(m.len().to_le_bytes());
    h.update(t.as_secs().to_le_bytes());
    h.update(t.subsec_nanos().to_le_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        h.update(m.dev().to_le_bytes());
        h.update(m.ino().to_le_bytes());
        h.update(m.ctime().to_le_bytes());
        h.update(m.ctime_nsec().to_le_bytes());
        h.update(m.mode().to_le_bytes());
    }
    Some(())
}

fn feed_path(h: &mut Sha256, path: &Path) -> Option<()> {
    reject_symlink_path(path).ok()?;
    let m = fs::symlink_metadata(path).ok()?;
    if !m.file_type().is_file() {
        return None;
    }
    h.update(path.as_os_str().as_encoded_bytes());
    h.update([0]);
    feed_meta(h, &m)
}

struct Host {
    path: PathBuf,
    manifest: PathBuf,
    digest: String,
}

impl Host {
    fn pinned(dir: &Path, manifest: PathBuf) -> Option<Self> {
        let path = dir.join(format!(
            "starfish-ziren-prover{}",
            std::env::consts::EXE_SUFFIX
        ));
        reject_symlink_path(&manifest).ok()?;
        let digest = expected_sidecar_sha256(&path, &manifest).ok()?;
        Some(Self {
            path,
            manifest,
            digest,
        })
    }

    fn stamp(&self, bin_meta: &fs::Metadata) -> Option<[u8; 32]> {
        let mut h = Sha256::new();
        h.update(b"starfish-prover-v1\0");
        feed_meta(&mut h, bin_meta)?;
        feed_path(&mut h, &self.manifest)?;
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|e| locate_bundled_manifest(Some(&e)));
        h.update([u8::from(bundled.is_some())]);
        if let Some(m) = bundled {
            feed_path(&mut h, &m)?;
        }
        h.update(self.digest.as_bytes());
        Some(h.finalize().into())
    }

    fn verify(&self, path: &Path) -> Result<(), String> {
        let (file, meta) = checked_file(path, MAX_BINARY)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o777 != 0o700 {
                return Err("Reinstall the prover to restore owner-only access.".into());
            }
        }
        drop(file);
        static CACHE: BoundedPathCache<[u8; 32]> = BoundedPathCache::new();
        let pre = self.stamp(&meta);
        if pre.is_some_and(|cur| CACHE.get(path) == Some(cur)) {
            return Ok(());
        }
        verify_sidecar_against_manifest(path, &self.manifest)
            .and_then(|()| verify_sidecar_before_spawn(path))
            .map_err(|_| "This file does not match the trusted Starfish prover.".to_owned())?;
        if sha256_file_hex(path).map_err(io_error)? != self.digest {
            return Err("The prover changed during verification.".into());
        }
        if let Some(cur) = pre
            && reject_symlink_path(path).is_ok()
            && let Ok(post) = fs::symlink_metadata(path)
            && post.file_type().is_file()
            && self.stamp(&post) == Some(cur)
        {
            CACHE.insert(path.to_path_buf(), cur);
        }
        Ok(())
    }

    fn install(
        &self,
        source: &Path,
        approve: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let (src, _) = checked_file(source, MAX_BINARY)?;
        let dir = self.path.parent().ok_or("Missing install folder.")?;
        reject_symlink_path(&self.path).map_err(io_error)?;
        make_owner_only_dir(dir).map_err(io_error)?;
        let stage = tempfile::tempdir_in(dir).map_err(io_error)?;
        let staged = stage
            .path()
            .join(self.path.file_name().ok_or("Missing filename.")?);
        let mut out = create_new_owner_only_file(&staged).map_err(io_error)?;
        if io::copy(&mut src.take(MAX_BINARY + 1), &mut out).map_err(io_error)? > MAX_BINARY {
            return Err("Prover file exceeds the install limit.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            out.set_permissions(fs::Permissions::from_mode(0o700))
                .map_err(io_error)?;
        }
        out.sync_all().map_err(io_error)?;
        drop(out);
        self.verify(&staged)?;
        approve()?;
        reject_symlink_path(&self.path).map_err(io_error)?;
        fs::rename(staged, &self.path).map_err(io_error)?;
        self.verify(&self.path)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Build<'a> {
    input: &'a str,
    public_values: &'a str,
}

struct Block {
    input: Vec<u8>,
    public: Vec<u8>,
}

impl Block {
    fn parse(raw: &[u8]) -> Result<Self, String> {
        let build: Build<'_> = serde_json::from_slice(raw)
            .map_err(|_| "Select a Starfish V2 node /build JSON file.")?;
        let decode = |s: &str| {
            hex::decode(s.strip_prefix("0x").ok_or("Expected 0x-prefixed bytes.")?)
                .map_err(|_| "Invalid block bytes.")
        };
        let input = decode(build.input)?;
        let public = decode(build.public_values)?;
        // BlockIn begins with State::to_bytes(). Bind the actual input, not
        // mutable chain metadata added to the node's JSON.
        const CHAIN: usize = 40 + 32 * 32 + 40 + 32 * 32;
        const STATE: usize = CHAIN + 32 + 8 + 32 + 16 * 4;
        if input.len() < STATE + 80 || public.len() != PUBLIC_BYTES {
            return Err("Incomplete Starfish block or public values.".into());
        }
        let known = [
            (1u64, STARFISH_MAINNET_LANDER),
            (31337, STARFISH_EXAMPLE_LANDER),
        ]
        .into_iter()
        .any(|(chain, lander)| {
            let binding = Sha256::new()
                .chain_update(b"tacit-v2-chain")
                .chain_update([0; 24])
                .chain_update(chain.to_be_bytes())
                .chain_update(hex::decode(&lander[2..]).expect("pinned lander"))
                .finalize();
            input[CHAIN..CHAIN + 32] == binding[..]
        });
        let prev = Sha256::new()
            .chain_update(b"tacit-v2-state")
            .chain_update(&input[..STATE])
            .finalize();
        if !known
            || public[..32] != prev[..]
            || hex::encode(&public[9 * 32..10 * 32]) != STARFISH_MAINNET_RELATION[2..]
        {
            return Err("Unexpected Starfish deployment, state or spend relation.".into());
        }
        Ok(Self { input, public })
    }

    fn intent(&self) -> String {
        let digest = Sha256::new()
            .chain_update(&self.public)
            .chain_update(&self.input)
            .finalize();
        format!("Ziren V2 compressed block {digest:x}")
    }

    fn args(&self, dir: &Path) -> Result<Vec<String>, String> {
        let dir = dir.to_str().ok_or("Choose a UTF-8 work folder.")?;
        Ok(vec![
            "prove".into(),
            Path::new(dir)
                .join("input.bin")
                .to_string_lossy()
                .into_owned(),
            dir.into(),
            "--expect".into(),
            format!("0x{}", hex::encode(&self.public)),
            "--vkey".into(),
            PROGRAM_KEY.into(),
        ])
    }

    fn check_output(&self, dir: &Path) -> Result<(), String> {
        checked_file(&dir.join("proof.bin"), 512 << 20)?;
        let guest = dir.join("program.elf");
        checked_file(&guest, MAX_BINARY)?;
        let values = read_bounded_regular_file_if_present(
            &dir.join("public_values.bin"),
            PUBLIC_BYTES as u64,
            "public values",
        )
        .map_err(io_error)?;
        if values.as_ref() != Some(&self.public)
            || sha256_file_hex(&guest).map_err(io_error)? != GUEST_SHA
        {
            return Err("The prover produced a different program or public values.".into());
        }
        Ok(())
    }
}

// Keep the exclusive lease until the worker has actually stopped.
struct Lease<'a>(&'a DesktopService, u64);

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.acknowledge_prover_quiescence(self.1);
    }
}

fn wait_for_proof(
    mut worker: ConfinedStdioChild,
    current: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let started = Instant::now();
    let mut backoff = Duration::from_millis(5);
    loop {
        current()?;
        if started.elapsed() >= TIMEOUT {
            return Err("The prover exceeded its one-hour limit.".into());
        }
        let done = match &mut worker {
            #[cfg(unix)]
            ConfinedStdioChild::Unix { child, _job, .. } => {
                child.try_wait().map_err(io_error)?.map(|status| {
                    if let Some(job) = _job {
                        job.disarm();
                    }
                    status.success()
                })
            }
            #[cfg(windows)]
            ConfinedStdioChild::Windows { child, .. } => child
                .try_wait()
                .map_err(|_| "Lost contact with the prover.")?
                .map(|code| code == 0),
        };
        match done {
            Some(true) => return Ok(()),
            Some(false) => return Err("Ziren could not prove and verify this block.".into()),
            None => {
                let remaining = TIMEOUT.saturating_sub(started.elapsed());
                std::thread::sleep(backoff.min(remaining));
                backoff = (backoff * 2).min(Duration::from_millis(100));
            }
        }
    }
}

impl DesktopService {
    pub fn starfish_prover_blocker(&self) -> Option<&'static str> {
        let g = self.wallet_lock();
        if g.active_prover.is_some() {
            return Some("Wait for the active prover to stop.");
        }
        let mem = g.governor.snapshot();
        let free = mem
            .memory_budget_bytes?
            .saturating_sub(mem.total_estimated_bytes);
        (free < MEMORY_RESERVATION).then_some("Ziren needs 54 GiB of available memory.")
    }

    /// Blocking owner action. The UI's weak progress handle also cancels on window teardown.
    pub fn starfish_prover(
        &self,
        action: ProverAction,
        source: Option<&Path>,
        scope: (u64, u64),
        progress: impl Fn(&'static str) -> bool,
    ) -> Result<ProverStatus, String> {
        let check = |phase: &'static str| {
            if !progress(phase) {
                return Err("Prover stopped.".to_owned());
            }
            let g = self.wallet_lock();
            if (g.meta.service_generation, g.meta.policy_epoch) != scope
                || !g.is_private_unlocked()
                || g.meta.apps_paused
            {
                return Err("Stopped. Check your Private Funds session.".to_owned());
            }
            Ok(())
        };
        check("Checking the installation…")?;
        let data = self.data_dir();
        let root = data.join("tacit").join("ziren");
        let host = locate_bundled_manifest(std::env::current_exe().ok().as_deref())
            .and_then(|manifest| Host::pinned(&root.join("bin"), manifest));
        let Some(host) = host else {
            return Ok(ProverStatus::Unavailable);
        };
        let ready = || ProverStatus::Ready(format!("Verified host · SHA-256 {}", host.digest));
        if action == ProverAction::Check {
            return Ok(if host.verify(&host.path).is_ok() {
                ready()
            } else {
                ProverStatus::Installable
            });
        }
        let source = source.ok_or("Choose a local file.")?;
        if action == ProverAction::Install {
            check("Verifying the selected file…")?;
            host.install(source, || {
                check("Waiting for owner approval…")?;
                self.verify_wallet_owner(scope.0, "Install the verified Starfish V2 Ziren prover")?;
                check("Installing the verified prover…")
            })?;
            return Ok(ready());
        }

        check("Reading the Starfish block…")?;
        if let Some(reason) = self.starfish_prover_blocker() {
            return Err(reason.into());
        }
        host.verify(&host.path)?;
        let raw = read_bounded_regular_file_if_present(source, MAX_TASK, "Starfish block")
            .map_err(io_error)?
            .ok_or("Select a Starfish block.")?;
        let block = Block::parse(&raw)?;
        let profile = {
            let g = self.wallet_lock();
            g.require_custody_network().map_err(|e| e.to_string())?;
            wire_to_profile(&g.meta.security_profile)
        };
        check("Waiting for owner approval…")?;
        self.verify_wallet_owner(
            scope.0,
            "Prove one Starfish V2 block locally without submitting it",
        )?;
        check("Preparing the Ziren prover…")?;
        let id = self
            .acquire_prover_lease("starfish-ziren", MEMORY_RESERVATION)
            .map_err(|e| e.to_string())?
            .lease_id;
        let _lease = Lease(self, id);
        let active = |phase| {
            check(phase)?;
            if self
                .active_prover_lease()
                .is_none_or(|l| l.lease_id != id || l.stop_pending)
            {
                return Err("Prover stopped by Cloak.".to_owned());
            }
            Ok(())
        };
        let proofs = root.join("proofs");
        reject_symlink_path(&proofs).map_err(io_error)?;
        make_owner_only_dir(&proofs).map_err(io_error)?;
        let work = tempfile::Builder::new()
            .prefix("block-")
            .tempdir_in(&proofs)
            .map_err(io_error)?;
        let dir = work.path().canonicalize().map_err(io_error)?;
        let input = dir.join("input.bin");
        create_new_owner_only_file(&input)
            .and_then(|mut f| f.write_all(&block.input))
            .map_err(io_error)?;
        let args = block.args(&dir)?;
        active("Checking the launch approval…")?;
        let kind = StarfishOpKind::ProverLocalLaunch;
        let request = StageStarfishOpRequest {
            kind,
            asset: "ETH".into(),
            amount_human: "0".into(),
            destination: String::new(),
            memo: block.intent(),
            security_profile: profile,
            offline_session_enforced: false,
            approving_principal_id: Some(self.owner_principal_id),
            approving_device_id: Some(self.device_id.clone()),
            max_cost_micro_usd: 0,
            binary_sha256: Some(host.digest.clone()),
        };
        let op = stage_operation(&data, &request, Utc::now()).map_err(|e| e.message)?;
        let expected = StarfishOpExpectation {
            kind,
            destination: Some("tacit-local-prover"),
            binary_sha256: Some(&host.digest),
        };
        consume_operation_for_execution(&data, &op.op_id, expected, profile, false, Utc::now())
            .map_err(|e| e.message)?;
        active("Starting the Ziren prover…")?;
        let child = spawn_confined_prover(&ConfinedWorkerSpec {
            label: "Starfish Ziren prover",
            pack_name: "starfish-ziren-prover",
            executable: &host.path,
            extra_verified_files: &[],
            args,
            writable_dir: Some(&dir),
            allow_macos_fork: false,
            linux_empty_scratch_name: None,
            win_max_processes: 1,
            win_max_memory_bytes: MEMORY_RESERVATION,
            win_allow_dynamic_code: false,
        })?;
        wait_for_proof(child, || active("Proving and verifying locally…"))?;
        active("Checking the proof files…")?;
        block.check_output(&dir)?;
        fs::remove_file(input).map_err(io_error)?;
        active("Saving the intermediate proof…")?;
        Ok(ProverStatus::Ready(format!(
            "Compressed proof saved in {}. Keep it private. Nothing was submitted.",
            work.keep().display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::trust_bundle::sha256_hex;

    // Header only. No fixture is ever handed to a prover.
    fn build(binding: &str) -> Vec<u8> {
        let mut input = vec![0; 2344];
        let mut public = vec![0; PUBLIC_BYTES];
        input[2128..2160].copy_from_slice(&hex::decode(binding).unwrap());
        let prev = Sha256::new()
            .chain_update(b"tacit-v2-state")
            .chain_update(&input[..2264])
            .finalize();
        public[..32].copy_from_slice(&prev);
        public[288..320].copy_from_slice(&hex::decode(&STARFISH_MAINNET_RELATION[2..]).unwrap());
        serde_json::to_vec(&serde_json::json!({
            "input": format!("0x{}", hex::encode(input)),
            "publicValues": format!("0x{}", hex::encode(public)),
            "height": 1
        }))
        .unwrap()
    }

    #[test]
    fn only_bound_v2_blocks_reach_the_pinned_ziren_command() {
        let beta = "ec72c2f36c934dda3f8600e00396b8e1c1f7a9f26bbc495a509c739d27b9d261";
        let example = "4fd1c845a267581e491c25976f6652cb1eb51e8a16e5c9aff56f3c70523e3c8d";
        let block = Block::parse(&build(beta)).unwrap();
        let other = Block::parse(&build(example)).unwrap();
        assert_ne!(block.intent(), other.intent());
        let dir = tempfile::tempdir().unwrap();
        let args = block.args(dir.path()).unwrap();
        assert_eq!(args.len(), 7);
        assert_eq!(args[0], "prove");
        assert_eq!(args[3], "--expect");
        assert_eq!(args[4], format!("0x{}", hex::encode(&block.public)));
        assert_eq!(args[5], "--vkey");
        assert_eq!(args[6], PROGRAM_KEY);
        assert!(block.check_output(dir.path()).is_err());
        assert!(Block::parse(&build(&"00".repeat(32))).is_err());
        assert!(Block::parse(br#"{"input":"0x01","publicValues":"0x"}"#).is_err());
        let mut bad: serde_json::Value = serde_json::from_slice(&build(beta)).unwrap();
        bad["publicValues"] = format!("0x{}", "00".repeat(PUBLIC_BYTES)).into();
        assert!(Block::parse(&serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn install_requires_its_own_pin_and_preserves_the_previous_file_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let manifest = dir.join("manifest.json");
        let source = dir.join("prove_input");
        let expected = b"non-executable host fixture";
        let digest = sha256_hex(expected);
        let pin = |name: &str| {
            let doc = serde_json::json!({"pins": [{"path": name, "sha256": digest}]});
            fs::write(&manifest, doc.to_string()).unwrap();
            Host::pinned(&dir.join("bin"), manifest.clone())
        };
        assert!(pin("tacit-prover").is_none());
        let host = pin("starfish-ziren-prover").unwrap();
        fs::write(&source, expected).unwrap();
        assert!(host.install(&source, || Err("cancel".into())).is_err());
        assert!(!host.path.exists());
        host.install(&source, || Ok(())).unwrap();
        fs::write(&source, b"incorrect").unwrap();
        assert!(
            host.install(&source, || panic!("unexpected approval"))
                .is_err()
        );
        assert_eq!(fs::read(&host.path).unwrap(), expected);
        fs::write(&host.path, b"changed after install").unwrap();
        assert!(host.verify(&host.path).is_err());
        #[cfg(unix)]
        {
            let link = dir.join("symbolic");
            std::os::unix::fs::symlink(&source, &link).unwrap();
            assert!(checked_file(&link, MAX_BINARY).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn supervised_worker_reports_exit_and_reaps_on_cancel() {
        use std::io::BufReader;
        use std::process::{Command, Stdio};
        let worker = |bin| {
            let mut child = Command::new(bin)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            ConfinedStdioChild::Unix {
                stdin: child.stdin.take().unwrap(),
                stdout: BufReader::new(child.stdout.take().unwrap()),
                child,
                _job: None,
            }
        };
        assert!(wait_for_proof(worker("/usr/bin/true"), || Ok(())).is_ok());
        assert!(wait_for_proof(worker("/usr/bin/false"), || Ok(())).is_err());
        let stopped = wait_for_proof(worker("/bin/cat"), || Err("cancelled".into()));
        assert_eq!(stopped.unwrap_err(), "cancelled");
    }
}
