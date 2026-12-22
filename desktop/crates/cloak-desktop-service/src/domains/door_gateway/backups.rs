//! Field-scoped Connected Apps routing preferences. Door owns the effective plan.
use super::{
    DesktopService, DoorGatewayRuntime, PolicyFieldPatch, SecurityProfile, lock_unpoison,
    persist_policy_fields, wire_to_profile,
};
use cloak_core::state::CloudBackupPlan;
use std::sync::atomic::Ordering;

type Backups = (bool, CloudBackupPlan);
const CHANGED: &str = "App backups changed. Review the current order.";

impl DesktopService {
    pub fn cloud_backup_plan(&self) -> Backups {
        let rt = self.lock_inner().door_gateway.get();
        rt.map(|r| r.door_state.cloud_backup_plan())
            .unwrap_or_default()
    }

    fn check_backup_edit(
        &self,
        rt: &DoorGatewayRuntime,
        generation: u64,
        epoch: u64,
        previous: &Backups,
    ) -> Result<(), String> {
        {
            let g = self.lock_inner();
            if rt.is_readonly_or_closed() || g.fixture_mode || g.has_external_readonly_host() {
                return Err("App backups are read-only here.".into());
            }
            if g.meta.locked
                || (g.meta.service_generation, g.meta.policy_epoch) != (generation, epoch)
            {
                return Err("Session changed. Review App backups again.".into());
            }
            if g.meta.offline_session_enforced
                || g.door_gateway.is_paranoid_enabled()
                || wire_to_profile(&g.meta.security_profile) != SecurityProfile::PrivateCloud
            {
                return Err("App backups require Cloud allowed.".into());
            }
        }
        let st = lock_unpoison(&rt.state);
        if st.suspended_by_lock
            || st.offline
            || st.security_profile != SecurityProfile::PrivateCloud
            || rt.paranoid_enabled_atomic.load(Ordering::Acquire)
            || &rt.door_state.cloud_backup_plan() != previous
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    pub fn save_cloud_backup_plan(
        &self,
        generation: u64,
        epoch: u64,
        previous: Backups,
        next: Backups,
    ) -> Result<(), String> {
        if !next.1.is_valid() {
            return Err("Use each provider once, with weights from 1 to 5.".into());
        }
        let rt = self
            .lock_inner()
            .door_gateway
            .get()
            .ok_or("Connected Apps unavailable.")?;
        let _privacy = lock_unpoison(&rt.paranoid_op_lock);
        let _policy = lock_unpoison(&rt.policy_io_lock);
        self.check_backup_edit(&rt, generation, epoch, &previous)?;
        let encode = |plan: &Backups| {
            serde_json::to_value(plan).map_err(|_| "Could not encode App backups.")
        };
        let prior = lock_unpoison(&rt.state)
            .policy
            .cloud_backups
            .as_ref()
            .map(encode)
            .transpose()?;
        let encoded = Some(encode(&next)?);
        let patch = |from, to| PolicyFieldPatch {
            cloud_backups: Some((from, to)),
            ..PolicyFieldPatch::default()
        };
        let saved = persist_policy_fields(&rt.data_dir, patch(prior.clone(), encoded.clone()))?;
        // The session may have changed during disk I/O. Publish only the revision
        // this window edited. Never overwrite another policy field on rollback.
        let result = {
            let _dispatch = lock_unpoison(&self.dispatch_invalidation_gate);
            self.check_backup_edit(&rt, generation, epoch, &previous)
                .and_then(|()| {
                    let mut st = lock_unpoison(&rt.state);
                    if !rt.door_state.set_cloud_backup_plan(&previous, next) {
                        return Err(CHANGED.to_owned());
                    }
                    st.policy.cloud_backups = saved.cloud_backups;
                    Ok(())
                })
        };
        if let Err(reason) = result {
            persist_policy_fields(&rt.data_dir, patch(encoded, prior)).map_err(
                |_| "App backups changed on disk. Check the saved order before restarting.",
            )?;
            return Err(reason);
        }
        drop(_policy);
        drop(_privacy);
        rt.notify_ui();
        Ok(())
    }
}
