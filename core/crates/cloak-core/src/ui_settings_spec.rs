//! Declarative dual-context UI setting specifications.
//!
//! Every entry separates two distinct audiences:
//! - **Human context** (`title`, `human_on`, `human_off`, `human_locked`): one short,
//!   state-aware sentence in plain English shown in the UI and read by screen readers.
//!   Never leaks internal systems jargon, protocol specs, or implementation terms.
//! - **Agent context** (`agent_context`, `preconditions`, `authority`, `security_boundary`,
//!   `mcp_tools`): structured piloting metadata kept hidden from the default UI and surfaced
//!   strictly to piloting agents via `/v1/context/capabilities` and the opt-in
//!   `Settings -> Advanced -> Show Agent Tooltips` inspector.

use serde::Serialize;
use serde_json::Value;

/// Single-source specification pairing plain human UI copy with hidden agent piloting context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingSpec {
    pub id: &'static str,
    pub element_id: &'static str,
    pub surface: &'static str,
    pub title: &'static str,
    pub human_on: &'static str,
    pub human_off: &'static str,
    pub human_locked: Option<&'static str>,
    pub agent_context: &'static str,
    pub preconditions: &'static str,
    pub authority: &'static str,
    pub security_boundary: &'static str,
    pub mcp_tools: &'static [&'static str],
}

impl SettingSpec {
    /// Returns the concise, state-aware human description for the current control state.
    pub const fn human_copy(&self, is_on: bool, is_locked: bool) -> &'static str {
        if is_locked {
            if let Some(locked) = self.human_locked {
                return locked;
            }
        }
        if is_on {
            self.human_on
        } else {
            self.human_off
        }
    }

    /// Formats structured Markdown for opt-in Agent Tooltips and `Copy for Agent`.
    pub fn agent_markdown(&self, current_state: &str) -> String {
        let tools = if self.mcp_tools.is_empty() {
            "none".to_owned()
        } else {
            self.mcp_tools.join(", ")
        };
        format!(
            "Setting: `{}` (`{}` · {})\n\
             State: {}\n\
             Agent context: {}\n\
             Preconditions: {}\n\
             Authority: {}\n\
             Security boundary: {}\n\
             MCP tools: {}",
            self.id,
            self.element_id,
            self.surface,
            current_state,
            self.agent_context,
            self.preconditions,
            self.authority,
            self.security_boundary,
            tools,
        )
    }
}

pub const SETTING_PARANOID_MODE: SettingSpec = SettingSpec {
    id: "settings-paranoid",
    element_id: "settings-paranoid-mode",
    surface: "settings.general",
    title: "Paranoid Mode",
    human_on: concat!(
        "Currently on. Cloak routes AI over Tor with cover traffic and prompt rewriting, ",
        "and keeps new chats in memory only.",
    ),
    human_off: concat!(
        "Currently off. Turn on for Tor-only AI, cover traffic, prompt rewriting, ",
        "and memory-only chats in one click.",
    ),
    human_locked: Some("Unlock Cloak before changing Paranoid Mode."),
    agent_context: concat!(
        "1-Click Paranoid Mode snapshots prior SecurityProfile, cover-traffic, and history flags, ",
        "locks profile to AnonCloud (Tor), enables cover traffic, sets rewrite mode to ",
        "ReviewBeforeSend, and disables saving new chat history until toggled off. ",
        "Disabling restores the saved pre-paranoid posture.",
    ),
    preconditions: concat!(
        "Cloak must be unlocked and BreakUI preview inactive. Active Tor SOCKS5 proxy, ",
        "local model, and rewriter model are verified separately as prerequisites.",
    ),
    authority: concat!(
        "Owner UI toggle only. Connected apps and agents cannot change Paranoid Mode ",
        "(hardBlockedScopes: modify_security_posture).",
    ),
    security_boundary: concat!(
        "Single global SecurityProfile + PolicyEpoch boundary; forces ephemeral new chats ",
        "and terminates clearnet/direct routes.",
    ),
    mcp_tools: &["cloak_status"],
};

