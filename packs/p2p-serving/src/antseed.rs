//! Pack-level Antseed runtime re-exports (`cloak_core::antseed_runtime`) and Colony health
//! snapshot builder bridging `crate::colony::ColonyRuntimeSnapshot`.

use std::path::Path;

use crate::colony::ColonyRuntimeSnapshot;
use cloak_core::antseed_mcp::{
    AntseedCliDetection, AntseedOperationalHealthSnapshot, write_antseed_runtime_health,
};

pub use cloak_core::antseed_runtime::*;

pub struct AntseedRuntimeHealthArgs<'a> {
    pub cli: &'a AntseedCliDetection,
    pub os_name: &'a str,
    pub buyer_state: &'a str,
    pub seller_state: &'a str,
    pub gateway_state: &'a str,
    pub gateway_topup_enabled: bool,
    pub x402_pending_topup: bool,
    pub colony: &'a ColonyRuntimeSnapshot,
    pub downloaded_cloak_model_count: u32,
}

pub fn build_and_write_antseed_runtime_health(dir: &Path, args: AntseedRuntimeHealthArgs<'_>) {
    let yield_state = if args.colony.phase == "sharing" || args.seller_state == "on" {
        "active"
    } else if args.colony.phase == "paused" {
        "paused"
    } else {
        "inactive"
    };
    let health = AntseedOperationalHealthSnapshot {
        tool_installed: args.cli.cli_installed && args.cli.cli_meets_minimum,
        tool_version: args.cli.cli_version.clone(),
        native_colony_ready: args.os_name == "macos",
        buyer_state: args.buyer_state.to_owned(),
        seller_state: args.seller_state.to_owned(),
        gateway_state: args.gateway_state.to_owned(),
        gateway_topup_enabled: args.gateway_topup_enabled,
        x402_pending_topup: args.x402_pending_topup,
        colony_phase: args.colony.phase.clone(),
        peer_count: None,
        available_model_ids: Vec::new(),
        local_model_count: u32::from(args.downloaded_cloak_model_count > 0),
        downloaded_cloak_model_count: args.downloaded_cloak_model_count,
        colony_memory_lease_bytes: args.colony.memory_lease_bytes,
        host_on_battery: args.colony.host_on_battery,
        host_high_thermal: args.colony.host_high_thermal,
        colony_plan_ready: args.colony.plan_ready,
        external_colony_running: args.colony.external_colony_running,
        colony_free_limit_needed: args.colony.free_limit_needed,
        serving_yield_state: yield_state.into(),
        active_device_reservation: args.colony.memory_lease_id.is_some(),
        last_observed_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    let _ = write_antseed_runtime_health(dir, &health);
}
