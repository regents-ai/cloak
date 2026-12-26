//! Development-only, local comparison of synthetic long-context trials.
//! No model, account, benchmark receipts or submission endpoint is involved.
mod compare;
mod plan;
mod trial;

pub use compare::{ArmSummary, Comparison, PairSummary, Range};
pub use plan::plan;

use crate::jcs::{canonical_jcs_bytes, parse_strict_json_no_dups};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use trial::Trial;

const LINE_LIMIT: usize = 32 * 1024;
const REPORT_LIMIT: u64 = 16 * 1024 * 1024;
const ROW_LIMIT: usize = 8192;

#[derive(Debug, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub field: &'static str,
    pub row: usize,
}

impl Issue {
    fn new(code: &'static str, field: &'static str, row: usize) -> Self {
        Self { code, field, row }
    }

    fn io(_: std::io::Error) -> Self {
        Self::new("io_error", "file", 0)
    }
}

fn open(path: &Path, limit: u64) -> Result<File, Issue> {
    let invalid = Issue::new("unsafe_file", "file", 0);
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        if let Some(Component::Prefix(p)) = path.components().next()
            && !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        {
            return Err(invalid);
        }
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let regular = |md: &fs::Metadata| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
        md.is_file()
    };
    if !regular(&fs::symlink_metadata(path).map_err(Issue::io)?) {
        return Err(invalid);
    }
    let file = options.open(path).map_err(Issue::io)?;
    let md = file.metadata().map_err(Issue::io)?;
    if !regular(&md) {
        return Err(invalid);
    }
    if md.len() > limit {
        return Err(Issue::new("too_large", "file", 0));
    }
    Ok(file)
}

/// A second, explicitly selected file can corroborate a single machine campaign.
/// The digest binds observations, not authorship. No path is taken from either file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: String,
    group_id: String,
    profile: String,
    report_sha256: String,
    environment: Environment,
    completed_warmups: u32,
    budget_exceeded: bool,
    power_changed: bool,
    sustained_swap: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    cloak_commit: String,
    hkv_commit: String,
    host_os: String,
    arch: String,
    chip: String,
    memory_bytes: u64,
    os_version: String,
    model_revision: String,
    model_sha256: String,
    tokenizer_sha256: String,
    template_sha256: String,
    model_limit: u32,
    lock_sha256: String,
    python: String,
    mlx: String,
    mlx_lm: String,
    numpy: String,
    tokenizers: String,
    transformers: String,
    sampler: String,
    power: String,
    thermal: String,
    ram_budget_bytes: u64,
    disk_budget_bytes: u64,
}

fn corroborate(path: &Path, rows: &[Trial], report_hash: &[u8]) -> Result<Record, Issue> {
    let issue = || Issue::new("invalid_evidence", "evidence", 0);
    let mut data = Vec::new();
    open(path, LINE_LIMIT as u64)?
        .take(LINE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(Issue::io)?;
    if data.len() > LINE_LIMIT {
        return Err(issue());
    }
    let record: Record =
        serde_json::from_value(parse_strict_json_no_dups(&data).map_err(|_| issue())?)
            .map_err(|_| issue())?;
    let e = &record.environment;
    let env_hash = hex::encode(Sha256::digest(canonical_jcs_bytes(e).map_err(|_| issue())?));
    if record.schema != "cloak-hkv-run/1"
        || record.report_sha256 != hex::encode(report_hash)
        || plan::PLAN["profiles"].get(&record.profile).is_none()
        || e.hkv_commit != plan::PLAN["hkv_commit"]
        || e.host_os != "macos"
        || e.arch != "aarch64"
        || e.model_revision.len() != 40
        || !e.model_revision.bytes().all(|v| v.is_ascii_hexdigit())
        || e.lock_sha256.len() != 64
        || !e.lock_sha256.bytes().all(|v| v.is_ascii_hexdigit())
        || e.sampler != "proc_pid_rusage/1"
        || e.ram_budget_bytes == 0
        || e.disk_budget_bytes == 0
    {
        return Err(issue());
    }
    for (idx, r) in rows.iter().enumerate() {
        if r.source != "lab" || r.group_id != record.group_id {
            return Err(issue());
        }
        let Some(i) = &r.identity else { continue };
        if i.setup.environment_sha256 != env_hash
            || i.setup.host_os != e.host_os
            || i.setup.arch != e.arch
            || i.setup.chip != e.chip
            || i.setup.memory_bytes != e.memory_bytes
            || i.setup.os_version != e.os_version
            || i.setup.cloak_commit != e.cloak_commit
            || i.setup.model_sha256 != e.model_sha256
            || i.setup.tokenizer_sha256 != e.tokenizer_sha256
            || i.setup.template_sha256 != e.template_sha256
            || i.setup.model_limit != e.model_limit
            || i.setup.engine != "mlx_lm"
            || i.setup.engine_version != e.mlx_lm.split(".dev").next().unwrap_or_default()
            || i.setup.weight_format != "mlx4"
            || i.hkv_commit.as_deref() != r.hkv().then_some(e.hkv_commit.as_str())
        {
            return Err(Issue::new("invalid_evidence", "identity", idx + 1));
        }
    }
    Ok(record)
}

/// Bounded streaming reader shared by the CLI and the GPUI background task.
pub fn analyze(
    path: &Path,
    evidence: Option<&Path>,
    stop: &AtomicBool,
) -> Result<Comparison, Issue> {
    let mut reader = BufReader::new(open(path, REPORT_LIMIT)?);
    let mut rows: Vec<Trial> = Vec::new();
    let mut digest = Sha256::new();
    let mut line = Vec::with_capacity(LINE_LIMIT + 2);
    let mut total = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Issue::new("cancelled", "file", 0));
        }
        line.clear();
        let len = (&mut reader)
            .take((LINE_LIMIT + 2) as u64)
            .read_until(b'\n', &mut line)
            .map_err(Issue::io)?;
        if len == 0 {
            break;
        }
        total += len as u64;
        let row = rows.len() + 1;
        digest.update(&line);
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        if line.len() > LINE_LIMIT || total > REPORT_LIMIT || row > ROW_LIMIT {
            return Err(Issue::new("too_large", "report", row));
        }
        let trial = Trial::parse(&line, row)?;
        if rows
            .first()
            .is_some_and(|first| first.source != trial.source)
        {
            return Err(Issue::new("mixed_sources", "source", row));
        }
        rows.push(trial);
    }
    if rows.is_empty() {
        return Err(Issue::new("empty_report", "file", 0));
    }
    let record = evidence
        .map(|p| corroborate(p, &rows, &digest.finalize()))
        .transpose()?;
    compare::summarize(&rows, record.as_ref(), stop)
}