pub const SETTING_SAVE_CHAT_HISTORY: SettingSpec = SettingSpec {
    id: "settings-save-history",
    element_id: "settings-save-history",
    surface: "settings.general",
    title: "Save chat history",
    human_on: "Currently saving new chats in encrypted storage on this computer.",
    human_off: "Currently keeping new chats in memory only. They disappear when you quit.",
    human_locked: Some("Locked off while Paranoid Mode is on. New chats stay in memory only."),
    agent_context: concat!(
        "Controls default `saved` flag on new WorkspaceAgent threads persisted to the local ",
        "encrypted GateStore database. Existing saved chats are not deleted when switched off; ",
        "toggling off keeps future chats RAM-only until quit.",
    ),
    preconditions: "Cloak must be unlocked and Paranoid Mode off (Paranoid Mode locks this off).",
    authority: "Owner UI preference stored in PersistedSettings.",
    security_boundary: "Local encrypted SQLCipher GateStore persistence; never syncs to cloud.",
    mcp_tools: &[],
};

pub const SETTING_COVER_TRAFFIC: SettingSpec = SettingSpec {
    id: "settings-cover",
    element_id: "settings-cover-traffic",
    surface: "settings.advanced",
    title: "Cover traffic",
    human_on: concat!(
        "Currently sending background decoy web requests over Tor to mask when you use AI. ",
        "No chat text is ever sent.",
    ),
    human_off: "Currently off. Only your real requests use the network.",
    human_locked: Some("Managed automatically by your current privacy mode or Offline Session."),
    agent_context: concat!(
        "Controls CloakDoor's background Tor cover-traffic scheduler, fetching allow-listed ",
        "public web pages over isolated Tor circuits to obscure real request timing. Editable ",
        "only in PrivateCloud while online; locked on in AnonCloud/Paranoid and paused offline.",
    ),
    preconditions: "Requires PrivateCloud, online session, unlocked app, and Paranoid Mode off.",
    authority: "Owner UI toggle routed to DoorGatewayConfig; agents cannot disable cover traffic.",
    security_boundary: "Zero prompt, attachment, or identity data enters cover traffic.",
    mcp_tools: &["cloak_status"],
};

pub const SETTING_VENICE_ANONYMOUS: SettingSpec = SettingSpec {
    id: "settings-venice",
    element_id: "settings-venice-anonymous",
    surface: "settings.advanced",
    title: "Venice Anonymous",
    human_on: concat!(
        "Currently showing Venice's third-party Anonymous models alongside private ",
        "hardware models.",
    ),
    human_off: concat!(
        "Currently hiding third-party Venice Anonymous models and showing only private ",
        "and verified-hardware models.",
    ),
    human_locked: Some("Unavailable while offline or in Local only mode."),
    agent_context: concat!(
        "Maps to `ModelPreferences.venice_all_tiers`. When true, Cloak includes Venice's ",
        "third-party no-log ('Anonymous') model tier in route/model pickers alongside ",
        "private/TEE hardware models. Does not change Tor routing or spend caps.",
    ),
    preconditions: "Requires unlocked session, `SecurityProfile::allows_any_cloud`, and online.",
    authority: "Owner model preference persisted via `DesktopService::save_model_preferences`.",
    security_boundary: "Explicit disclosure boundary between TEE/private and third-party models.",
    mcp_tools: &[],
};

pub const SETTING_PERSIST_KV_CACHE: SettingSpec = SettingSpec {
    id: "settings-cache",
    element_id: "settings-persist-kv",
    surface: "settings.advanced",
    title: "Persist encrypted KV cache",
    human_on: concat!(
        "Currently saving encrypted prompt caches across restarts so repeated local chats ",
        "start faster. Click Shred Now to erase them.",
    ),
    human_off: concat!(
        "Currently clearing prompt caches whenever Cloak closes. Nothing is saved to disk ",
        "between restarts.",
    ),
    human_locked: Some("Busy updating or shredding the encrypted cache, or Cloak is locked."),
    agent_context: concat!(
        "Controls `EncryptedKvCache` key sealing mode: ON uses a Keychain/vault-sealed ",
        "XChaCha20-Poly1305 key so `.ekv` prefix files survive restart; OFF switches to an ",
        "ephemeral RAM session key and shreds prior sealed keys. `settings-shred-kv` deletes ",
        "all `.ekv` blobs and rotates the key generation.",
    ),
    preconditions: "Requires unlocked Cloak with no concurrent KV toggle or shred in flight.",
    authority: "Owner UI control via `DesktopService` async KV cache domain.",
    security_boundary: "AEAD XChaCha20-Poly1305 at-rest encryption bound to local data_dir.",
    mcp_tools: &[],
};

