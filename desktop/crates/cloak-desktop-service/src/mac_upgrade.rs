//! Import the Mac profile before saving the first settings so an interrupted upgrade can resume.
mod sealed;
pub(crate) use sealed::has_archive;

use cloak_core::firewall::FirewallRewriteMode;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::{PaymentNetworkId, parse_usd_to_micro};
use cloak_core::state::{CloakConfig, ParanoidSavedPosture};
use cloak_core::storage::{
    default_data_dir, read_bounded_regular_file_if_present, with_file_lock,
    write_owner_only_atomically,
};
use serde::Deserialize;
use std::{io, path::Path};

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct MacSettings {
    security_profile: Option<SecurityProfile>,
    #[serde(rename = "localUseAIProfile")]
    local_use_ai_profile: bool,
    local_shared_profile_categories: Option<Vec<String>>,
    local_use_calendar: bool,
    local_use_reminders: bool,
    local_use_contacts: bool,
    local_use_apple_foundation_models: bool,
    local_use_memory: bool,
    local_sync_hermes_memory: bool,
    offline_session_enforced: bool,
    door_paused: bool,
    door_port: Option<u16>,
    token_tor: Option<bool>,
    near_tor: bool,
    near_require_signature: bool,
    orbio_tor: bool,
    prime_tor: bool,
    pearl_tor: bool,
    cover: Option<bool>,
    review: Option<bool>,
    never_reword: bool,
    paranoid_mode_enabled: bool,
    paranoid_saved_profile: Option<SecurityProfile>,
    paranoid_saved_cover: Option<bool>,
    paranoid_saved_token_tor: Option<bool>,
    paranoid_saved_never_reword: bool,
    paranoid_saved_review: Option<bool>,
    paranoid_saved_boundless_attribution: bool,
    #[serde(rename = "spendDailyLimitUSD")]
    daily: Option<String>,
    #[serde(rename = "spendMonthlyLimitUSD")]
    monthly: Option<String>,
    #[serde(rename = "spendPerCallLimitUSD")]
    per_call: Option<String>,
    spend_allowed_networks: Option<Vec<String>>,
}

fn rewriting(off: bool, review: Option<bool>) -> FirewallRewriteMode {
    if off {
        FirewallRewriteMode::Off
    } else if review == Some(false) {
        FirewallRewriteMode::Automatic
    } else {
        FirewallRewriteMode::Review
    }
}

impl MacSettings {
    fn apply(self, config: &mut CloakConfig) {
        let fw = &mut config.firewall_snapshot;
        if let Some(profile) = self.security_profile {
            fw.security_profile = profile;
        }
        let protected = fw.security_profile.enforces_tor_and_cover() || self.paranoid_mode_enabled;
        fw.token_tor = protected || self.token_tor.unwrap_or(true);
        fw.cover = protected || self.cover.unwrap_or(true);
        fw.near_tor |= self.near_tor;
        fw.near_require_signature |= self.near_require_signature;
        fw.rewrite_mode = rewriting(self.never_reword && !protected, self.review);
        config.orbio_tor |= self.orbio_tor;
        config.prime_tor |= self.prime_tor;
        config.pearl_tor |= self.pearl_tor;
        config.offline_session_enforced |= self.offline_session_enforced;
        config.door_paused |= self.door_paused;
        config.local_use_ai_profile = self.local_use_ai_profile;
        config.local_use_memory = self.local_use_memory;
        config.local_sync_hermes_memory = self.local_sync_hermes_memory;
        if let Some(port) = self.door_port.filter(|p| *p >= 1024) {
            config.door_port = port;
        }

        // Never opt out of the new protection on upgrade. The Swift app treated
        // invalid amounts as zero and only a blank monthly field as unlimited.
        fw.spend_guard_enabled = true;
        let spend = &mut config.spend_policy;
        spend.enabled = true;
        if let Some(v) = self.daily {
            spend.daily_limit_micro_usd = parse_usd_to_micro(&v).unwrap_or(0);
        }
        if let Some(v) = self.per_call {
            spend.per_call_limit_micro_usd = parse_usd_to_micro(&v).unwrap_or(0);
        }
        if let Some(v) = self.monthly {
            spend.monthly_limit_micro_usd =
                (!v.trim().is_empty()).then(|| parse_usd_to_micro(&v).unwrap_or(0));
        }
        if let Some(nets) = self.spend_allowed_networks {
            spend.allowed_networks = PaymentNetworkId::ALL
                .into_iter()
                .filter(|n| nets.iter().any(|name| n.name().eq_ignore_ascii_case(name)))
                .collect();
        }
        if self.paranoid_mode_enabled {
            config.paranoid_mode_enabled = true;
            config.paranoid_saved_posture = Some(ParanoidSavedPosture {
                security_profile: self
                    .paranoid_saved_profile
                    .unwrap_or(SecurityProfile::LocalOnly),
                token_tor: self.paranoid_saved_token_tor.unwrap_or(true),
                cover: self.paranoid_saved_cover.unwrap_or(true),
                rewrite_mode: rewriting(
                    self.paranoid_saved_never_reword,
                    self.paranoid_saved_review,
                ),
                boundless_attribution: self.paranoid_saved_boundless_attribution,
            });
            config.enforce_paranoid_locks();
        }
    }
}

