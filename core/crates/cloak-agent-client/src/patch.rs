//! Strict single-file unified diff staging, ApprovalBindingV3 binding, and atomic Apply.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use cloak_core::agent_home::PolicySnapshot;
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use cloak_core::jcs::sha256_prefixed_jcs;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::AgentClientError;
use crate::files::{
    LineEnding, ProjectGrant, ReadFileRecord, resolve_project_relative_path, sha256_hex,
};

pub const AGENT_PATCH_APPLY_OP: &str = "agent_patch_apply";

/// One host-derived Current vs Proposed row computed strictly from verified file bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewChangeRow {
    pub line_number: usize,
    pub current_line: String,
    pub proposed_line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedProposal {
    pub operation_id: Uuid,
    pub session_id: String,
    pub file_ref: String,
    pub relative_path: String,
    pub file_name: String,
    pub base_sha256: String,
    pub patch_sha256: String,
    pub result_sha256: String,
    pub preview_diff: String,
    #[serde(default)]
    pub change_rows: Vec<ReviewChangeRow>,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub approval_binding: ApprovalBindingV3,
    pub created_at: DateTime<Utc>,
    #[serde(skip)]
    pub original_text: String,
    #[serde(skip)]
    pub result_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ApplyOutcome {
    Applied {
        operation_id: Uuid,
        relative_path: String,
        result_sha256: String,
        idempotent_replay: bool,
    },
    Unchanged {
        operation_id: Uuid,
        relative_path: String,
        reason: String,
    },
    NeedsInspection {
        operation_id: Uuid,
        relative_path: String,
        reason: String,
    },
}

/// In-memory per-session operation ledger and per-target write serializer.
#[derive(Default)]
pub struct OperationLedger {
    records: Mutex<HashMap<Uuid, ApplyOutcome>>,
    target_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl OperationLedger {
    pub fn get(&self, operation_id: Uuid) -> Option<ApplyOutcome> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&operation_id)
            .cloned()
    }

    pub fn record(&self, operation_id: Uuid, outcome: ApplyOutcome) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(operation_id, outcome);
    }

    pub fn target_lock(&self, path: &Path) -> Arc<Mutex<()>> {
        let mut map = self.target_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(path.to_path_buf())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub fn clear(&self) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.target_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[derive(Debug)]
struct Hunk {
    old_start: usize,
    lines: Vec<(char, String)>,
}

fn parse_hunk_header(line: &str) -> Result<(usize, usize, usize), AgentClientError> {
    let rest = line.strip_prefix("@@ -").ok_or_else(|| {
        AgentClientError::InvalidPatch("Malformed unified diff hunk header.".into())
    })?;
    let end = rest.find(" @@").ok_or_else(|| {
        AgentClientError::InvalidPatch("Unterminated unified diff hunk header.".into())
    })?;
    let ranges = &rest[..end];
    let (old_part, new_part) = ranges.split_once(" +").ok_or_else(|| {
        AgentClientError::InvalidPatch("Missing '+' range in hunk header.".into())
    })?;
    let parse_range = |part: &str| -> Result<(usize, usize), AgentClientError> {
        if let Some((start, count)) = part.split_once(',') {
            let s = start.parse::<usize>().map_err(|_| {
                AgentClientError::InvalidPatch("Invalid hunk start line number.".into())
            })?;
            let c = count
                .parse::<usize>()
                .map_err(|_| AgentClientError::InvalidPatch("Invalid hunk line count.".into()))?;
            Ok((s, c))
        } else {
            let s = part.parse::<usize>().map_err(|_| {
                AgentClientError::InvalidPatch("Invalid hunk start line number.".into())
            })?;
            Ok((s, 1))
        }
    };
    let (old_start, old_count) = parse_range(old_part)?;
    let (_, new_count) = parse_range(new_part)?;
    Ok((old_start, old_count, new_count))
}

fn clean_diff_header_path(raw: &str) -> &str {
    let token = raw.split('\t').next().unwrap_or(raw).trim();
    token
        .strip_prefix("a/")
        .or_else(|| token.strip_prefix("b/"))
        .unwrap_or(token)
}

fn parse_single_file_unified_diff(
    diff: &str,
    expected_rel_path: &str,
) -> Result<(Vec<Hunk>, Option<bool>), AgentClientError> {
    let normalized = diff.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    if lines.is_empty() {
        return Err(AgentClientError::InvalidPatch("Patch is empty.".into()));
    }

    let mut idx = 0usize;
    let mut old_headers = 0usize;
    let mut new_headers = 0usize;
    let mut hunks = Vec::new();
    let mut trailing_newline_override: Option<bool> = None;

    while idx < lines.len() {
        let line = lines[idx];
        if line.starts_with("diff --git ") {
            if !hunks.is_empty() {
                return Err(AgentClientError::InvalidPatch(
                    "Multiple-file diffs are not supported in v1.".into(),
                ));
            }
            idx += 1;
            continue;
        }
        if line.starts_with("GIT binary patch")
            || line.starts_with("Binary files ")
            || line.starts_with("rename from ")
            || line.starts_with("rename to ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
        {
            return Err(AgentClientError::InvalidPatch(
                "Only edits to one existing text file are supported.".into(),
            ));
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            old_headers += 1;
            if old_headers > 1 {
                return Err(AgentClientError::InvalidPatch(
                    "Multiple-file diffs are not supported in v1.".into(),
                ));
            }
            let cleaned = clean_diff_header_path(rest);
            if cleaned == "/dev/null" {
                return Err(AgentClientError::InvalidPatch(
                    "Creating new files is not supported in v1.".into(),
                ));
            }
            if cleaned != expected_rel_path {
                return Err(AgentClientError::InvalidPatch(format!(
                    "Patch header '{cleaned}' does not match target '{expected_rel_path}'."
                )));
            }
            idx += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            new_headers += 1;
            if new_headers > 1 {
                return Err(AgentClientError::InvalidPatch(
                    "Multiple-file diffs are not supported in v1.".into(),
                ));
            }
            let cleaned = clean_diff_header_path(rest);
            if cleaned == "/dev/null" {
                return Err(AgentClientError::InvalidPatch(
                    "Deleting files is not supported in v1.".into(),
                ));
            }
            if cleaned != expected_rel_path {
                return Err(AgentClientError::InvalidPatch(format!(
                    "Patch header '{cleaned}' does not match target '{expected_rel_path}'."
                )));
            }
            idx += 1;
            continue;
        }
        if line.starts_with("@@ ") {
            let (old_start, old_count, new_count) = parse_hunk_header(line)?;
            idx += 1;
            let mut hunk_lines = Vec::new();
            let mut seen_old = 0usize;
            let mut seen_new = 0usize;
            let mut last_tag = ' ';
            while idx < lines.len() {
                let l = lines[idx];
                if l.starts_with("@@ ") || l.starts_with("diff --git ") || l.starts_with("--- ") {
                    break;
                }
                if l == "\\ No newline at end of file" {
                    if last_tag == '+' || last_tag == ' ' {
                        trailing_newline_override = Some(false);
                    } else if last_tag == '-' {
                        trailing_newline_override = Some(true);
                    }
                    idx += 1;
                    continue;
                }
                let mut chars = l.chars();
                let Some(tag) = chars.next() else {
                    return Err(AgentClientError::InvalidPatch(
                        "Empty unprefixed line inside hunk.".into(),
                    ));
                };
                if !matches!(tag, ' ' | '-' | '+') {
                    return Err(AgentClientError::InvalidPatch(format!(
                        "Unexpected hunk line prefix '{tag}'."
                    )));
                }
                if tag == ' ' || tag == '-' {
                    seen_old += 1;
                }
                if tag == ' ' || tag == '+' {
                    seen_new += 1;
                }
                last_tag = tag;
                hunk_lines.push((tag, chars.as_str().to_owned()));
                idx += 1;
            }
            if seen_old != old_count || seen_new != new_count {
                return Err(AgentClientError::InvalidPatch(
                    "Hunk line counts do not match hunk header.".into(),
                ));
            }
            hunks.push(Hunk {
                old_start,
                lines: hunk_lines,
            });
            continue;
        }
        idx += 1;
    }

    if hunks.is_empty() {
        return Err(AgentClientError::InvalidPatch(
            "Patch contains no hunks.".into(),
        ));
    }
    Ok((hunks, trailing_newline_override))
}

fn split_logical_lines(text: &str) -> (Vec<String>, bool) {
    let normalized = text.replace("\r\n", "\n");
    let had_trailing_nl = normalized.ends_with('\n');
    let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if body.is_empty() && !had_trailing_nl {
        return (Vec::new(), false);
    }
    let lines = body.split('\n').map(str::to_owned).collect();
    (lines, had_trailing_nl)
}

fn compute_change_rows(old_lines: &[String], new_lines: &[String]) -> Vec<ReviewChangeRow> {
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_mid = &old_lines[prefix..old_lines.len().saturating_sub(suffix)];
    let new_mid = &new_lines[prefix..new_lines.len().saturating_sub(suffix)];
    let count = old_mid.len().max(new_mid.len()).min(64);
    (0..count)
        .map(|i| ReviewChangeRow {
            line_number: prefix + i + 1,
            current_line: old_mid.get(i).cloned().unwrap_or_default(),
            proposed_line: new_mid.get(i).cloned().unwrap_or_default(),
        })
        .collect()
}

fn build_canonical_preview(
    rel_path: &str,
    old_lines: &[String],
    new_lines: &[String],
    old_nl: bool,
    new_nl: bool,
) -> (String, usize, usize) {
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let ctx_before = prefix.saturating_sub(3);
    let old_end = old_lines.len().saturating_sub(suffix);
    let new_end = new_lines.len().saturating_sub(suffix);
    let ctx_after_end_old = (old_end + 3).min(old_lines.len());
    let ctx_after_end_new = (new_end + 3).min(new_lines.len());

    let old_start = ctx_before + 1;
    let old_count = ctx_after_end_old.saturating_sub(ctx_before);
    let new_start = ctx_before + 1;
    let new_count = ctx_after_end_new.saturating_sub(ctx_before);

    let mut out = format!(
        "--- a/{rel_path}\n+++ b/{rel_path}\n@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
    );
    for line in &old_lines[ctx_before..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    let removed = old_end.saturating_sub(prefix);
    for line in &old_lines[prefix..old_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    if !old_nl && old_end == old_lines.len() && removed > 0 {
        out.push_str("\\ No newline at end of file\n");
    }
    let added = new_end.saturating_sub(prefix);
    for line in &new_lines[prefix..new_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    if !new_nl && new_end == new_lines.len() && added > 0 {
        out.push_str("\\ No newline at end of file\n");
    }
    for line in &old_lines[old_end..ctx_after_end_old] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    (out, added, removed)
}

/// Computes the exact artifact digest bound into `ApprovalBindingV3` for `agent_patch_apply`.
pub fn agent_patch_artifact_digest(
    session_id: &str,
    operation_id: Uuid,
    relative_path: &str,
    base_sha256: &str,
    patch_sha256: &str,
    result_sha256: &str,
) -> Result<String, AgentClientError> {
    let payload = json!({
        "sessionId": session_id,
        "operationId": operation_id.to_string(),
        "relativePath": relative_path,
        "baseSha256": base_sha256,
        "patchSha256": patch_sha256,
        "resultSha256": result_sha256,
    });
    sha256_prefixed_jcs(&payload).map_err(|e| {
        AgentClientError::InvalidPatch(format!("Failed hashing approval binding: {e}"))
    })
}

/// Validates a `propose_patch` call against the previously issued `ReadFileRecord` and
/// stages an exact, unapplied proposal bound to `ApprovalBindingV3`.
pub fn stage_patch_proposal(
    session_id: &str,
    grant: &ProjectGrant,
    read_record: &ReadFileRecord,
    provided_base_sha256: &str,
    unified_diff: &str,
    live_policy: &PolicySnapshot,
    device_id: &str,
) -> Result<StagedProposal, AgentClientError> {
    if provided_base_sha256.trim().to_ascii_lowercase() != read_record.base_sha256 {
        return Err(AgentClientError::InvalidPatch(
            "Provided base_sha256 does not match the last verified file read.".into(),
        ));
    }
    let (hunks, nl_override) =
        parse_single_file_unified_diff(unified_diff, &read_record.relative_path)?;
    let (old_lines, old_had_nl) = split_logical_lines(&read_record.content);

    let mut result_lines = Vec::with_capacity(old_lines.len() + 16);
    let mut cursor = 0usize;
    for hunk in &hunks {
        let target_idx = hunk.old_start.saturating_sub(1);
        if target_idx < cursor || target_idx > old_lines.len() {
            return Err(AgentClientError::InvalidPatch(
                "Hunk offset is out of range or overlaps a prior hunk.".into(),
            ));
        }
        result_lines.extend_from_slice(&old_lines[cursor..target_idx]);
        cursor = target_idx;

        for (tag, text) in &hunk.lines {
            match tag {
                ' ' => {
                    let Some(actual) = old_lines.get(cursor) else {
                        return Err(AgentClientError::InvalidPatch(
                            "Context line extends past end of file.".into(),
                        ));
                    };
                    if actual != text {
                        return Err(AgentClientError::InvalidPatch(
                            "Context line does not match exact file content.".into(),
                        ));
                    }
                    result_lines.push(actual.clone());
                    cursor += 1;
                }
                '-' => {
                    let Some(actual) = old_lines.get(cursor) else {
                        return Err(AgentClientError::InvalidPatch(
                            "Removed line extends past end of file.".into(),
                        ));
                    };
                    if actual != text {
                        return Err(AgentClientError::InvalidPatch(
                            "Removed line does not match exact file content.".into(),
                        ));
                    }
                    cursor += 1;
                }
                '+' => {
                    result_lines.push(text.clone());
                }
                _ => unreachable!(),
            }
        }
    }
    result_lines.extend_from_slice(&old_lines[cursor..]);

    let new_had_nl = nl_override.unwrap_or(old_had_nl);
    let sep = match read_record.line_ending {
        LineEnding::Lf => "\n",
        LineEnding::Crlf => "\r\n",
    };
    let mut rendered = result_lines.join(sep);
    if new_had_nl && !result_lines.is_empty() {
        rendered.push_str(sep);
    }
    let result_bytes = rendered.into_bytes();
    let result_sha256 = sha256_hex(&result_bytes);
    if result_sha256 == read_record.base_sha256 {
        return Err(AgentClientError::InvalidPatch(
            "Proposed patch makes no changes to the file.".into(),
        ));
    }

    let (preview_diff, added_lines, removed_lines) = build_canonical_preview(
        &read_record.relative_path,
        &old_lines,
        &result_lines,
        old_had_nl,
        new_had_nl,
    );
    let change_rows = compute_change_rows(&old_lines, &result_lines);
    let file_name = Path::new(&read_record.relative_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&read_record.relative_path)
        .to_owned();
    let patch_sha256 = sha256_hex(preview_diff.as_bytes());
    let operation_id = Uuid::new_v4();
    let now = Utc::now();
    let artifact_digest = agent_patch_artifact_digest(
        session_id,
        operation_id,
        &read_record.relative_path,
        &read_record.base_sha256,
        &patch_sha256,
        &result_sha256,
    )?;
    let destination = format!(
        "project:{}:{}",
        grant.root_fingerprint, read_record.relative_path
    );
    let binding = ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: operation_id,
        operation_kind: AGENT_PATCH_APPLY_OP.into(),
        stage: ApprovalStage::Execute,
        destination,
        artifact_or_args_sha256: artifact_digest,
        max_cost_micro_usd: 0,
        currency: "USD".into(),
        expires_at_rfc3339: (now + Duration::minutes(15)).to_rfc3339(),
        policy_epoch: live_policy.policy_epoch,
        posture_hash: live_policy.posture_hash.clone(),
        challenge_nonce: format!("agent-{}", Uuid::new_v4().simple()),
        approving_principal_id: Uuid::nil(),
        approving_device_id: device_id.to_owned(),
    };

    Ok(StagedProposal {
        operation_id,
        session_id: session_id.to_owned(),
        file_ref: read_record.file_ref.clone(),
        relative_path: read_record.relative_path.clone(),
        file_name,
        base_sha256: read_record.base_sha256.clone(),
        patch_sha256,
        result_sha256,
        preview_diff,
        change_rows,
        added_lines,
        removed_lines,
        approval_binding: binding,
        created_at: now,
        original_text: read_record.content.clone(),
        result_bytes,
    })
}

/// Applies an explicitly approved `StagedProposal` atomically after execution-time
/// revalidation of `ApprovalBindingV3`, grant generation, target identity, and base SHA-256.
pub fn apply_staged_proposal(
    grant: &ProjectGrant,
    expected_generation: u64,
    proposal: &StagedProposal,
    live_policy: &PolicySnapshot,
    ledger: &OperationLedger,
    now: DateTime<Utc>,
) -> Result<ApplyOutcome, AgentClientError> {
    // 1. Idempotent replay check in memory (zero additional disk writes).
    if let Some(existing) = ledger.get(proposal.operation_id) {
        return Ok(match existing {
            ApplyOutcome::Applied {
                operation_id,
                relative_path,
                result_sha256,
                ..
            } => ApplyOutcome::Applied {
                operation_id,
                relative_path,
                result_sha256,
                idempotent_replay: true,
            },
            other => other,
        });
    }

    // 2. Revalidate project grant and ApprovalBindingV3 against live policy.
    grant.ensure_valid(expected_generation)?;
    let expected_destination = format!(
        "project:{}:{}",
        grant.root_fingerprint, proposal.relative_path
    );
    let live_digest = agent_patch_artifact_digest(
        &proposal.session_id,
        proposal.operation_id,
        &proposal.relative_path,
        &proposal.base_sha256,
        &proposal.patch_sha256,
        &proposal.result_sha256,
    )?;
    let reval = ExecutionRevalidationInput {
        live_policy,
        expected_operation_kind: AGENT_PATCH_APPLY_OP,
        expected_stage: ApprovalStage::Execute,
        expected_destination: &expected_destination,
        live_artifact_or_args_sha256: &live_digest,
        actual_cost_micro_usd: 0,
        expected_currency: "USD",
        now,
    };
    verify_approval_binding_for_execution(&proposal.approval_binding, &reval).map_err(|e| {
        AgentClientError::ApprovalRejected {
            code: e.code().to_owned(),
            message: e.to_string(),
        }
    })?;

    // 3. Safely re-open and serialize per-target replacement.
    let (normalized_rel, target) = resolve_project_relative_path(grant, &proposal.relative_path)?;
    if normalized_rel != proposal.relative_path {
        return Err(AgentClientError::FileAccessDenied {
            path: proposal.relative_path.clone(),
            reason: "Target path identity changed.".into(),
        });
    }
    let lock = ledger.target_lock(&target);
    let _write_guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    // Double-check ledger under the per-target lock for concurrent duplicate Apply clicks.
    if let Some(existing) = ledger.get(proposal.operation_id) {
        return Ok(match existing {
            ApplyOutcome::Applied {
                operation_id,
                relative_path,
                result_sha256,
                ..
            } => ApplyOutcome::Applied {
                operation_id,
                relative_path,
                result_sha256,
                idempotent_replay: true,
            },
            other => other,
        });
    }

    let (orig_meta, live_bytes) = crate::files::read_regular_file_bounded(
        &target,
        &proposal.relative_path,
        agent_protocol::DEFAULT_MAX_FILE_BYTES,
    )?;
    if sha256_hex(&live_bytes) != proposal.base_sha256 {
        return Err(AgentClientError::StaleFile {
            path: proposal.relative_path.clone(),
        });
    }

    // 4. Create same-directory temp file ONLY now (after explicit approval & live hash match).
    let parent = target
        .parent()
        .ok_or_else(|| AgentClientError::Io("Target file has no parent directory.".into()))?;
    let tmp_path = parent.join(format!(".cloak-apply-{}.tmp", Uuid::new_v4().simple()));
    let write_res = (|| -> std::io::Result<()> {
        let mut tmp = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        let _ = tmp.set_permissions(orig_meta.permissions());
        tmp.write_all(&proposal.result_bytes)?;
        tmp.sync_all()?;
        drop(tmp);
        replace_file_atomic(&tmp_path, &target)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        let outcome = reconcile_target_bytes(&target, proposal, &err.to_string());
        ledger.record(proposal.operation_id, outcome.clone());
        return Ok(outcome);
    }

    // 5. Verify final bytes on disk match expected result SHA-256.
    let outcome = reconcile_target_bytes(&target, proposal, "post-write verification mismatch");
    ledger.record(proposal.operation_id, outcome.clone());
    Ok(outcome)
}

fn replace_file_atomic(tmp_path: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::rename(tmp_path, target)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let to_wide = |p: &Path| -> Vec<u16> {
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let src = to_wide(tmp_path);
        let dst = to_wide(target);
        let ok = unsafe {
            MoveFileExW(
                src.as_ptr(),
                dst.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

/// Reconciles actual file bytes against `base_sha256` and `result_sha256` after an atomic
/// commit or interrupted write without blindly retrying.
pub fn reconcile_target_bytes(
    target: &Path,
    proposal: &StagedProposal,
    error_detail: &str,
) -> ApplyOutcome {
    match crate::files::read_regular_file_bounded(
        target,
        &proposal.relative_path,
        agent_protocol::DEFAULT_MAX_FILE_BYTES,
    ) {
        Ok((_, actual)) => {
            let hash = sha256_hex(&actual);
            if hash == proposal.result_sha256 {
                ApplyOutcome::Applied {
                    operation_id: proposal.operation_id,
                    relative_path: proposal.relative_path.clone(),
                    result_sha256: hash,
                    idempotent_replay: false,
                }
            } else if hash == proposal.base_sha256 {
                ApplyOutcome::Unchanged {
                    operation_id: proposal.operation_id,
                    relative_path: proposal.relative_path.clone(),
                    reason: format!("File remained unchanged: {error_detail}"),
                }
            } else {
                ApplyOutcome::NeedsInspection {
                    operation_id: proposal.operation_id,
                    relative_path: proposal.relative_path.clone(),
                    reason: format!(
                        "File bytes match neither original nor expected patch result: {error_detail}"
                    ),
                }
            }
        }
        Err(err) => ApplyOutcome::NeedsInspection {
            operation_id: proposal.operation_id,
            relative_path: proposal.relative_path.clone(),
            reason: format!(
                "Could not read target file to verify save ({err}); original error: {error_detail}"
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{FileReadLimits, read_project_file};
    use cloak_core::agent_home::PolicyDimensions;
    use tempfile::tempdir;

    fn sample_policy(epoch: u64) -> PolicySnapshot {
        let dims = PolicyDimensions::default();
        let hash = dims.canonical_hash().unwrap();
        PolicySnapshot {
            policy_epoch: epoch,
            posture_hash: hash,
            dimensions: dims,
            hard_blocked_scopes: cloak_core::agent_home::CapabilityScope::HARD_BLOCKED.to_vec(),
            captured_at: Utc::now(),
        }
    }

    #[test]
    fn stages_applies_atomically_replays_idempotently_and_rejects_stale_or_policy_drift() {
        let dir = tempdir().unwrap();
        let readme = dir.path().join("README.md");
        fs::write(&readme, "Run the tests with npm test.\n").unwrap();
        let grant = ProjectGrant::open(dir.path(), 1).unwrap();
        let read = read_project_file(&grant, 1, "README.md", 0, FileReadLimits::default(), || {
            Ok(())
        })
        .unwrap();
        let policy = sample_policy(3);

        let diff = "--- a/README.md\n+++ b/README.md\n@@ -1,1 +1,1 @@\n-Run the tests with npm test.\n+Run the tests with pnpm test.\n";
        let proposal = stage_patch_proposal(
            "sess_1",
            &grant,
            &read,
            &read.base_sha256,
            diff,
            &policy,
            "mac-local",
        )
        .unwrap();
        // Staging must NEVER modify the file on disk.
        assert_eq!(
            fs::read_to_string(&readme).unwrap(),
            "Run the tests with npm test.\n"
        );
        assert_eq!(proposal.result_bytes, b"Run the tests with pnpm test.\n");

        // Policy epoch drift must reject Apply.
        let ledger = OperationLedger::default();
        let drifted = sample_policy(4);
        assert!(matches!(
            apply_staged_proposal(&grant, 1, &proposal, &drifted, &ledger, Utc::now()),
            Err(AgentClientError::ApprovalRejected { .. })
        ));
        assert_eq!(
            fs::read_to_string(&readme).unwrap(),
            "Run the tests with npm test.\n"
        );

        // Apply succeeds and verifies bytes.
        let applied =
            apply_staged_proposal(&grant, 1, &proposal, &policy, &ledger, Utc::now()).unwrap();
        assert!(matches!(
            applied,
            ApplyOutcome::Applied {
                idempotent_replay: false,
                ..
            }
        ));
        assert_eq!(
            fs::read_to_string(&readme).unwrap(),
            "Run the tests with pnpm test.\n"
        );

        // Replaying the same operation ID performs zero additional writes.
        let replay =
            apply_staged_proposal(&grant, 1, &proposal, &policy, &ledger, Utc::now()).unwrap();
        assert!(matches!(
            replay,
            ApplyOutcome::Applied {
                idempotent_replay: true,
                ..
            }
        ));

        // Stale file check: stage against current bytes, mutate file externally, Apply rejects.
        let read2 = read_project_file(&grant, 1, "README.md", 0, FileReadLimits::default(), || {
            Ok(())
        })
        .unwrap();
        let diff2 = "--- a/README.md\n+++ b/README.md\n@@ -1,1 +1,1 @@\n-Run the tests with pnpm test.\n+Run the tests with yarn test.\n";
        let proposal2 = stage_patch_proposal(
            "sess_1",
            &grant,
            &read2,
            &read2.base_sha256,
            diff2,
            &policy,
            "mac-local",
        )
        .unwrap();
        fs::write(&readme, "Concurrent external edit.\n").unwrap();
        assert!(matches!(
            apply_staged_proposal(&grant, 1, &proposal2, &policy, &ledger, Utc::now()),
            Err(AgentClientError::StaleFile { .. })
        ));
    }

    #[test]
    fn preserves_crlf_and_rejects_noop_and_multi_file_patches() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("notes.txt");
        fs::write(&f, "line1\r\nline2\r\n").unwrap();
        let grant = ProjectGrant::open(dir.path(), 1).unwrap();
        let read = read_project_file(&grant, 1, "notes.txt", 0, FileReadLimits::default(), || {
            Ok(())
        })
        .unwrap();
        let policy = sample_policy(1);

        let diff =
            "--- a/notes.txt\n+++ b/notes.txt\n@@ -1,2 +1,2 @@\n line1\n-line2\n+line2_updated\n";
        let proposal = stage_patch_proposal(
            "sess_crlf",
            &grant,
            &read,
            &read.base_sha256,
            diff,
            &policy,
            "win-local",
        )
        .unwrap();
        assert_eq!(proposal.result_bytes, b"line1\r\nline2_updated\r\n");

        let noop = "--- a/notes.txt\n+++ b/notes.txt\n@@ -1,1 +1,1 @@\n-line1\n+line1\n";
        assert!(matches!(
            stage_patch_proposal(
                "sess_crlf",
                &grant,
                &read,
                &read.base_sha256,
                noop,
                &policy,
                "win"
            ),
            Err(AgentClientError::InvalidPatch(_))
        ));

        let multi = concat!(
            "--- a/notes.txt\n+++ b/notes.txt\n@@ -1,1 +1,1 @@\n-line1\n+x\n",
            "--- a/other.txt\n+++ b/other.txt\n@@ -1,1 +1,1 @@\n-a\n+b\n",
        );
        assert!(matches!(
            stage_patch_proposal(
                "sess_crlf",
                &grant,
                &read,
                &read.base_sha256,
                multi,
                &policy,
                "win"
            ),
            Err(AgentClientError::InvalidPatch(_))
        ));
    }
}
