use serde::{Deserialize, Serialize};

use crate::security_profile::SecurityProfile;

/// Pure prompt-rewriting mode mirrored 1:1 from `FirewallLevel.swift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallRewriteMode {
    Review,
    Automatic,
    Off,
}

impl FirewallRewriteMode {
    pub const ALL: [Self; 3] = [Self::Review, Self::Automatic, Self::Off];
}

/// The three plain-English protection presets selectable in **Cloak Firewall**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallPreset {
    Standard,
    Strict,
    Paranoid,
}

impl FirewallPreset {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Strict, Self::Paranoid];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Strict => "Strict",
            Self::Paranoid => "Paranoid",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Standard => "shield.lefthalf.filled",
            Self::Strict => "shield.checkered",
            Self::Paranoid => "lock.shield.fill",
        }
    }
}

/// Active protection posture shown in Cloak Settings (`Standard`, `Strict`, `Paranoid`, or `Custom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallLevel {
    Standard,
    Strict,
    Paranoid,
    Custom,
}

impl FirewallLevel {
    pub const ALL: [Self; 4] = [Self::Standard, Self::Strict, Self::Paranoid, Self::Custom];

    pub const fn preset(self) -> Option<FirewallPreset> {
        match self {
            Self::Standard => Some(FirewallPreset::Standard),
            Self::Strict => Some(FirewallPreset::Strict),
            Self::Paranoid => Some(FirewallPreset::Paranoid),
            Self::Custom => None,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Strict => "Strict",
            Self::Paranoid => "Paranoid",
            Self::Custom => "Custom",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Standard => "shield.lefthalf.filled",
            Self::Strict => "shield.checkered",
            Self::Paranoid => "lock.shield.fill",
            Self::Custom => "slider.horizontal.3",
        }
    }

    pub const fn mcp_default_read_only(self) -> bool {
        matches!(self, Self::Paranoid)
    }

    /// Deterministically detects which preset matches `snapshot`, returning `Custom` on divergence.
    pub const fn detect(s: &FirewallSettingsSnapshot) -> Self {
        let floor = s.block_secrets
            && s.tripwire_hud
            && s.mask_entities
            && s.neural_pii_failure_policy_is_block
            && s.spend_guard_enabled
            && s.token_tor
            && s.cover
            && !s.boundless_attribution;
        if !floor {
            return Self::Custom;
        }
        if s.near_tor && s.near_require_signature && matches!(s.rewrite_mode, FirewallRewriteMode::Automatic) {
            if s.clipboard_secret_guard && !matches!(s.security_profile, SecurityProfile::PrivateCloud) {
                return Self::Paranoid;
            }
            if !s.clipboard_secret_guard {
                return Self::Strict;
            }
        }
        if !s.near_tor && !s.near_require_signature && matches!(s.rewrite_mode, FirewallRewriteMode::Review) && !s.clipboard_secret_guard {
            return Self::Standard;
        }
        Self::Custom
    }

    /// Computes the settings snapshot for `preset`, enforcing security monotonicity.
    pub const fn applying(preset: FirewallPreset, current: &FirewallSettingsSnapshot) -> FirewallSettingsSnapshot {
        let mut out = FirewallSettingsSnapshot::fresh_defaults();
        out.security_profile = current.security_profile;
        match preset {
            FirewallPreset::Standard => {}
            FirewallPreset::Strict => {
                out.rewrite_mode = FirewallRewriteMode::Automatic;
                out.near_tor = true;
                out.near_require_signature = true;
            }
            FirewallPreset::Paranoid => {
                if matches!(out.security_profile, SecurityProfile::PrivateCloud) {
                    out.security_profile = SecurityProfile::AnonCloud;
                }
                out.rewrite_mode = FirewallRewriteMode::Automatic;
                out.near_tor = true;
                out.near_require_signature = true;
                out.clipboard_secret_guard = true;
            }
        }
        out
    }

