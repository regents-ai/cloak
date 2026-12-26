//! Single-file, read-only lab import. Independent of benchmark storage, signing and networking.

pub use cloak_core::hkv_lab::{ArmSummary, Comparison as Report, Issue, Range};
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};

pub async fn read_report(path: PathBuf, cancel: Arc<AtomicBool>) -> Result<Report, Issue> {
    smol::unblock(move || cloak_core::hkv_lab::analyze(&path, None, &cancel)).await
}
