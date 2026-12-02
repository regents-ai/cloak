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

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Standard => {
                "Blocks secrets, replaces personal details, and caps daily spend — stays fast on Local and NEAR."
            }
            Self::Strict => {
                "Also routes every cloud rail (including NEAR) through Tor, requires NEAR response signatures, and auto-rewrites wording."
            }
            Self::Paranoid => {
                "Maximum anonymity: locks cloud access to zkAPI only (or Local only), turns on Tor, cover traffic, clipboard guard, and read-only MCP defaults."
            }
        }
    }

    pub fn bullets(self) -> Vec<&'static str> {
        match self {
            Self::Standard => vec![
                "Secret blocking + interactive alert banner ON",
                "Personal details & private words masked; daily spend cap ON",
                "Local & NEAR stay fast (direct); Boundless & Venice use Tor",
            ],
            Self::Strict => vec![
                "Everything in Standard + Tor forced on NEAR, Boundless & Venice",
                "NEAR Ed25519 response signatures required (fail-closed)",
                "Automatic local prompt rewriting ON (plus Neural PII if downloaded)",
            ],
            Self::Paranoid => vec![
                "Everything in Strict + Cover Traffic & Clipboard Secret Guard ON",
                "Locks cloud access to zkAPI only (keeps Local only untouched)",
                "Defaults MCP Privacy Firewall snippets to --read-only",
            ],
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

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Standard => FirewallPreset::Standard.summary(),
            Self::Strict => FirewallPreset::Strict.summary(),
            Self::Paranoid => FirewallPreset::Paranoid.summary(),
            Self::Custom => {
                "Custom mix of firewall rules — pick a preset above or review individual toggles below."
            }
        }
    }

    /// Whether MCP Privacy Firewall CLI snippets should include `--read-only` by default.
    pub const fn mcp_default_read_only(self) -> bool {
        matches!(self, Self::Paranoid)
    }

    /// Deterministically detects which preset matches `snapshot`, returning `Custom`
    /// whenever any underlying safety, transport, or spend rule diverges.
    /// Matches `FirewallLevel.detect(from:)` in `FirewallLevel.swift` 1:1.
    pub const fn detect(snapshot: &FirewallSettingsSnapshot) -> Self {
        if !(snapshot.block_secrets
            && snapshot.tripwire_hud
            && snapshot.mask_entities
            && snapshot.neural_pii_failure_policy_is_block
            && snapshot.spend_guard_enabled
            && snapshot.token_tor
            && snapshot.cover
            && !snapshot.boundless_attribution)
        {
            return Self::Custom;
        }

        if snapshot.near_tor
            && snapshot.near_require_signature
            && matches!(snapshot.rewrite_mode, FirewallRewriteMode::Automatic)
            && snapshot.clipboard_secret_guard
            && !matches!(snapshot.security_profile, SecurityProfile::PrivateCloud)
        {
            return Self::Paranoid;
        }

        if snapshot.near_tor
            && snapshot.near_require_signature
            && matches!(snapshot.rewrite_mode, FirewallRewriteMode::Automatic)
            && !snapshot.clipboard_secret_guard
        {
            return Self::Strict;
        }

        if !snapshot.near_tor
            && !snapshot.near_require_signature
            && matches!(snapshot.rewrite_mode, FirewallRewriteMode::Review)
            && !snapshot.clipboard_secret_guard
        {
            return Self::Standard;
        }

        Self::Custom
    }

    /// Computes the exact settings snapshot produced by selecting `preset`.
    ///
    /// Security monotonicity invariant:
    /// - Never silently widens `SecurityProfile` (`LocalOnly` stays `LocalOnly` under every
    ///   preset, and `AnonCloud` stays `AnonCloud` under `Standard` and `Strict`).
    /// - `Paranoid` tightens `PrivateCloud` -> `AnonCloud` (`zkAPI only`).
    pub const fn applying(
        preset: FirewallPreset,
        current: &FirewallSettingsSnapshot,
    ) -> FirewallSettingsSnapshot {
        match preset {
            FirewallPreset::Standard => FirewallSettingsSnapshot {
                security_profile: current.security_profile,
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
            },
            FirewallPreset::Strict => FirewallSettingsSnapshot {
                security_profile: current.security_profile,
                block_secrets: true,
                tripwire_hud: true,
                mask_entities: true,
                neural_pii_failure_policy_is_block: true,
                spend_guard_enabled: true,
                rewrite_mode: FirewallRewriteMode::Automatic,
                token_tor: true,
                near_tor: true,
                near_require_signature: true,
                cover: true,
                clipboard_secret_guard: false,
                boundless_attribution: false,
            },
            FirewallPreset::Paranoid => {
                let next_profile = match current.security_profile {
                    SecurityProfile::PrivateCloud => SecurityProfile::AnonCloud,
                    other => other,
                };
                FirewallSettingsSnapshot {
                    security_profile: next_profile,
                    block_secrets: true,
                    tripwire_hud: true,
                    mask_entities: true,
                    neural_pii_failure_policy_is_block: true,
                    spend_guard_enabled: true,
                    rewrite_mode: FirewallRewriteMode::Automatic,
                    token_tor: true,
                    near_tor: true,
                    near_require_signature: true,
                    cover: true,
                    clipboard_secret_guard: true,
                    boundless_attribution: false,
                }
            }
        }
    }

    /// Plain-English chips explaining why a customized configuration diverges from the presets.
    /// Matches `FirewallLevel.customHighlights(from:)` in `FirewallLevel.swift` 1:1.
    pub fn custom_highlights(snapshot: &FirewallSettingsSnapshot) -> Vec<String> {
        let mut notes = Vec::new();
        if !snapshot.block_secrets {
            notes.push("Secret blocking off".to_string());
        } else if !snapshot.tripwire_hud {
            notes.push("Tripwire banner off".to_string());
        }
        if !snapshot.mask_entities {
            notes.push("Personal detail masking off".to_string());
        }
        if !snapshot.neural_pii_failure_policy_is_block {
            notes.push("Degraded regex-only fallback".to_string());
        }
        if !snapshot.spend_guard_enabled {
            notes.push("Spend cap off".to_string());
        }
        if !snapshot.token_tor {
            notes.push("Direct HTTPS (no Tor) on Boundless/Venice".to_string());
        }
        if !snapshot.cover {
            notes.push("Cover traffic off".to_string());
        }
        if snapshot.boundless_attribution {
            notes.push("Boundless app header on".to_string());
        }
        if snapshot.rewrite_mode == FirewallRewriteMode::Off {
            notes.push("Prompt rewriting off".to_string());
        }
        if snapshot.clipboard_secret_guard
            && snapshot.security_profile == SecurityProfile::PrivateCloud
        {
            notes.push("Clipboard Guard on".to_string());
        }
        if snapshot.near_tor != snapshot.near_require_signature {
            notes.push(
                if snapshot.near_tor {
                    "NEAR Tor on"
                } else {
                    "NEAR signatures required"
                }
                .to_string(),
            );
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
    #[serde(rename = "tripwireHUD", alias = "tripwireHud")]
    pub tripwire_hud: bool,
    pub mask_entities: bool,
    #[serde(
        rename = "neuralPIIFailurePolicyIsBlock",
        alias = "neuralPiiFailurePolicyIsBlock"
    )]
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
    /// Matches a brand-new Cloak installation's defaults verbatim (detects as `Standard`).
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
}