    /// Plain-English chips explaining why a customized configuration diverges from the presets.
    pub fn custom_highlights(s: &FirewallSettingsSnapshot) -> Vec<String> {
        let mut notes = Vec::new();
        if !s.block_secrets { notes.push("Secret blocking off".into()); }
        else if !s.tripwire_hud { notes.push("Tripwire banner off".into()); }
        for (cond, msg) in [
            (!s.mask_entities, "Personal detail masking off"),
            (!s.neural_pii_failure_policy_is_block, "Personal detail check relaxed"),
            (!s.spend_guard_enabled, "Spend cap off"),
            (!s.token_tor, "Direct HTTPS (no Tor) on Boundless/Venice"),
            (!s.cover, "Cover traffic off"),
            (s.boundless_attribution, "Boundless app header on"),
            (s.rewrite_mode == FirewallRewriteMode::Off, "Prompt rewriting off"),
            (s.clipboard_secret_guard && s.security_profile == SecurityProfile::PrivateCloud, "Clipboard Guard on"),
        ] {
            if cond { notes.push(msg.into()); }
        }
        if s.near_tor != s.near_require_signature {
            notes.push(if s.near_tor { "NEAR Tor on" } else { "NEAR signatures required" }.into());
        }
        notes
    }
}

/// Pure snapshot of every underlying toggle governed by `FirewallLevel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallSettingsSnapshot {
    pub security_profile: SecurityProfile,
    pub block_secrets: bool,
    #[serde(alias = "tripwireHUD")]
    pub tripwire_hud: bool,
    pub mask_entities: bool,
    #[serde(alias = "neuralPIIFailurePolicyIsBlock")]
    pub neural_pii_failure_policy_is_block: bool,
    pub spend_guard_enabled: bool,
    pub rewrite_mode: FirewallRewriteMode,
    pub token_tor: bool,
    pub near_tor: bool,
    pub near_require_signature: bool,
    pub cover: bool,
    pub clipboard_secret_guard: bool,
    pub boundless_attribution: bool,
}

impl FirewallSettingsSnapshot {
    pub const fn fresh_defaults() -> Self {
        Self {
            security_profile: SecurityProfile::PrivateCloud,
            block_secrets: true,
            tripwire_hud: true,
            mask_entities: true,
            neural_pii_failure_policy_is_block: true,
            spend_guard_enabled: true,
            rewrite_mode: FirewallRewriteMode::Review,
            token_tor: true,
            near_tor: false,
            near_require_signature: false,
            cover: true,
            clipboard_secret_guard: false,
            boundless_attribution: false,
        }
    }

    /// Strictest fail-closed snapshot used when an existing `config.json` cannot be read or parsed.
    pub const fn fail_closed_defaults() -> Self {
        Self {
            security_profile: SecurityProfile::LocalOnly,
            rewrite_mode: FirewallRewriteMode::Automatic,
            near_tor: true,
            near_require_signature: true,
            clipboard_secret_guard: true,
            ..Self::fresh_defaults()
        }
    }
}

