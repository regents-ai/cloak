//! Exercise the Windows desktop app's boot and stop operations with fresh app data.
//! Usage: cargo run --example verify_hyperv_boot -- GUEST_DIRECTORY NEW_RECEIPT.json

use std::error::Error;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::{CloakConfig, SecurityProfile};
use regents_cloak_lib::CloakRuntime;
use serde_json::json;
use sha2::{Digest, Sha256};

fn sha256(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let images = args.next().ok_or("missing guest directory")?;
    let receipt = args.next().ok_or("missing receipt path")?;
    if args.next().is_some() {
        return Err("expected a guest directory and a new receipt path".into());
    }
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("this boot check requires x86-64 Windows with Hyper-V".into());
    }

    let temp = tempfile::tempdir()?;
    let data = temp.path().join("data");
    let guest = data.join("guest");
    let home = temp.path().join("home");
    fs::create_dir_all(&guest)?;
    fs::create_dir(&home)?;
    for name in ["Image", "initrd.gz"] {
        fs::copy(images.join(name), guest.join(name))?;
    }
    let kernel_hash = sha256(&guest.join("Image"))?;
    let initrd_hash = sha256(&guest.join("initrd.gz"))?;
    let mut config = CloakConfig::default();
    config.set_security_profile(SecurityProfile::AnonCloud);
    config.save(&data.join("config.json"))?;

    let runtime = CloakRuntime::open_in_dir(data, home);
    let start = Utc::now();
    let boot = runtime.start_zkapi_vm_internal()?;
    let stop = runtime.stop_zkapi_vm_internal();
    if boot.vm_state != "running" || !boot.vm_summary.contains("TURN") {
        return Err(format!("guest readiness was not confirmed: {}", boot.vm_summary).into());
    }
    if stop.vm_state != "stopped" {
        return Err(format!("guest did not stop: {}", stop.vm_summary).into());
    }
    if boot.zkapi_ready || boot.hyperv_preflight.payment_disk_found {
        return Err("disk-free boot unexpectedly reported payment capability".into());
    }
    let result = json!({
        "startedAt": start,
        "finishedAt": Utc::now(),
        "windowsVersion": boot.hyperv_preflight.os_version,
        "hostArchitecture": std::env::consts::ARCH,
        "kernelSha256": kernel_hash,
        "initrdSha256": initrd_hash,
        "bootSummary": boot.vm_summary,
        "finalState": stop.vm_state,
    });
    serde_json::to_writer_pretty(File::create_new(&receipt)?, &result)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