impl Default for FirewallSettingsSnapshot {
    fn default() -> Self {
        Self::fresh_defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_defaults_detect_standard() {
        let defaults = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&defaults), FirewallLevel::Standard);
        assert!(FirewallLevel::custom_highlights(&defaults).is_empty());
        assert!(!FirewallLevel::Standard.mcp_default_read_only());
        assert!(!FirewallLevel::Strict.mcp_default_read_only());
        assert!(FirewallLevel::Paranoid.mcp_default_read_only());
    }

    #[test]
    fn nine_case_matrix_round_trips_and_enforces_monotonicity() {
        for start_profile in SecurityProfile::ALL {
            let mut base = FirewallSettingsSnapshot::fresh_defaults();
            base.security_profile = start_profile;

            for preset in FirewallPreset::ALL {
                let applied = FirewallLevel::applying(preset, &base);
                let detected = FirewallLevel::detect(&applied);
                assert_eq!(
                    detected.preset(),
                    Some(preset),
                    "Expected {preset:?} for profile {start_profile:?}, got {detected:?}"
                );

                match preset {
                    FirewallPreset::Standard | FirewallPreset::Strict => {
                        // Must NEVER silently widen or narrow SecurityProfile.
                        assert_eq!(applied.security_profile, start_profile);
                    }
                    FirewallPreset::Paranoid => {
                        // Must tighten PrivateCloud -> AnonCloud, and NEVER widen LocalOnly.
                        if start_profile == SecurityProfile::PrivateCloud {
                            assert_eq!(applied.security_profile, SecurityProfile::AnonCloud);
                        } else {
                            assert_eq!(applied.security_profile, start_profile);
                        }
                        assert!(applied.clipboard_secret_guard);
                        assert!(applied.near_tor);
                        assert!(applied.near_require_signature);
                        assert!(applied.cover);
                        assert!(applied.token_tor);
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
            ("degradedPII", |s| {
                s.neural_pii_failure_policy_is_block = false
            }),
            ("spendGuard=false", |s| s.spend_guard_enabled = false),
            ("tokenTor=false", |s| s.token_tor = false),
            ("cover=false", |s| s.cover = false),
            ("boundlessAttribution=true", |s| {
                s.boundless_attribution = true
            }),
            ("rewrite=off", |s| s.rewrite_mode = FirewallRewriteMode::Off),
            ("nearTorOnly", |s| s.near_tor = true),
            ("nearSigOnly", |s| s.near_require_signature = true),
            ("clipboardOnInStandard", |s| s.clipboard_secret_guard = true),
        ];

        for (label, mutate) in mutations {
            let mut mutated = baseline.clone();
            mutate(&mut mutated);
            assert_eq!(
                FirewallLevel::detect(&mutated),
                FirewallLevel::Custom,
                "Mutation '{label}' must detect as Custom"
            );
            assert!(
                !FirewallLevel::custom_highlights(&mutated).is_empty(),
                "Mutation '{label}' must surface a plain-English highlight"
            );
        }
    }

    #[test]
    fn widening_from_paranoid_exits_paranoid_into_custom() {
        let paranoid = FirewallLevel::applying(
            FirewallPreset::Paranoid,
            &FirewallSettingsSnapshot::fresh_defaults(),
        );
        assert_eq!(paranoid.security_profile, SecurityProfile::AnonCloud);
        assert_eq!(FirewallLevel::detect(&paranoid), FirewallLevel::Paranoid);

        let mut widened = paranoid;
        widened.security_profile = SecurityProfile::PrivateCloud;
        assert_eq!(FirewallLevel::detect(&widened), FirewallLevel::Custom);
        assert!(
            FirewallLevel::custom_highlights(&widened)
                .iter()
                .any(|h| h == "Clipboard Guard on")
        );
    }

    #[test]
    fn reset_from_degraded_custom_restores_safety_floor() {
        let broken = FirewallSettingsSnapshot {
            security_profile: SecurityProfile::PrivateCloud,
            block_secrets: false,
            tripwire_hud: false,
            mask_entities: false,
            neural_pii_failure_policy_is_block: false,
            spend_guard_enabled: false,
            rewrite_mode: FirewallRewriteMode::Off,
            token_tor: false,
            near_tor: true,
            near_require_signature: false,
            cover: false,
            clipboard_secret_guard: true,
            boundless_attribution: true,
        };
        assert_eq!(FirewallLevel::detect(&broken), FirewallLevel::Custom);
        assert!(FirewallLevel::custom_highlights(&broken).len() >= 6);

        let restored = FirewallLevel::applying(FirewallPreset::Standard, &broken);
        assert_eq!(FirewallLevel::detect(&restored), FirewallLevel::Standard);
        assert!(restored.block_secrets);
        assert!(restored.tripwire_hud);
        assert!(restored.mask_entities);
        assert!(restored.neural_pii_failure_policy_is_block);
        assert!(restored.spend_guard_enabled);
        assert!(restored.token_tor);
        assert!(restored.cover);
        assert!(!restored.boundless_attribution);
    }
}