pub const SETTING_SHOW_AGENT_TOOLTIPS: SettingSpec = SettingSpec {
    id: "settings-agent-inspection",
    element_id: "settings-show-agent-tooltips",
    surface: "settings.advanced",
    title: "Show Agent Tooltips",
    human_on: concat!(
        "Currently showing extra technical tooltips (IDs, boundaries, and commands) ",
        "for AI coding agents.",
    ),
    human_off: concat!(
        "Currently hidden. Turn on to inspect hidden agent descriptions, element IDs, ",
        "and MCP commands on settings.",
    ),
    human_locked: Some("Unlock Cloak to change inspection preferences."),
    agent_context: concat!(
        "Visual developer/operator toggle (`PersistedSettings.show_agent_tooltips`). Mounts ",
        "compact bot badges (`AgentDetailsSpec` / `SettingSpec::agent_markdown`) on settings ",
        "and panels with click-to-copy Markdown. Piloting agents do not need to enable this ",
        "toggle; the same specs are exposed at `/v1/context/capabilities` (`uiSettings`).",
    ),
    preconditions: "Cloak must be unlocked and writable.",
    authority: "Local presentation preference only.",
    security_boundary: "Read-only metadata inspection; exposes no secrets, keys, or prompts.",
    mcp_tools: &["cloak_status"],
};

pub const SETTING_CLOUD_ROUTE_TOR: SettingSpec = SettingSpec {
    id: "cloud-route-tor",
    element_id: "cloud-tor-switch",
    surface: "cloud.detail",
    title: "Route through Tor",
    human_on: "Currently using Tor. Providers can not see your IP address.",
    human_off: "Currently using direct HTTPS. Providers can see your IP address.",
    human_locked: Some("Managed by your current privacy mode or Offline Session."),
    agent_context: concat!(
        "Controls whether AI token/provider HTTP traffic routes through Cloak's managed Tor ",
        "SOCKS5 proxy (`token_tor` / per-provider `*_via_tor`). Strictly separate from Private ",
        "Funds' mandatory Tor policy; toggling direct HTTPS for cloud AI never weakens Private ",
        "Funds' Tor enforcement.",
    ),
    preconditions: concat!(
        "Cloak must be unlocked; AnonCloud and Paranoid Mode require Tor on, while LocalOnly ",
        "and Offline Session block all cloud egress.",
    ),
    authority: "Owner UI toggle; agents cannot disable Tor (`modify_security_posture`).",
    security_boundary: "AI-route network privacy boundary; independent of Private Funds Tor.",
    mcp_tools: &["cloak_status"],
};

pub const SETTING_NEAR_VERIFY_SIGNATURE: SettingSpec = SettingSpec {
    id: "near-req-sig-switch",
    element_id: "near-req-sig-switch",
    surface: "cloud.detail",
    title: "Verify signed replies",
    human_on:
        "Currently blocking any NEAR AI reply that arrives without a valid hardware signature.",
    human_off: concat!(
        "Currently accepting NEAR AI replies even if the signature is missing or ",
        "cannot be checked.",
    ),
    human_locked: Some("Unlock Cloak to change NEAR verification settings."),
    agent_context: concat!(
        "Maps to `CloudUiState.near_require_signature`. When enabled, Cloak verifies the ",
        "Ed25519 wire-byte receipt signature returned by the attested NEAR TEE enclave ",
        "against the pinned enclave key and rejects unsigned or tampered replies.",
    ),
    preconditions: "Applies to NEAR AI Cloud routes when Cloak is unlocked.",
    authority: "Owner UI toggle; agents must never disable verification without owner consent.",
    security_boundary: "Cryptographic end-to-end enclave response authenticity check.",
    mcp_tools: &[],
};

