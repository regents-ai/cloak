// Consolidated integration test harness (avoids redundant per-file binary linking).
// Serialize tests that mutate process-global `models.sync_policy` state.
pub(crate) static FFI_POLICY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[rustfmt::skip]
mod seal_gate;
#[rustfmt::skip]
mod starfish_gate;
#[rustfmt::skip]
mod zama_gate;
