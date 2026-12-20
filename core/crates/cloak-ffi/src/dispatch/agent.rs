//! Thin C-ABI JSON dispatcher for `cloak-agent-client` (`agent.*` ops) on macOS.
//!
//! Keeps all worker confinement, file grants, unified diff staging, ApprovalBindingV3
//! validation, atomic Apply, and cancellation in shared Rust (`cloak-agent-client`).
//! Live security policy is always observed directly from Rust `PolicyEpochStore`
//! (`dataDir` + full `PolicyDimensions`) so stale client posture hashes can never
//! bypass `ApprovalBindingV3` drift enforcement.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use chrono::Utc;
use cloak_agent_client::{
    AgentClientError, AgentService, AgentServiceConfig, DoorHttpTransport, HostModelTransport,
};
use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore, PolicySnapshot};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::ffi_runtime;
use crate::{FfiError, FfiResult, parse_params, val};

fn shared_agent_service() -> &'static Arc<AgentService> {
    static SVC: OnceLock<Arc<AgentService>> = OnceLock::new();
    SVC.get_or_init(|| Arc::new(AgentService::new(AgentServiceConfig::default())))
}

fn map_agent_err(err: AgentClientError) -> FfiError {
    FfiError::new(err.code(), err.to_string())
}

fn observe_live_policy(
    data_dir: &Path,
    dimensions: PolicyDimensions,
) -> Result<PolicySnapshot, FfiError> {
    if data_dir.as_os_str().is_empty() {
        return Err(FfiError::new(
            "missing_data_dir",
            "Live policy observation requires a valid Cloak support directory.",
        ));
    }
    PolicyEpochStore::open(data_dir)
        .observe(dimensions, Utc::now())
        .map_err(|e| FfiError::new(e.code(), e.to_string()))
}

pub(crate) fn dispatch_agent(op: &str, params: Value) -> FfiResult {
    let svc = shared_agent_service();
    match op {
        "agent.capabilities" => val(svc.capabilities()),
        "agent.observe" => val(svc.observe()),
        "agent.review" => val(svc.review()),
        "agent.choose_project" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                dir: PathBuf,
                pinned_model: String,
                #[serde(default)]
                model_label: String,
            }
            let p: P = parse_params(params)?;
            let snap = svc
                .choose_project(&p.dir, p.pinned_model, p.model_label)
                .map_err(map_agent_err)?;
            val(snap)
        }
        "agent.choose_sample" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                pinned_model: String,
                #[serde(default)]
                model_label: String,
            }
            let p: P = parse_params(params)?;
            let snap = svc
                .choose_sample_project(p.pinned_model, p.model_label)
                .map_err(map_agent_err)?;
            val(snap)
        }
        "agent.start_turn" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                prompt: String,
                door_base_url: String,
                door_token: String,
                #[serde(default)]
                route: cloak_agent_client::transport::ModelRoute,
                data_dir: PathBuf,
                dimensions: PolicyDimensions,
            }
            let p: P = parse_params(params)?;
            let initial_policy = observe_live_policy(&p.data_dir, p.dimensions)?;
            let transport: Arc<dyn HostModelTransport> = Arc::new(
                DoorHttpTransport::new(p.door_base_url, p.door_token)
                    .map_err(map_agent_err)?
                    .with_route(p.route),
            );
            let policy_dir = p.data_dir;
            let policy_fn: Arc<dyn Fn() -> PolicySnapshot + Send + Sync> = Arc::new(move || {
                PolicyEpochStore::open(&policy_dir)
                    .current(Utc::now())
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| initial_policy.clone())
            });
            let snap = ffi_runtime()
                .block_on(svc.start_turn(p.prompt, transport, policy_fn))
                .map_err(map_agent_err)?;
            val(snap)
        }
        "agent.stop" => {
            let snap = ffi_runtime().block_on(svc.stop()).map_err(map_agent_err)?;
            val(snap)
        }
        "agent.apply" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                operation_id: Uuid,
                data_dir: PathBuf,
                dimensions: PolicyDimensions,
            }
            let p: P = parse_params(params)?;
            let live_policy = observe_live_policy(&p.data_dir, p.dimensions)?;
            let outcome = svc
                .apply(p.operation_id, &live_policy)
                .map_err(map_agent_err)?;
            val(outcome)
        }
        "agent.discard" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                operation_id: Uuid,
            }
            let p: P = parse_params(params)?;
            let snap = svc.discard(p.operation_id).map_err(map_agent_err)?;
            val(snap)
        }
        "agent.clear" => {
            let snap = ffi_runtime().block_on(svc.clear());
            val(snap)
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported agent op: {op}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_agent_client::{
        FileReadLimits, OperationLedger, ProjectGrant, apply_staged_proposal, read_project_file,
        stage_patch_proposal,
    };
    use cloak_core::security_profile::SecurityProfile;
    use serde_json::json;

    #[test]
    fn observe_live_policy_detects_posture_drift_and_blocks_apply() {
        let support_dir = tempfile::tempdir().expect("support tempdir");
        let proj_dir = tempfile::tempdir().expect("project tempdir");
        let target_path = proj_dir.path().join("README.md");
        std::fs::write(&target_path, "Run the tests with npm test.\n").expect("write readme");

        let initial_dims = PolicyDimensions {
            security_profile: SecurityProfile::LocalOnly,
            offline_session_enforced: false,
            ..PolicyDimensions::default()
        };
        let staged_policy =
            observe_live_policy(support_dir.path(), initial_dims.clone()).expect("initial observe");
        assert_eq!(staged_policy.policy_epoch, 1);

        let grant = ProjectGrant::open(proj_dir.path(), 1).expect("open grant");
        let rec = read_project_file(&grant, 1, "README.md", 0, FileReadLimits::default(), || {
            Ok(())
        })
        .expect("read file");
        let diff = concat!(
            "--- a/README.md\n",
            "+++ b/README.md\n",
            "@@ -1 +1 @@\n",
            "-Run the tests with npm test.\n",
            "+Run the tests with pnpm test.\n",
        );
        let proposal = stage_patch_proposal(
            "sess_drift_test",
            &grant,
            &rec,
            &rec.base_sha256,
            diff,
            &staged_policy,
            "macos-local",
        )
        .expect("stage proposal");

        // Flip a live security dimension before Apply — fresh Rust PolicyEpochStore
        // observation must bump epoch + posture_hash and block Apply.
        let mut drifted_dims = initial_dims;
        drifted_dims.offline_session_enforced = true;
        let drifted_policy =
            observe_live_policy(support_dir.path(), drifted_dims).expect("drifted observe");
        assert!(drifted_policy.policy_epoch > staged_policy.policy_epoch);
        assert_ne!(drifted_policy.posture_hash, staged_policy.posture_hash);

        let ledger = OperationLedger::default();
        let err = apply_staged_proposal(&grant, 1, &proposal, &drifted_policy, &ledger, Utc::now())
            .expect_err("apply must reject drifted posture");
        assert_eq!(err.code(), "approval_rejected");
        assert_eq!(
            std::fs::read_to_string(&target_path).expect("read back"),
            "Run the tests with npm test.\n"
        );
    }

    #[test]
    fn dispatch_apply_rejects_missing_policy_dimensions() {
        let err = dispatch_agent(
            "agent.apply",
            json!({
                "operationId": Uuid::new_v4().to_string(),
            }),
        )
        .expect_err("apply without dataDir and dimensions must fail");
        assert_eq!(err.code, "invalid_argument");
    }
}