/// Give the editor and local chat the same copy. Never grant a new app or a cloud route access.
pub(crate) fn bring_over_profile(
    dir: &Path,
    preferences: &mut cloak_preferences::PreferencesDocument,
    settings: Option<&ImportedSettings>,
) -> bool {
    use cloak_core::ai_profile::{AiProfileData, AiProfileEntryStatus};
    use cloak_preferences::{PreferenceItem, PreferenceScope, PreferenceSource, PreferenceStatus};

    if !preferences.imported_mac_items.is_empty() {
        return false;
    }
    let fresh = preferences.items.is_empty() && preferences.revision_counter == 1;
    // The Mac saved the sharing switch even when no profile items existed.
    let profile = read_bounded_regular_file_if_present(
        &dir.join("profile/profile.json"),
        16 << 20,
        "AI Profile",
    )
    .ok()
    .flatten()
    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    // The CLI's native entries file is still managed by its own editor.
    .filter(|raw| raw["items"].is_array() && raw["entries"].is_null())
    .and_then(|raw| serde_json::from_value::<AiProfileData>(raw).ok());
    if fresh && (settings.is_some() || profile.is_some()) {
        preferences.chat_personalization_enabled =
            settings.is_some_and(|old| old.config.local_use_ai_profile);
        if let Some(profile) = &profile {
            preferences
                .enabled_categories
                .clone_from(&profile.enabled_categories);
        }
        if let Some(categories) = settings.and_then(|old| old.shared_categories.as_ref()) {
            preferences
                .enabled_categories
                .retain(|category| categories.iter().any(|name| name == category.as_str()));
        }
    }
    let Some(profile) = profile.filter(|p| !p.entries.is_empty()) else {
        return fresh && settings.is_some();
    };
    for entry in profile.entries {
        if !preferences.imported_mac_items.insert(entry.id)
            || preferences.items.iter().any(|item| item.id == entry.id)
        {
            continue;
        }
        let status = match entry.status {
            AiProfileEntryStatus::Pending => PreferenceStatus::Pending,
            AiProfileEntryStatus::Approved => PreferenceStatus::Approved,
        };
        preferences.add_or_update_item(PreferenceItem {
            id: entry.id,
            category: entry.category,
            text: entry.text,
            status,
            // Sharing the profile and pausing one item were separate switches on Mac.
            // In an existing GPUI profile, leave newly recovered items off for review.
            enabled: fresh && settings.is_some() && !profile.disabled_entry_ids.contains(&entry.id),
            scopes: [PreferenceScope::LocalChat].into(),
            approved_share_targets: Default::default(),
            source: PreferenceSource::SuggestedFromChat {
                conversation_label: "Cloak 0.11".into(),
            },
            created_at: entry.created_at,
            updated_at: entry.updated_at,
        });
    }
    true
}

pub(crate) fn preferences_path(dir: &Path) -> io::Result<std::path::PathBuf> {
    const FILE: &str = "sh.regents.cloak.plist";
    // A Dev or alternate profile may supply its own copy. It must never pick up
    // the daily app's preferences just because the same user owns both.
    let prefs = if dir == default_data_dir() {
        dir.parent()
            .and_then(Path::parent)
            .ok_or(io::ErrorKind::InvalidInput)?
            .join("Preferences")
            .join(FILE)
    } else {
        dir.join(FILE)
    };
    Ok(prefs)
}

pub(crate) fn saved_chats(bytes: &[u8]) -> io::Result<bool> {
    let prefs = plist::Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let prefs = prefs.as_dictionary().ok_or(io::ErrorKind::InvalidData)?;
    // Saved chats were on by default in 0.11. Only a real settings file can supply that default.
    match prefs.get("savedChats") {
        None => Ok(true),
        Some(plist::Value::Boolean(saved)) => Ok(*saved),
        Some(value) => match (value.as_signed_integer(), value.as_string()) {
            (Some(0), _) | (_, Some("0" | "false")) => Ok(false),
            (Some(1), _) | (_, Some("1" | "true")) => Ok(true),
            _ => Err(io::ErrorKind::InvalidData.into()),
        },
    }
}

pub(crate) struct ImportedSettings {
    pub(crate) config: CloakConfig,
    shared_categories: Option<Vec<String>>,
}