pub const SETTING_DIAGNOSTIC_REPORT: SettingSpec = SettingSpec {
    id: "settings-gen-diagnostics",
    element_id: "settings-gen-diagnostics",
    surface: "settings.feedback",
    title: "Diagnostic Report",
    human_on: concat!(
        "Creates a local report with secrets removed so you can review and copy it before ",
        "sharing. Nothing is sent automatically.",
    ),
    human_off: concat!(
        "Creates a local report with secrets removed so you can review and copy it before ",
        "sharing. Nothing is sent automatically.",
    ),
    human_locked: None,
    agent_context: concat!(
        "Generates a secret-scrubbed local diagnostic summary (OS version, Cloak build, ",
        "hardware memory/GPU tier, posture status, and redacted recent errors via ",
        "`redact_diagnostic_text` + `ScrubEngine`). Zero network egress; owner must copy/share.",
    ),
    preconditions: "Available in Settings -> Feedback at any time.",
    authority: "Read-only local report generator; zero network egress.",
    security_boundary: "Strips API keys, bearer tokens, recovery phrases, keys, and chat text.",
    mcp_tools: &[],
};

/// Authoritative catalog of dual-context UI setting specifications.
pub const UI_SETTING_SPECS: &[SettingSpec] = &[
    SETTING_PARANOID_MODE,
    SETTING_SAVE_CHAT_HISTORY,
    SETTING_COVER_TRAFFIC,
    SETTING_VENICE_ANONYMOUS,
    SETTING_PERSIST_KV_CACHE,
    SETTING_SHOW_AGENT_TOOLTIPS,
    SETTING_CLOUD_ROUTE_TOR,
    SETTING_NEAR_VERIFY_SIGNATURE,
    SETTING_DIAGNOSTIC_REPORT,
];

/// Looks up a dual-context setting spec by canonical `id` or `element_id`.
pub fn ui_setting_spec_by_id(id: &str) -> Option<&'static SettingSpec> {
    UI_SETTING_SPECS
        .iter()
        .find(|spec| spec.id == id || spec.element_id == id)
}

/// Serializes all dual-context setting specs for `/v1/context/capabilities` and agent piloting.
pub fn ui_setting_specs_json() -> Value {
    serde_json::to_value(UI_SETTING_SPECS).unwrap_or_else(|_| Value::Array(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn setting_specs_have_unique_ids_complete_agent_context_and_plain_human_copy() {
        let mut ids = BTreeSet::new();
        let mut element_ids = BTreeSet::new();
        let banned_human_terms = [
            "fail-closed",
            "fail closed",
            "failing closed",
            "wire-byte",
            "ed25519",
            "sqlcipher",
            "xchacha",
            "0600",
            "mod-97",
            "oauth pkce",
        ];

        for spec in UI_SETTING_SPECS {
            assert!(ids.insert(spec.id), "duplicate setting id: {}", spec.id);
            assert!(
                element_ids.insert(spec.element_id),
                "duplicate element_id: {}",
                spec.element_id
            );
            assert!(!spec.surface.trim().is_empty(), "{}", spec.id);
            assert!(!spec.title.trim().is_empty(), "{}", spec.id);
            assert!(!spec.human_on.trim().is_empty(), "{}", spec.id);
            assert!(!spec.human_off.trim().is_empty(), "{}", spec.id);
            assert!(!spec.agent_context.trim().is_empty(), "{}", spec.id);
            assert!(!spec.preconditions.trim().is_empty(), "{}", spec.id);
            assert!(!spec.authority.trim().is_empty(), "{}", spec.id);
            assert!(!spec.security_boundary.trim().is_empty(), "{}", spec.id);

            for field in [
                spec.title,
                spec.human_on,
                spec.human_off,
                spec.human_locked.unwrap_or(""),
            ] {
                let lower = field.to_ascii_lowercase();
                for banned in banned_human_terms {
                    assert!(
                        !lower.contains(banned),
                        "human copy for `{}` contains banned jargon `{banned}`: {field}",
                        spec.id
                    );
                }
            }
            assert_eq!(ui_setting_spec_by_id(spec.id), Some(spec));
            assert_eq!(ui_setting_spec_by_id(spec.element_id), Some(spec));
        }

        assert_eq!(
            SETTING_CLOUD_ROUTE_TOR.human_copy(true, false),
            "Currently using Tor. Providers can not see your IP address."
        );
        assert_eq!(
            SETTING_CLOUD_ROUTE_TOR.human_copy(false, false),
            "Currently using direct HTTPS. Providers can see your IP address."
        );
        let json = ui_setting_specs_json();
        let arr = json.as_array().expect("json array");
        assert_eq!(arr.len(), UI_SETTING_SPECS.len());
        assert!(arr[0].get("agentContext").is_some());
        assert!(arr[0].get("humanOn").is_some());
    }
}
