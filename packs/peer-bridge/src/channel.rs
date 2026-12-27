//! Owner-only (0700/0600) append-only local peer channel, read cursors,
//! staged Peer Handoff proposals, and project-scoped peer link grants.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use cloak_core::storage::{
    append_owner_only_line, make_owner_only_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, write_owner_only_atomically,
};
use cloak_core::trust_bundle::sha256_hex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// A service can open several handles to the same store. Serialize local changes only.
// No IPC, external delivery or waiting for approval while this mutex is held.
static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

const PEER_BRIDGE_DIR: &str = "peer-bridge";
const CHANNELS_SUBDIR: &str = "channels";
const MAX_CHANNEL_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STATE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_PROPOSALS_RETAINED: usize = 200;
const MAX_LINKS_RETAINED: usize = 100;

/// Honest delivery state for every message written to the local Peer Bus.
/// Callers must never auto-resend messages in `Held` or `Unknown` states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Staged,
    Stored,
    Woken,
    Held,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
    Dispatched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMessageRecord {
    pub seq: u64,
    pub created_at: DateTime<Utc>,
    pub project_root: String,
    pub project_slug: String,
    pub from_peer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<Uuid>,
    pub to_peer: String,
    pub body_masked: String,
    pub masked_count: usize,
    pub delivery_status: DeliveryStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocs_channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocs_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<Uuid>,
    #[serde(default)]
    pub notify_when_idle: bool,
}