// Beta 1 and 2 created a default service record before Mac settings could be imported.
// Restore only restrictions. Never opt an existing profile into sharing or raise its limits.
fn recover_beta_defaults(
    dir: &Path,
    settings: MacSettings,
) -> io::Result<Option<ImportedSettings>> {
    use cloak_core::spend_guard::SpendPolicy;

    let mut config = CloakConfig::default();
    MacSettings {
        security_profile: settings.security_profile,
        offline_session_enforced: settings.offline_session_enforced,
        door_paused: settings.door_paused,
        paranoid_mode_enabled: settings.paranoid_mode_enabled,
        near_require_signature: settings.near_require_signature,
        near_tor: settings.near_tor,
        orbio_tor: settings.orbio_tor,
        prime_tor: settings.prime_tor,
        pearl_tor: settings.pearl_tor,
        daily: settings.daily,
        monthly: settings.monthly,
        per_call: settings.per_call,
        spend_allowed_networks: settings.spend_allowed_networks,
        ..MacSettings::default()
    }
    .apply(&mut config);
    let spend = &mut config.spend_policy;
    spend.daily_limit_micro_usd = spend
        .daily_limit_micro_usd
        .min(SpendPolicy::DEFAULT_DAILY_LIMIT_MICRO_USD);
    spend.per_call_limit_micro_usd = spend
        .per_call_limit_micro_usd
        .min(SpendPolicy::DEFAULT_PER_CALL_LIMIT_MICRO_USD);
    let monthly = SpendPolicy::DEFAULT_MONTHLY_LIMIT_MICRO_USD;
    spend.monthly_limit_micro_usd = Some(
        spend
            .monthly_limit_micro_usd
            .unwrap_or(monthly)
            .min(monthly),
    );

    let path = dir.join("config.json");
    let restored = serde_json::to_vec_pretty(&config)?;
    with_file_lock(&path, || {
        match read_bounded_regular_file_if_present(&path, 2 << 20, "config.json")? {
            None => write_owner_only_atomically(&path, &restored)?,
            // A retry can find our file if the app stopped before the ledger commit.
            Some(bytes) if bytes != restored => return Ok(None),
            Some(_) => {}
        }
        Ok(Some(ImportedSettings {
            config,
            shared_categories: None,
        }))
    })
}

pub(crate) fn initialize(
    dir: &Path,
    meta: &crate::ServiceMeta,
    fresh: bool,
) -> io::Result<Option<ImportedSettings>> {
    // Choosing a profile or toggling either switch advances the policy epoch, even on a round trip.
    if !fresh
        && (meta.policy_epoch != 1
            || meta.security_profile != SecurityProfile::PrivateCloud.as_str()
            || meta.apps_paused
            || meta.offline_session_enforced)
    {
        return Ok(None);
    }
    let prefs = preferences_path(dir)?;
    let Some(bytes) = read_bounded_regular_file_if_present(&prefs, 16 << 20, "Mac preferences")?
    else {
        return Ok(None);
    };
    let mut settings: MacSettings =
        plist::from_bytes(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    let save_chats = saved_chats(&bytes)?;
    if !fresh {
        let imported = recover_beta_defaults(dir, settings)?;
        if imported.is_some() && !save_chats {
            crate::domains::legacy_chat_import::seed_save_chat_history_if_absent(dir, false)?;
        }
        return Ok(imported);
    }
    crate::domains::legacy_chat_import::seed_save_chat_history_if_absent(dir, save_chats)?;
    // Preserve the choices only. The system still determines access for each source.
    let access = crate::LocalAccessSettings {
        use_calendar: settings.local_use_calendar,
        use_reminders: settings.local_use_reminders,
        use_contacts: settings.local_use_contacts,
        use_apple_foundation_models: settings.local_use_apple_foundation_models,
    };
    let local_path = dir.join(crate::LOCAL_ACCESS_SETTINGS_FILE);
    if access != crate::LocalAccessSettings::default() && !local_path.try_exists()? {
        write_owner_only_atomically(&local_path, &serde_json::to_vec_pretty(&access)?)?;
    }
    let shared_categories = settings.local_shared_profile_categories.take();
    let path = dir.join("config.json");
    with_file_lock(&path, || {
        let previous = read_bounded_regular_file_if_present(&path, 2 << 20, "config.json")?;
        let mut cfg: CloakConfig = match previous.as_deref() {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => CloakConfig::default(),
        };
        settings.apply(&mut cfg);
        let mut updated = serde_json::to_value(&cfg)?;
        // Retain fields from other utilities that this build doesn't recognize.
        if let Some(bytes) = previous {
            let mut original = serde_json::from_slice::<serde_json::Map<_, _>>(&bytes)?;
            if let Some(obj) = updated.as_object_mut() {
                original.append(obj);
            }
            updated = serde_json::Value::Object(original);
        }
        write_owner_only_atomically(&path, &serde_json::to_vec_pretty(&updated)?)?;
        Ok(Some(ImportedSettings {
            config: cfg,
            shared_categories,
        }))
    })
}