impl Default for FirewallSettingsSnapshot {
    fn default() -> Self { Self::fresh_defaults() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_defaults_detect_standard() {
        let d = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&d), FirewallLevel::Standard);
        assert!(FirewallLevel::custom_highlights(&d).is_empty());
        assert!(!FirewallLevel::Standard.mcp_default_read_only() && !FirewallLevel::Strict.mcp_default_read_only() && FirewallLevel::Paranoid.mcp_default_read_only());
    }

    #[test]
    fn nine_case_matrix_round_trips_and_enforces_monotonicity() {
        for start in SecurityProfile::ALL {
            let mut base = FirewallSettingsSnapshot::fresh_defaults();
            base.security_profile = start;
            for preset in FirewallPreset::ALL {
                let applied = FirewallLevel::applying(preset, &base);
                assert_eq!(FirewallLevel::detect(&applied).preset(), Some(preset), "{preset:?} / {start:?}");
                match preset {
                    FirewallPreset::Standard | FirewallPreset::Strict => assert_eq!(applied.security_profile, start),
                    FirewallPreset::Paranoid => {
                        let expected = if start == SecurityProfile::PrivateCloud { SecurityProfile::AnonCloud } else { start };
                        assert_eq!(applied.security_profile, expected);
                        assert!(applied.clipboard_secret_guard && applied.near_tor && applied.near_require_signature && applied.cover && applied.token_tor);
                        assert_eq!(applied.rewrite_mode, FirewallRewriteMode::Automatic);
                    }
                }
            }
        }
    }

    #[test]
    fn single_knob_divergence_detects_custom_with_highlight() {
        let baseline = FirewallSettingsSnapshot::fresh_defaults();
        type Mutation = (&'static str, fn(&mut FirewallSettingsSnapshot));
        let mutations: [Mutation; 12] = [
            ("blockSecrets=false", |s| s.block_secrets = false),
            ("tripwireHUD=false", |s| s.tripwire_hud = false),
            ("maskEntities=false", |s| s.mask_entities = false),
            ("degradedPII", |s| s.neural_pii_failure_policy_is_block = false),
            ("spendGuard=false", |s| s.spend_guard_enabled = false),
            ("tokenTor=false", |s| s.token_tor = false),
            ("cover=false", |s| s.cover = false),
            ("boundlessAttribution=true", |s| s.boundless_attribution = true),
            ("rewrite=off", |s| s.rewrite_mode = FirewallRewriteMode::Off),
            ("nearTorOnly", |s| s.near_tor = true),
            ("nearSigOnly", |s| s.near_require_signature = true),
            ("clipboardOnInStandard", |s| s.clipboard_secret_guard = true),
        ];
        for (label, mutate) in mutations {
            let mut m = baseline.clone();
            mutate(&mut m);
            assert_eq!(FirewallLevel::detect(&m), FirewallLevel::Custom, "{label}");
            assert!(!FirewallLevel::custom_highlights(&m).is_empty(), "{label}");
        }
    }

    #[test]
    fn widening_from_paranoid_exits_paranoid_into_custom() {
        let mut p = FirewallLevel::applying(FirewallPreset::Paranoid, &FirewallSettingsSnapshot::fresh_defaults());
        assert_eq!((p.security_profile, FirewallLevel::detect(&p)), (SecurityProfile::AnonCloud, FirewallLevel::Paranoid));
        p.security_profile = SecurityProfile::PrivateCloud;
        assert_eq!(FirewallLevel::detect(&p), FirewallLevel::Custom);
        assert!(FirewallLevel::custom_highlights(&p).iter().any(|h| h == "Clipboard Guard on"));
    }

    #[test]
    fn reset_from_degraded_custom_restores_safety_floor() {
        let broken = FirewallSettingsSnapshot {
            security_profile: SecurityProfile::PrivateCloud, block_secrets: false, tripwire_hud: false,
            mask_entities: false, neural_pii_failure_policy_is_block: false, spend_guard_enabled: false,
            rewrite_mode: FirewallRewriteMode::Off, token_tor: false, near_tor: true,
            near_require_signature: false, cover: false, clipboard_secret_guard: true, boundless_attribution: true,
        };
        assert_eq!(FirewallLevel::detect(&broken), FirewallLevel::Custom);
        assert!(FirewallLevel::custom_highlights(&broken).len() >= 6);
        let r = FirewallLevel::applying(FirewallPreset::Standard, &broken);
        assert_eq!(FirewallLevel::detect(&r), FirewallLevel::Standard);
        assert!(r.block_secrets && r.tripwire_hud && r.mask_entities && r.neural_pii_failure_policy_is_block && r.spend_guard_enabled && r.token_tor && r.cover && !r.boundless_attribution);
    }
}