impl PeerMessageRecord {
    pub(super) fn visible_to(&self, reader: Option<Uuid>) -> bool {
        if let Ok(id) = self.to_peer.parse::<Uuid>() {
            return reader == Some(id);
        }
        if self.to_peer == crate::NANOCODE_PEER_ID && self.reply_to.is_some() {
            return reader.is_some() && reader == self.sender_id;
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHandoffProposal {
    pub proposal_id: Uuid,
    #[serde(default)]
    pub delegated: bool,
    pub created_at: DateTime<Utc>,
    pub project_root: String,
    pub project_slug: String,
    pub from_peer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<Uuid>,
    pub to_peer: String,
    pub masked_text: String,
    pub masked_count: usize,
    pub payload_sha256: String,
    pub policy_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u64>,
    pub notify_when_idle: bool,
    pub status: ProposalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_status: Option<DeliveryStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerLink {
    pub link_id: Uuid,
    pub project_root: String,
    pub project_slug: String,
    pub peer_target: String,
    pub granted_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub policy_epoch: u64,
    pub auto_send_masked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorState {
    #[serde(default)]
    cursors: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProposalsState {
    #[serde(default)]
    proposals: Vec<PeerHandoffProposal>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinksState {
    #[serde(default)]
    links: Vec<PeerLink>,
    #[serde(default)]
    enabled_projects: BTreeMap<String, bool>,
}

/// Canonicalizes a project root when present on disk and derives a safe filename slug.
pub fn canonical_project_key(project_root: &Path) -> (String, String) {
    let canonical =
        std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let root_str = canonical.to_string_lossy().into_owned();
    let base = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project");
    let safe_base: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let safe_base = safe_base.trim_matches('-');
    let stem = if safe_base.is_empty() {
        "project"
    } else {
        safe_base
    };
    let hash = sha256_hex(root_str.as_bytes());
    let slug = format!("{stem}-{}", &hash[..12]);
    (root_str, slug)
}

pub fn payload_digest(project_slug: &str, to_peer: &str, masked_text: &str) -> String {
    let input = format!("{project_slug}\n{to_peer}\n{masked_text}");
    sha256_hex(input.as_bytes())
}

fn is_safe_project_slug(project_slug: &str) -> bool {
    !project_slug.is_empty()
        && !project_slug.contains('/')
        && !project_slug.contains('\\')
        && !project_slug.contains("..")
}

#[derive(Debug, Clone)]
pub struct ChannelStore {
    root: PathBuf,
}

impl ChannelStore {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join(PEER_BRIDGE_DIR),
        }
    }

    fn channel_path(&self, project_slug: &str) -> PathBuf {
        self.root
            .join(CHANNELS_SUBDIR)
            .join(format!("{project_slug}.jsonl"))
    }

    fn cursors_path(&self) -> PathBuf {
        self.root.join("cursors.json")
    }

    fn proposals_path(&self) -> PathBuf {
        self.root.join("proposals.json")
    }

    fn links_path(&self) -> PathBuf {
        self.root.join("links.json")
    }

    fn ensure_root_checked(&self) -> Result<(), String> {
        reject_symlink_path(&self.root)
            .map_err(|e| format!("Invalid peer-bridge directory: {e}"))?;
        make_owner_only_dir(&self.root)
            .map_err(|e| format!("Failed creating owner-only peer-bridge directory: {e}"))?;
        let channels_dir = self.root.join(CHANNELS_SUBDIR);
        reject_symlink_path(&channels_dir)
            .map_err(|e| format!("Invalid peer-bridge channels directory: {e}"))?;
        make_owner_only_dir(&channels_dir)
            .map_err(|e| format!("Failed creating owner-only channels directory: {e}"))
    }

    fn read_json_or_default<T: Default + for<'de> Deserialize<'de>>(
        &self,
        path: &Path,
        label: &str,
    ) -> Result<T, String> {
        reject_symlink_path(path).map_err(|e| format!("Blocked symlink {label}: {e}"))?;
        let Some(bytes) = read_bounded_regular_file_if_present(path, MAX_STATE_FILE_BYTES, label)
            .map_err(|e| format!("Failed reading {label}: {e}"))?
        else {
            return Ok(T::default());
        };
        serde_json::from_slice(&bytes).map_err(|e| format!("Corrupt {label}: {e}"))
    }

    fn write_json<T: Serialize>(&self, path: &Path, label: &str, value: &T) -> Result<(), String> {
        self.ensure_root_checked()?;
        reject_symlink_path(path).map_err(|e| format!("Blocked symlink {label}: {e}"))?;
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|e| format!("Failed encoding {label}: {e}"))?;
        if bytes.len() as u64 > MAX_STATE_FILE_BYTES {
            return Err(format!("Cannot save {label}. Storage limit reached."));
        }
        write_owner_only_atomically(path, &bytes)
            .map_err(|e| format!("Failed writing {label}: {e}"))
    }

    /// Side-effect-free read of all channel records for `project_slug`.
    pub fn list_messages(&self, project_slug: &str) -> Result<Vec<PeerMessageRecord>, String> {
        let path = self.channel_path(project_slug);
        reject_symlink_path(&path).map_err(|e| format!("Blocked symlink channel file: {e}"))?;
        let Some(bytes) =
            read_bounded_regular_file_if_present(&path, MAX_CHANNEL_FILE_BYTES, "peer channel")
                .map_err(|e| format!("Failed reading peer channel: {e}"))?
        else {
            return Ok(Vec::new());
        };
        let text = String::from_utf8(bytes).map_err(|e| format!("Invalid UTF-8 channel: {e}"))?;
        let mut out = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<PeerMessageRecord>(trimmed) {
                out.push(rec);
            }
        }
        Ok(out)
    }

    /// Appends a new record with strictly monotonic `seq` to the owner-only JSONL log.
    pub fn append_message(
        &self,
        mut record: PeerMessageRecord,
    ) -> Result<PeerMessageRecord, String> {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ensure_root_checked()?;
        let path = self.channel_path(&record.project_slug);
        reject_symlink_path(&path).map_err(|e| format!("Blocked symlink channel file: {e}"))?;
        let existing = self.list_messages(&record.project_slug)?;
        if let Some(proposal_id) = record.proposal_id
            && existing.iter().any(|r| r.proposal_id == Some(proposal_id))
        {
            return Err(format!(
                "Peer channel already recorded proposal '{proposal_id}'."
            ));
        }
        let next_seq = existing.last().map_or(1, |r| r.seq.saturating_add(1));
        record.seq = next_seq;
        let line = serde_json::to_vec(&record)
            .map_err(|e| format!("Failed encoding peer channel record: {e}"))?;
        let prior_len = std::fs::metadata(&path).map_or(0, |m| m.len());
        if prior_len + line.len() as u64 + 1 > MAX_CHANNEL_FILE_BYTES {
            return Err("The local peer channel is full.".into());
        }
        append_owner_only_line(&path, &line)
            .map_err(|e| format!("Failed appending peer channel record: {e}"))?;
        Ok(record)
    }

    /// Reads unread messages for `(reader_id, project_slug)`. When `peek` is true, zero writes occur.
    pub fn read_messages_for_reader(
        &self,
        reader_id: &str,
        project_slug: &str,
        since_override: Option<u64>,
        peek: bool,
        limit: usize,
    ) -> Result<(Vec<PeerMessageRecord>, u64, u64), String> {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut cursors: CursorState =
            self.read_json_or_default(&self.cursors_path(), "peer cursors")?;
        let cursor_key = format!("{reader_id}::{project_slug}");
        let last_read = cursors
            .cursors
            .get(&cursor_key)
            .copied()
            .unwrap_or_default();
        let start_seq = since_override.unwrap_or(last_read);
        let all = self.list_messages(project_slug)?;
        let head_seq = all.last().map_or(0, |r| r.seq);
        let max_items = limit.clamp(1, 100);
        let filtered: Vec<PeerMessageRecord> = all
            .into_iter()
            .filter(|r| r.seq > start_seq && r.visible_to(reader_id.parse().ok()))
            .take(max_items)
            .collect();
        let new_cursor = filtered.last().map_or(start_seq, |r| r.seq);
        if !peek && new_cursor > last_read && !filtered.is_empty() {
            cursors.cursors.insert(cursor_key, new_cursor);
            self.write_json(&self.cursors_path(), "peer cursors", &cursors)?;
        }
        Ok((filtered, new_cursor, head_seq))
    }

    /// Side-effect-free lookup of the channel record dispatched for `proposal_id`.
    pub fn message_for_sequence(
        &self,
        project_slug: &str,
        seq: u64,
    ) -> Result<Option<PeerMessageRecord>, String> {
        if !is_safe_project_slug(project_slug) {
            return Ok(None);
        }
        Ok(self
            .list_messages(project_slug)?
            .into_iter()
            .find(|m| m.seq == seq && m.project_slug == project_slug))
    }

    pub fn message_for_proposal(
        &self,
        project_slug: &str,
        proposal_id: Uuid,
    ) -> Result<Option<PeerMessageRecord>, String> {
        if !is_safe_project_slug(project_slug) {
            return Ok(None);
        }
        let messages = self.list_messages(project_slug)?;
        Ok(messages
            .into_iter()
            .find(|r| r.project_slug == project_slug && r.proposal_id == Some(proposal_id)))
    }

    /// Side-effect-free lookup of an authenticated inbound reply to `outbound_seq`.
    ///
    /// Requires an original request from `NANOCODE_PEER_ID` targeting `expected_sender.to_string()`
    /// in `project_slug`, and an inbound record strictly after `outbound_seq` in the same project
    /// with authenticated `sender_id == Some(expected_sender)`, recipient `NANOCODE_PEER_ID`, and
    /// explicit `reply_to == Some(outbound_seq)`. Legacy or unidentifiable replies remain in the
    /// channel for manual review only.
    pub fn matched_reply(
        &self,
        project_slug: &str,
        outbound_seq: u64,
        expected_sender: Uuid,
    ) -> Result<Option<PeerMessageRecord>, String> {
        if !is_safe_project_slug(project_slug) || outbound_seq == 0 {
            return Ok(None);
        }
        let messages = self.list_messages(project_slug)?;
        let expected_target = expected_sender.to_string();
        let mut outbound_matches = messages
            .iter()
            .enumerate()
            .filter(|(_, r)| r.seq == outbound_seq);
        let Some((outbound_idx, outbound)) = outbound_matches.next() else {
            return Ok(None);
        };
        if outbound_matches.next().is_some()
            || outbound.project_slug != project_slug
            || outbound.from_peer != crate::NANOCODE_PEER_ID
            || outbound.sender_id.is_some()
            || outbound.to_peer != expected_target
            || outbound.delivery_status == DeliveryStatus::Staged
        {
            return Ok(None);
        }
        Ok(messages[outbound_idx + 1..]
            .iter()
            .filter(|r| {
                r.project_slug == project_slug
                    && r.seq > outbound_seq
                    && r.sender_id == Some(expected_sender)
                    && r.to_peer == crate::NANOCODE_PEER_ID
                    && r.reply_to == Some(outbound_seq)
                    && r.delivery_status != DeliveryStatus::Staged
            })
            .min_by_key(|r| r.seq)
            .cloned())
    }

    /// Strictly side-effect-free list of handoff proposals (optionally filtered to one project).
    pub fn list_proposals(
        &self,
        project_slug: Option<&str>,
    ) -> Result<Vec<PeerHandoffProposal>, String> {
        let state: ProposalsState =
            self.read_json_or_default(&self.proposals_path(), "peer proposals")?;
        Ok(match project_slug {
            Some(slug) => state
                .proposals
                .into_iter()
                .filter(|p| p.project_slug == slug)
                .collect(),
            None => state.proposals,
        })
    }

    pub fn stage_proposal(
        &self,
        proposal: PeerHandoffProposal,
    ) -> Result<PeerHandoffProposal, String> {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state: ProposalsState =
            self.read_json_or_default(&self.proposals_path(), "peer proposals")?;
        if state
            .proposals
            .iter()
            .any(|p| p.proposal_id == proposal.proposal_id)
        {
            return Err(format!(
                "Peer handoff proposal '{}' already exists.",
                proposal.proposal_id
            ));
        }
        state.proposals.push(proposal.clone());
        if state.proposals.len() > MAX_PROPOSALS_RETAINED {
            let completed = state
                .proposals
                .iter()
                .position(|p| {
                    matches!(
                        p.status,
                        ProposalStatus::Dispatched | ProposalStatus::Rejected
                    )
                })
                .ok_or("Review outstanding peer handoffs before adding more.")?;
            state.proposals.remove(completed);
        }
        self.write_json(&self.proposals_path(), "peer proposals", &state)?;
        Ok(proposal)
    }

    pub fn update_proposal<F>(
        &self,
        proposal_id: Uuid,
        mutate: F,
    ) -> Result<PeerHandoffProposal, String>
    where
        F: FnOnce(&mut PeerHandoffProposal) -> Result<(), String>,
    {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state: ProposalsState =
            self.read_json_or_default(&self.proposals_path(), "peer proposals")?;
        let Some(entry) = state
            .proposals
            .iter_mut()
            .find(|p| p.proposal_id == proposal_id)
        else {
            return Err(format!("Peer handoff proposal '{proposal_id}' not found."));
        };
        mutate(entry)?;
        let updated = entry.clone();
        self.write_json(&self.proposals_path(), "peer proposals", &state)?;
        Ok(updated)
    }

    /// Read one consistent opt-in snapshot for a project list.
    pub fn project_opt_ins(&self) -> Result<BTreeMap<String, bool>, String> {
        let state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        Ok(state.enabled_projects)
    }

    pub fn is_project_handoffs_enabled(&self, project_slug: &str) -> Result<bool, String> {
        Ok(self
            .project_opt_ins()?
            .get(project_slug)
            .copied()
            .unwrap_or(false))
    }

    pub fn set_project_handoffs_enabled(
        &self,
        project_slug: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        if enabled {
            state.enabled_projects.insert(project_slug.to_owned(), true);
        } else {
            state.enabled_projects.remove(project_slug);
            state.links.retain(|l| l.project_slug != project_slug);
        }
        self.write_json(&self.links_path(), "peer links", &state)
    }

    /// Strictly side-effect-free lookup of an active, epoch-valid project peer link.
    pub fn find_active_link(
        &self,
        project_slug: &str,
        peer_target: &str,
        live_policy_epoch: u64,
        now: DateTime<Utc>,
    ) -> Result<Option<PeerLink>, String> {
        let state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        if live_policy_epoch == 0
            || !state
                .enabled_projects
                .get(project_slug)
                .copied()
                .unwrap_or(false)
        {
            return Ok(None);
        }
        Ok(state.links.into_iter().find(|l| {
            l.project_slug == project_slug
                && l.peer_target == peer_target
                && l.auto_send_masked
                && l.policy_epoch == live_policy_epoch
                && l.expires_at > now
        }))
    }

    pub fn list_links(&self, project_slug: Option<&str>) -> Result<Vec<PeerLink>, String> {
        let state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        Ok(match project_slug {
            Some(slug) => state
                .links
                .into_iter()
                .filter(|l| l.project_slug == slug)
                .collect(),
            None => state.links,
        })
    }

    pub fn grant_peer_link(
        &self,
        project_root: &Path,
        peer_target: &str,
        ttl_minutes: i64,
        policy_epoch: u64,
        now: DateTime<Utc>,
    ) -> Result<PeerLink, String> {
        if policy_epoch == 0 {
            return Err("A live PolicyEpoch is required to grant a peer link.".into());
        }
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (canonical_root, slug) = canonical_project_key(project_root);
        let ttl = ttl_minutes.clamp(5, 480);
        let mut state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        state
            .links
            .retain(|l| !(l.project_slug == slug && l.peer_target == peer_target));
        let link = PeerLink {
            link_id: Uuid::new_v4(),
            project_root: canonical_root,
            project_slug: slug.clone(),
            peer_target: peer_target.to_owned(),
            granted_at: now,
            expires_at: now + Duration::minutes(ttl),
            policy_epoch,
            auto_send_masked: true,
        };
        state.links.push(link.clone());
        state.enabled_projects.insert(slug, true);
        if state.links.len() > MAX_LINKS_RETAINED {
            let drain = state.links.len() - MAX_LINKS_RETAINED;
            state.links.drain(0..drain);
        }
        self.write_json(&self.links_path(), "peer links", &state)?;
        Ok(link)
    }

    pub fn revoke_peer_link(&self, link_id: Uuid) -> Result<bool, String> {
        let _write = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state: LinksState = self.read_json_or_default(&self.links_path(), "peer links")?;
        let before = state.links.len();
        state.links.retain(|l| l.link_id != link_id);
        let removed = state.links.len() < before;
        if removed {
            self.write_json(&self.links_path(), "peer links", &state)?;
        }
        Ok(removed)
    }
}
