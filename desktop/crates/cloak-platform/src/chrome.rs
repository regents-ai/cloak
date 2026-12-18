//! Shell Chrome models, cached-handle transient window lifecycle manager, 6-sector Apps
//! Radial Command Wheel, HUD controllers, and typed `CloakDestination` routing contract.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Wire-compatible security profile representation for `cloak-platform` shell commands
/// and radial wheel gating (`"localOnly"`, `"anonCloud"`, `"privateCloud"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellSecurityProfile {
    LocalOnly,
    AnonCloud,
    PrivateCloud,
}

impl ShellSecurityProfile {
    pub const ALL: [Self; 3] = [Self::LocalOnly, Self::AnonCloud, Self::PrivateCloud];

    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::LocalOnly => "localOnly",
            Self::AnonCloud => "anonCloud",
            Self::PrivateCloud => "privateCloud",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        let wire = raw.trim();
        Self::ALL
            .into_iter()
            .find(|profile| profile.as_wire() == wire)
    }

    pub fn from_alias(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "localonly" | "local_only" | "local-only" | "profilelocalonly" => Some(Self::LocalOnly),
            "anoncloud" | "anon_cloud" | "anon-cloud" | "anonprivatecloud" | "anononly"
            | "anon_only" | "anon-only" | "profileanononly" => Some(Self::AnonCloud),
            "privatecloud" | "private_cloud" | "private-cloud" | "allmodes" | "all_modes"
            | "all-modes" | "profileallmodes" => Some(Self::PrivateCloud),
            _ => None,
        }
    }

    pub const fn allows_any_cloud(self) -> bool {
        !matches!(self, Self::LocalOnly)
    }

    pub const fn allows_full_cloud(self) -> bool {
        matches!(self, Self::PrivateCloud)
    }
}

/// Typed desktop shell command explicitly distinguishing operational commands from
/// `CloakDestination` sphere navigation routes (never collapses Quick Bar or New Chat into `Chat`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "camelCase")]
pub enum ShellCommand {
    Navigate(CloakDestination),
    ToggleCommandWheel,
    ToggleQuickBar,
    NewLocalChat,
    NewCloudChat,
    SetSecurityProfile(ShellSecurityProfile),
    TogglePauseApps,
    ScrubClipboard,
    LockNow,
    CheckUpdates,
    Quit,
}

fn strip_and_validate_cloak_url(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > crate::MAX_DEEP_LINK_BYTES
        || trimmed.chars().any(|c| c.is_control())
        || trimmed.contains("..")
    {
        return Err("Invalid or oversized deep link URL.".into());
    }
    crate::split_cloak_url_scheme(trimmed)
        .map(|(_, rest)| rest)
        .ok_or_else(|| {
            "Only cloak://, cloak-dev://, and cloak-dev-<letter>:// schemes are accepted."
                .to_owned()
        })
}

fn cloak_route_parts(rest: &str) -> impl Iterator<Item = &str> {
    rest.split(['#', '?'])
        .next()
        .unwrap_or_default()
        .split('/')
        .filter(|part| !part.is_empty())
}

impl ShellCommand {
    /// Parses any `0.11.5` Command Wheel action ID or legacy alias into a typed `ShellCommand`.
    pub fn from_wheel_action(action_id: &str) -> Option<Self> {
        let norm = action_id.trim().to_ascii_lowercase();
        match norm.as_str() {
            "togglecommandwheel"
            | "toggle_command_wheel"
            | "commandwheel"
            | "command_wheel"
            | "command-wheel" => Some(Self::ToggleCommandWheel),
            "quickbar" | "quick_bar" | "quick-bar" | "togglequickbar" | "toggle_quick_bar" => {
                Some(Self::ToggleQuickBar)
            }
            "newlocalchat" | "new_local_chat" | "new-local-chat" => Some(Self::NewLocalChat),
            "newcloudchat" | "new_cloud_chat" | "new-cloud-chat" => Some(Self::NewCloudChat),
            "profilelocalonly" | "profile_local_only" | "localonly" | "local_only"
            | "local-only" => Some(Self::SetSecurityProfile(ShellSecurityProfile::LocalOnly)),
            "profileanononly" | "profile_anon_only" | "anononly" | "anon_only" | "anon-only"
            | "anoncloud" | "anon_cloud" => {
                Some(Self::SetSecurityProfile(ShellSecurityProfile::AnonCloud))
            }
            "profileallmodes" | "profile_all_modes" | "allmodes" | "all_modes" | "all-modes"
            | "privatecloud" | "private_cloud" => {
                Some(Self::SetSecurityProfile(ShellSecurityProfile::PrivateCloud))
            }
            "togglepauseapps" | "toggle_pause_apps" | "pauseapps" | "pause_apps" | "pause-apps"
            | "resumeapps" | "resume_apps" => Some(Self::TogglePauseApps),
            "scrubclipboard"
            | "scrub_clipboard"
            | "scrub-clipboard"
            | "scrubclipboardsecrets"
            | "scrub_clipboard_secrets" => Some(Self::ScrubClipboard),
            "locknow" | "lock_now" | "lock-now" | "privatelocknow" | "private_lock_now" => {
                Some(Self::LockNow)
            }
            "checkupdates" | "check_updates" | "check-updates" => Some(Self::CheckUpdates),
            "quit" => Some(Self::Quit),
            _ => CloakDestination::from_wheel_action(action_id).map(Self::Navigate),
        }
    }

    /// Returns `true` iff this command is safe to dispatch from an untrusted external `cloak://`
    /// deep link URL (strictly blocks silent security-posture and lifecycle mutations).
    pub const fn is_allowed_from_deep_link(&self) -> bool {
        matches!(
            self,
            Self::Navigate(_) | Self::ToggleCommandWheel | Self::ToggleQuickBar
        )
    }

    /// Parses a `cloak://` or `cloak-dev://` URL into a typed `ShellCommand`, preserving
    /// non-navigation command routes (`wheel`, `quick-bar`, `scrub-clipboard`) without collapsing
    /// them into `CloakDestination::Chat`, and rejecting privileged policy/lifecycle mutations.
    pub fn parse_cloak_url(raw: &str) -> Result<Self, String> {
        let rest = strip_and_validate_cloak_url(raw)?;
        let mut parts = cloak_route_parts(rest);
        let host = parts.next().unwrap_or_default().to_ascii_lowercase();
        match host.as_str() {
            "wheel" | "command-wheel" => match parts.next().map(str::to_ascii_lowercase).as_deref()
            {
                None => Ok(Self::ToggleCommandWheel),
                Some(action) => {
                    if let Some(sector) = WheelSector::from_slug(action) {
                        return Ok(Self::Navigate(CloakDestination::from_wheel_sector(sector)));
                    }
                    let cmd = Self::from_wheel_action(action)
                        .ok_or_else(|| format!("Unsupported command wheel target '{action}'."))?;
                    if !cmd.is_allowed_from_deep_link() {
                        return Err(format!(
                            "Privileged shell command '{action}' cannot be triggered via deep link."
                        ));
                    }
                    Ok(cmd)
                }
            },
            "quick-bar" | "quickbar" | "quick_bar" => Ok(Self::ToggleQuickBar),
            "scrub-clipboard" | "scrubclipboard" | "scrub_clipboard" => Ok(Self::ScrubClipboard),
            _ => CloakDestination::parse_cloak_url(raw).map(Self::Navigate),
        }
    }
}

/// Typed cross-sphere destination covering every sphere and nested sub-view so `router.rs`
/// never drops nested deep-link routes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "sphere", rename_all = "camelCase")]
pub enum CloakDestination {
    Chat {
        #[serde(default, alias = "threadId", skip_serializing_if = "Option::is_none")]
        item_id: Option<String>,
    },
    Local {
        sub: LocalSubRoute,
    },
    Cloud {
        sub: CloudSubRoute,
    },
    Apps {
        sub: AppsSubRoute,
    },
    PrivateFunds {
        sub: PrivateFundsSubRoute,
    },
    Work {
        sub: WorkSubRoute,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<String>,
    },
    Regents {
        sub: RegentsSubRoute,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<String>,
    },
    Settings {
        sub: SettingsSubRoute,
    },
    Help {
        page_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<String>,
    },
    OAuthCallbackRedacted {
        provider: String,
    },
}

macro_rules! sub_route_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($var:ident => $canon:literal $(| [$($alias:literal),+])?),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $($var,)+
        }

        impl $name {
            pub const fn canonical_slug(self) -> &'static str {
                match self {
                    $(Self::$var => $canon,)+
                }
            }

            pub fn from_alias(slug: &str) -> Option<Self> {
                match slug {
                    $($canon $($( | $alias)+)? => Some(Self::$var),)+
                    _ => None,
                }
            }
        }
    };
}

sub_route_enum! {
    pub enum LocalSubRoute {
        Overview => "overview" | ["summary"],
        Models => "models" | ["local-models", "studio", "model-studio"],
        Benchmarks => "benchmarks" | ["bench"],
        Swarm => "swarm" | ["openface", "pirateface"],
        Files => "library" | ["files", "rag"],
        Websites => "websites" | ["web"],
        Notebooks => "notebooks" | ["marimo"],
        Recipes => "recipes",
        Voice => "voice" | ["translate", "voice-notes"],
        Media => "media" | ["photos"],
        Inbox => "inbox" | ["private-inbox"],
        AiProfile => "ai-profile" | ["profile", "aiprofile", "onefold", "default"],
        MemoryProjects => "memory-projects" | ["projects", "memory", "memoryprojects"],
        SecretsBroker => "secrets-broker" | ["secrets", "ssh", "pqc", "secretsbroker"],
        OfflinePacks => "datasets" | ["offline", "packs", "offline-packs"],
        Archive => "archive" | ["backup"],
        LocalAccess => "local-access" | ["access", "localaccess"],
    }
}

sub_route_enum! {
    pub enum CloudSubRoute {
        Overview => "overview" | ["credits", "wallets"],
        ZkApi => "zkapi" | ["anon-inference"],
        Near => "near" | ["near-ai"],
        Phala => "phala",
        Boundless => "boundless" | ["tempo", "mpp"],
        Venice => "venice",
        Surplus => "surplus",
        Pearl => "pearl" | ["pearl_global", "pearl_eu", "pearl-global", "pearl-eu"],
        Prime => "prime_inference" | ["prime", "prime-inference", "prime_gateway", "prime-gateway"],
        OpenRouter => "openrouter" | ["open-router"],
        Engy => "engy" | ["sn53"],
        DeepInfra => "deepinfra" | ["deep-infra"],
        AkashMl => "akashml" | ["akash-ml", "akash"],
        Malibu => "malibu",
        Chutes => "chutes" | ["sn64"],
        Orbio => "orbio" | ["orbio_incognito", "orbio_gateway", "orbio-incognito", "orbio-gateway"],
        OpenGradient => "opengradient" | [
            "opengradient_private",
            "opengradient_verified",
            "opengradient-private",
            "opengradient-verified"
        ],
        Blackthorn => "blackthorn" | ["arcium"],
        Gray => "gray" | ["gray.ai", "grayai", "gray_ai", "gray-ai", "megaeth_gray", "megaeth-gray"],
        Antseed => "antseed" | ["antseed_buyer"],
        Activity => "activity",
    }
}

sub_route_enum! {
    pub enum AppsSubRoute {
        AppsAndRules => "apps" | ["rules", "apps-and-rules", "connected-apps"],
        AgentHome => "agent-home" | ["agenthome", "proposals"],
        LiveActivity => "activity" | ["live-activity"],
        Permissions => "permissions" | ["mcp"],
    }
}

sub_route_enum! {
    /// Canonical slugs match `PrivateFundsRailId::key()` in `PRIVATE_RAIL_SPECS` 1:1 while
    /// preserving short/legacy forms as aliases.
    pub enum PrivateFundsSubRoute {
        Overview => "overview",
        PrivacyPools => "privacy-pools-v2" | ["privacy-pools", "privacypools", "ppv2"],
        Railgun => "railgun",
        Zcash => "zcash" | ["zec"],
        PqaiEthereum => "pqai-ethereum" | ["pqai", "hegota"],
        Aztec => "aztec-zkmoney" | ["aztec", "zkmoney", "zk-money"],
        Tacit => "tacit" | ["starfish"],
        Seal => "seal-sepolia" | ["seal"],
        Zama => "zama-sepolia" | ["zama", "fhevm"],
        Monerium => "monerium-sepa" | ["monerium", "eure"],
        GnosisVpn => "gnosis-vpn-hopr" | ["gnosis-vpn", "gnosisvpn", "hopr"],
        HardwareCustody => "native-signer-defi" | [
            "hardware",
            "hardware-custody",
            "native-signer",
            "signer",
            "defi",
            "allowances",
            "safe"
        ],
    }
}

sub_route_enum! {
    #[derive(PartialOrd, Ord)]
    pub enum WorkSubRoute {
        Overview => "overview" | ["work", "local-work", "localwork"],
        Darkbloom => "darkbloom",
        Antseed => "antseed",
        Malibu => "malibu",
        Taskmarket => "taskmarket",
        Poidh => "poidh",
        Arkhai => "arkhai" | ["arkhai-scm"],
        Yukon => "yukon",
        Bio => "bio" | ["molecule", "bio-molecule"],
        Pearl => "pearl",
        Imd => "imd",
        Visa => "visa" | ["visa-cli"],
    }
}

sub_route_enum! {
    /// Note: `Companion` canonically maps to `"mobile"` to match `RegentsSlug::from_slug`.
    pub enum RegentsSubRoute {
        Gallery => "gallery" | ["all-apps", "all_apps"],
        Today => "today" | ["activity", "overview"],
        Keyfleet => "keyfleet",
        Patchbay => "patchbay",
        Siwa => "siwa",
        Autolaunch => "autolaunch",
        Techtree => "techtree",
        Chainagent => "chainagent",
        Defend => "defend",
        Protocol => "protocol",
        Companion => "mobile" | ["companion", "pairing", "phone"],
    }
}

sub_route_enum! {
    pub enum SettingsSubRoute {
        General => "general" | ["preferences", "security", "updates"],
        RemoteHosts => "remote-hosts" | ["remotehosts", "hosts"],
        Interface => "interface" | ["appearance"],
        Themes => "themes" | ["theme"],
        Shortcuts => "shortcuts" | ["hotkeys"],
        Notifications => "notifications" | ["alerts"],
        StatusAndProofs => "status-proofs" | ["status", "status-and-proofs", "trust-proofs", "proofs"],
        Advanced => "advanced" | ["spend", "port"],
        Developer => "developer" | ["dev", "migration", "chrome", "break-ui"],
        Feedback => "feedback" | ["support", "bug"],
    }
}

impl CloakDestination {
    pub fn chat(item_id: Option<impl Into<String>>) -> Self {
        Self::Chat {
            item_id: item_id.and_then(|s| normalize_item_id(s.into())),
        }
    }

    pub const fn work(sub: WorkSubRoute) -> Self {
        Self::Work { sub, item_id: None }
    }

    pub fn work_item(sub: WorkSubRoute, item_id: impl Into<String>) -> Self {
        Self::Work {
            sub,
            item_id: normalize_item_id(item_id.into()),
        }
    }

    pub const fn regents(sub: RegentsSubRoute) -> Self {
        Self::Regents { sub, item_id: None }
    }

    pub fn regents_item(sub: RegentsSubRoute, item_id: impl Into<String>) -> Self {
        Self::Regents {
            sub,
            item_id: normalize_item_id(item_id.into()),
        }
    }

    pub fn item_id(&self) -> Option<&str> {
        match self {
            Self::Chat { item_id } | Self::Work { item_id, .. } | Self::Regents { item_id, .. } => {
                item_id.as_deref()
            }
            _ => None,
        }
    }

    /// Maps each of the 6 Apps Radial Command Wheel sectors to its default typed destination.
    pub const fn from_wheel_sector(sector: WheelSector) -> Self {
        match sector {
            WheelSector::Ask => Self::Chat { item_id: None },
            WheelSector::Local => Self::Local {
                sub: LocalSubRoute::Models,
            },
            WheelSector::Cloud => Self::Cloud {
                sub: CloudSubRoute::Overview,
            },
            WheelSector::Private => Self::PrivateFunds {
                sub: PrivateFundsSubRoute::Overview,
            },
            WheelSector::Work => Self::work(WorkSubRoute::Overview),
            WheelSector::Regents => Self::regents(RegentsSubRoute::Gallery),
        }
    }

    /// Maps a Command Wheel navigation action ID into its lossless typed destination.
    /// Returns `None` for non-navigation shell commands (`quickBar`, `newLocalChat`,
    /// `newCloudChat`, `togglePauseApps`, `scrubClipboard`, profile switches, `lockNow`, etc.).
    /// Use [`ShellCommand::from_wheel_action`] to parse every Command Wheel action cleanly.
    pub fn from_wheel_action(action_id: &str) -> Option<Self> {
        let norm = action_id.trim().to_ascii_lowercase();
        let local = |sub| Some(Self::Local { sub });
        let cloud = |sub| Some(Self::Cloud { sub });
        let apps = |sub| Some(Self::Apps { sub });
        let settings = |sub| Some(Self::Settings { sub });
        let private = |sub| Some(Self::PrivateFunds { sub });
        match norm.as_str() {
            "openchat" | "open_chat" | "open-chat" | "chat" => Some(Self::Chat { item_id: None }),
            "voice_note" | "voicenote" | "local_voice_notes" | "localvoicenotes"
            | "local_translate" | "localtranslate" => local(LocalSubRoute::Voice),
            "local_models" | "localmodels" => local(LocalSubRoute::Models),
            "local_files" | "localfiles" | "local_library" | "locallibrary" => {
                local(LocalSubRoute::Files)
            }
            "local_notebooks" | "localnotebooks" => local(LocalSubRoute::Notebooks),
            "local_memory" | "localmemory" => local(LocalSubRoute::MemoryProjects),
            "local_swarm" | "localswarm" => local(LocalSubRoute::Swarm),
            "local_profile" | "localprofile" | "local_ai_profile" | "localaiprofile"
            | "local-ai-profile" => local(LocalSubRoute::AiProfile),
            "local_secrets" | "localsecrets" => local(LocalSubRoute::SecretsBroker),
            "cloud_overview" | "cloudoverview" | "cloud_providers" | "cloudproviders"
            | "cloud_ai" | "cloudai" => cloud(CloudSubRoute::Overview),
            "cloud_zkapi" | "cloudzkapi" => cloud(CloudSubRoute::ZkApi),
            "cloud_near" | "cloudnear" => cloud(CloudSubRoute::Near),
            "cloud_venice" | "cloudvenice" => cloud(CloudSubRoute::Venice),
            "connectedapps" | "connected_apps" | "externalapps" | "external_apps" => {
                apps(AppsSubRoute::AppsAndRules)
            }
            "agenthome" | "agent_home" => apps(AppsSubRoute::AgentHome),
            "liveactivity" | "live_activity" => apps(AppsSubRoute::LiveActivity),
            "trustproofs" | "trust_proofs" | "statusproofs" | "status_proofs" => {
                settings(SettingsSubRoute::StatusAndProofs)
            }
            "settings" => settings(SettingsSubRoute::General),
            "private_wallet" | "privatewallet" => private(PrivateFundsSubRoute::Overview),
            "private_ppv2" | "privateppv2" => private(PrivateFundsSubRoute::PrivacyPools),
            "private_railgun" | "privaterailgun" => private(PrivateFundsSubRoute::Railgun),
            "private_zcash" | "privatezcash" => private(PrivateFundsSubRoute::Zcash),
            "work_overview" | "workoverview" | "all_work" | "allwork" => {
                Some(Self::work(WorkSubRoute::Overview))
            }
            "work_taskmarket" => Some(Self::work(WorkSubRoute::Taskmarket)),
            "work_arkhai" => Some(Self::work(WorkSubRoute::Arkhai)),
            "work_yukon" => Some(Self::work(WorkSubRoute::Yukon)),
            "work_bio" => Some(Self::work(WorkSubRoute::Bio)),
            "regents_home" | "regentshome" | "all_apps" | "allapps" => {
                Some(Self::regents(RegentsSubRoute::Gallery))
            }
            "regents_today" | "regentstoday" => Some(Self::regents(RegentsSubRoute::Today)),
            "regents_keyfleet" => Some(Self::regents(RegentsSubRoute::Keyfleet)),
            "regents_patchbay" => Some(Self::regents(RegentsSubRoute::Patchbay)),
            "regents_pairing" => Some(Self::regents(RegentsSubRoute::Companion)),
            _ => {
                let (prefix, slug) = norm.split_once(':')?;
                let slug = slug.trim();
                match prefix {
                    "workapp" | "work_app" => {
                        let alias = if slug == "arkhai scm" { "arkhai" } else { slug };
                        WorkSubRoute::from_alias(alias).map(Self::work)
                    }
                    "regentsapp" | "regents_app" => {
                        RegentsSubRoute::from_alias(slug).map(Self::regents)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Parses a `cloak://` or `cloak-dev://` URL into a lossless typed destination without
    /// echoing query secrets.
    pub fn parse_cloak_url(raw: &str) -> Result<Self, String> {
        let rest = strip_and_validate_cloak_url(raw)?;
        let raw_parts: Vec<_> = cloak_route_parts(rest).collect();
        let part = |index: usize| raw_parts.get(index).map(|s| s.to_ascii_lowercase());
        let host = part(0).unwrap_or_default();
        let sub = part(1);
        let slug = sub.as_deref().unwrap_or_default();
        let nested_slug = |root: &str| if host == root { slug } else { host.as_str() };
        let tail_item = |start: usize| {
            raw_parts
                .get(start..)
                .and_then(|tail| normalize_item_id(tail.join("/")))
        };

        match host.as_str() {
            "" | "chat" => Ok(Self::Chat {
                item_id: tail_item(1),
            }),
            "help" | "guide" => {
                let page_key =
                    (raw_parts.len() > 1).then(|| raw_parts[1..].join("/").to_ascii_lowercase());
                let anchor = rest
                    .split_once('#')
                    .and_then(|(_, frag)| normalize_item_id(frag.to_owned()));
                Ok(Self::Help { page_key, anchor })
            }
            "wheel" | "command-wheel" => {
                let target = sub.as_deref().unwrap_or("ask");
                WheelSector::from_slug(target)
                    .map(Self::from_wheel_sector)
                    .or_else(|| Self::from_wheel_action(target))
                    .ok_or_else(|| format!("Unsupported command wheel target '{target}'."))
            }
            "local" => Ok(Self::Local {
                sub: LocalSubRoute::from_alias(sub.as_deref().unwrap_or("models"))
                    .unwrap_or(LocalSubRoute::Overview),
            }),
            "cloud" | "credits" if slug == "local" => Ok(Self::Local {
                sub: LocalSubRoute::Models,
            }),
            "cloud" | "credits" => Ok(Self::Cloud {
                sub: CloudSubRoute::from_alias(slug).unwrap_or(CloudSubRoute::Overview),
            }),
            "apps" | "agent-home" | "agenthome" | "proposals" | "activity" | "permissions" => {
                Ok(Self::Apps {
                    sub: AppsSubRoute::from_alias(nested_slug("apps"))
                        .unwrap_or(AppsSubRoute::AppsAndRules),
                })
            }
            "private-funds" | "privatefunds" | "shieldedwallet" | "private" => {
                Ok(Self::PrivateFunds {
                    sub: PrivateFundsSubRoute::from_alias(slug)
                        .unwrap_or(PrivateFundsSubRoute::Overview),
                })
            }
            "work" | "local-work" | "localwork" => Ok(Self::Work {
                sub: WorkSubRoute::from_alias(slug).unwrap_or(WorkSubRoute::Overview),
                item_id: tail_item(2),
            }),
            "regents" => Ok(Self::Regents {
                sub: RegentsSubRoute::from_alias(slug).unwrap_or(RegentsSubRoute::Gallery),
                item_id: tail_item(2),
            }),
            "settings" | "updates" | "status" | "trust-proofs" | "advanced" | "feedback"
            | "themes" | "shortcuts" | "notifications" | "remote-hosts" | "developer" => {
                Ok(Self::Settings {
                    sub: SettingsSubRoute::from_alias(nested_slug("settings"))
                        .unwrap_or(SettingsSubRoute::General),
                })
            }
            "oauth"
                if raw_parts.len() == 3
                    && matches!(slug, "orbio" | "monerium" | "openrouter")
                    && part(2).as_deref() == Some("callback") =>
            {
                Ok(Self::OAuthCallbackRedacted {
                    provider: slug.into(),
                })
            }
            // Top-level work integration routes (`cloak://taskmarket/<id>`, `cloak://arkhai/<id>`, ...)
            // Checked before Cloud for `pearl`, after explicit `malibu` Cloud precedence below.
            "taskmarket" | "arkhai" | "arkhai-scm" | "antseed" | "darkbloom" | "yukon"
            | "pearl" | "poidh" | "imd" | "bio" | "molecule" | "visa" | "visa-cli" => {
                let parsed = WorkSubRoute::from_alias(&host).unwrap_or(WorkSubRoute::Overview);
                Ok(Self::Work {
                    sub: parsed,
                    item_id: tail_item(1),
                })
            }
            other => {
                // Top-level aliases across Local (all 17), Cloud (21 routes), Private Funds (11 rails),
                // and Regents (11 slugs), excluding ambiguous generic words.
                if !matches!(other, "overview" | "summary" | "activity" | "default") {
                    if let Some(sub) = LocalSubRoute::from_alias(other) {
                        return Ok(Self::Local { sub });
                    }
                    if let Some(sub) = CloudSubRoute::from_alias(other) {
                        return Ok(Self::Cloud { sub });
                    }
                    if let Some(sub) = PrivateFundsSubRoute::from_alias(other) {
                        return Ok(Self::PrivateFunds { sub });
                    }
                    if let Some(sub) = RegentsSubRoute::from_alias(other) {
                        return Ok(Self::Regents {
                            sub,
                            item_id: tail_item(1),
                        });
                    }
                }
                Err("Unsupported deep link route.".into())
            }
        }
    }
}

fn normalize_item_id(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransientSurfaceKind {
    TrayPanel,
    QuickBar,
    CommandWheel,
    TripwireHud,
    PermissionHud,
    ExternalBrowserConfirm,
    PopOutChat,
}

impl TransientSurfaceKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TrayPanel => "Tray Panel",
            Self::QuickBar => "Quick Bar",
            Self::CommandWheel => "Command Wheel",
            Self::TripwireHud => "Tripwire HUD",
            Self::PermissionHud => "Permission HUD",
            Self::ExternalBrowserConfirm => "External Browser Confirm",
            Self::PopOutChat => "Pop-Out Chat",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedWindowSlot {
    pub kind: TransientSurfaceKind,
    pub handle_allocated: bool,
    pub visible: bool,
    pub alloc_count: u64,
    pub reuse_count: u64,
    pub hide_purge_count: u64,
    pub visibility_generation: u64,
    pub has_sensitive_state: bool,
}

/// Caches transient GPUI window handles to prevent bare-window Metal cycle leaks while
/// unconditionally purging sensitive state and advancing `visibility_generation` on hide/lock.
#[derive(Debug, Default, Clone)]
pub struct TransientWindowManager {
    slots: BTreeMap<TransientSurfaceKind, CachedWindowSlot>,
}

impl TransientWindowManager {
    pub fn show(&mut self, kind: TransientSurfaceKind, has_sensitive_state: bool) -> u64 {
        let slot = self.slots.entry(kind).or_insert_with(|| CachedWindowSlot {
            kind,
            handle_allocated: false,
            visible: false,
            alloc_count: 0,
            reuse_count: 0,
            hide_purge_count: 0,
            visibility_generation: 0,
            has_sensitive_state: false,
        });
        if !slot.handle_allocated {
            slot.handle_allocated = true;
            slot.alloc_count = slot.alloc_count.saturating_add(1);
        } else {
            slot.reuse_count = slot.reuse_count.saturating_add(1);
        }
        slot.visible = true;
        slot.has_sensitive_state = has_sensitive_state;
        slot.visibility_generation = slot.visibility_generation.saturating_add(1);
        slot.visibility_generation
    }

    pub fn hide(&mut self, kind: TransientSurfaceKind, expected_gen: Option<u64>) -> bool {
        let Some(slot) = self.slots.get_mut(&kind) else {
            return false;
        };
        if let Some(exp) = expected_gen
            && slot.visibility_generation != exp
        {
            return false;
        }
        let was_active = slot.visible || slot.has_sensitive_state;
        slot.visible = false;
        slot.has_sensitive_state = false;
        if was_active {
            slot.hide_purge_count = slot.hide_purge_count.saturating_add(1);
            slot.visibility_generation = slot.visibility_generation.saturating_add(1);
        }
        was_active
    }

    pub fn hide_all_for_lock(&mut self) -> usize {
        let mut purged = 0;
        for slot in self.slots.values_mut() {
            if slot.visible || slot.has_sensitive_state {
                purged += 1;
                slot.hide_purge_count = slot.hide_purge_count.saturating_add(1);
            }
            slot.visible = false;
            slot.has_sensitive_state = false;
            slot.visibility_generation = slot.visibility_generation.saturating_add(1);
        }
        purged
    }

    pub fn slot(&self, kind: TransientSurfaceKind) -> Option<&CachedWindowSlot> {
        self.slots.get(&kind)
    }

    pub fn all_slots(&self) -> Vec<CachedWindowSlot> {
        self.slots.values().cloned().collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChromeTone {
    Ready,
    Attention,
    Working,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoorStatusKind {
    Open,
    Closed,
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncognitoHeroState {
    pub is_on: bool,
    pub status_label: String,
    pub tone: ChromeTone,
    /// Full non-truncated loopback address (`localhost:<port>`).
    pub host_display: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalModelTraySlot {
    Loading { name: String },
    Loaded { name: String, detail: String },
    EmptyNeedsFirstModel,
    IdleHidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayPanelInput {
    pub door_paused: bool,
    pub door_status: DoorStatusKind,
    pub port: u16,
    pub tor_running: bool,
    pub tor_starting: bool,
    pub needs_attention: bool,
    pub live_grant_count: usize,
    pub offline_session_enforced: bool,
    pub pending_proposals: usize,
    pub local_model: LocalModelTraySlot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPanelModel {
    pub hero: IncognitoHeroState,
    pub external_apps_pill: Option<(String, ChromeTone)>,
    pub local_model: LocalModelTraySlot,
    pub offline_session_enforced: bool,
    pub pending_proposals: usize,
}

impl TrayPanelModel {
    pub fn build(input: TrayPanelInput) -> Self {
        let host_display = format!("localhost:{}", input.port);
        let (is_on, status_label, tone) = if input.door_paused {
            (false, "Paused".into(), ChromeTone::Attention)
        } else if let DoorStatusKind::Refused(detail) = input.door_status {
            (true, detail, ChromeTone::Attention)
        } else if input.needs_attention {
            (true, "Needs attention".into(), ChromeTone::Attention)
        } else if input.tor_starting {
            (true, "Starting Tor…".into(), ChromeTone::Working)
        } else if matches!(input.door_status, DoorStatusKind::Open) {
            (
                true,
                if input.tor_running { "On · Tor" } else { "On" }.into(),
                ChromeTone::Ready,
            )
        } else {
            (true, "Standby".into(), ChromeTone::Off)
        };
        let external_apps_pill = (!input.door_paused && input.live_grant_count > 0).then(|| {
            let lbl = if input.live_grant_count == 1 {
                "1 grant".into()
            } else {
                format!("{} grants", input.live_grant_count)
            };
            (lbl, ChromeTone::Ready)
        });
        Self {
            hero: IncognitoHeroState {
                is_on,
                status_label,
                tone,
                host_display,
            },
            external_apps_pill,
            local_model: input.local_model,
            offline_session_enforced: input.offline_session_enforced,
            pending_proposals: input.pending_proposals,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickBarModel {
    pub visible: bool,
    pub draft: String,
    pub selected_route: String,
    pub include_clipboard_opt_in: bool,
    pub visibility_generation: u64,
}

impl Default for QuickBarModel {
    fn default() -> Self {
        Self {
            visible: false,
            draft: String::new(),
            selected_route: "local".into(),
            include_clipboard_opt_in: false,
            visibility_generation: 0,
        }
    }
}

impl QuickBarModel {
    pub const fn allowed_routes(
        profile: ShellSecurityProfile,
        offline: bool,
    ) -> &'static [&'static str] {
        if offline {
            return &["local"];
        }
        match profile {
            ShellSecurityProfile::LocalOnly => &["local"],
            ShellSecurityProfile::AnonCloud => &["local", "zkapi"],
            ShellSecurityProfile::PrivateCloud => &["local", "zkapi", "near"],
        }
    }

    pub fn route_allowed(route: &str, profile: ShellSecurityProfile, offline: bool) -> bool {
        Self::allowed_routes(profile, offline).contains(&route)
    }

    pub fn clamp_route(&mut self, profile_wire: &str, offline: bool) {
        let profile = ShellSecurityProfile::from_alias(profile_wire)
            .unwrap_or(ShellSecurityProfile::LocalOnly);
        if !Self::route_allowed(&self.selected_route, profile, offline) {
            self.selected_route = "local".into();
        }
    }

    pub fn open(&mut self, mgr: &mut TransientWindowManager, profile_wire: &str, offline: bool) {
        self.clamp_route(profile_wire, offline);
        self.visibility_generation =
            mgr.show(TransientSurfaceKind::QuickBar, !self.draft.is_empty());
        self.visible = true;
    }

    pub fn dismiss_and_purge(&mut self, mgr: &mut TransientWindowManager) {
        self.draft.clear();
        self.include_clipboard_opt_in = false;
        self.visible = false;
        mgr.hide(
            TransientSurfaceKind::QuickBar,
            Some(self.visibility_generation),
        );
    }
}

/// Semantic accent tint matching `0.11.5` `CommandWheelTint` (macOS Swift & Windows/Linux TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelTint {
    None,
    Accent,
    Green,
    Amber,
    Purple,
}

/// Host platform selector for platform-accurate Command Wheel copy and Local ring-2 slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelPlatform {
    MacOs,
    Windows,
    Linux,
}

impl WheelPlatform {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::Linux
        }
    }

    pub const fn device_noun(self) -> &'static str {
        match self {
            Self::MacOs => "Mac",
            Self::Windows => "PC",
            Self::Linux => "device",
        }
    }
}

/// 6 operational sectors of Cloak's Apps Radial Command Wheel (`0.11.5` parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelSector {
    Ask,
    Local,
    Cloud,
    Private,
    Work,
    Regents,
}

impl WheelSector {
    pub const ALL: [Self; 6] = [
        Self::Ask,
        Self::Local,
        Self::Cloud,
        Self::Private,
        Self::Work,
        Self::Regents,
    ];

    const fn labels(self) -> (&'static str, &'static str, char) {
        match self {
            Self::Ask => ("ask", "Ask", 'a'),
            Self::Local => ("local", "Local", 'l'),
            Self::Cloud => ("cloud", "Cloud", 'c'),
            Self::Private => ("private", "Private", 'p'),
            Self::Work => ("work", "Work", 'w'),
            Self::Regents => ("regents", "Regents", 'r'),
        }
    }

    pub const fn slug(self) -> &'static str {
        self.labels().0
    }

    pub const fn title(self) -> &'static str {
        self.labels().1
    }

    pub const fn mnemonic(self) -> char {
        self.labels().2
    }

    pub fn from_mnemonic(ch: char) -> Option<Self> {
        let mnemonic = ch.to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|sector| sector.mnemonic() == mnemonic)
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sector| sector.slug() == slug)
    }

    pub const fn uses_regents_logo(self) -> bool {
        matches!(self, Self::Regents)
    }

    pub const fn center_degrees(self) -> f64 {
        match self {
            Self::Ask => -90.0,
            Self::Local => -30.0,
            Self::Cloud => 30.0,
            Self::Private => 90.0,
            Self::Work => 150.0,
            Self::Regents => -150.0,
        }
    }

    pub fn ring1_range_degrees(self) -> (f64, f64) {
        let half = RadialCommandWheelGeometry::RING1_SECTOR_SPAN_DEGREES / 2.0;
        (self.center_degrees() - half, self.center_degrees() + half)
    }

    pub fn stepped(self, delta: isize) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        let n = Self::ALL.len() as isize;
        Self::ALL[(((idx + delta) % n + n) % n) as usize]
    }
}

/// Ring-1 display metadata for a single Command Wheel sector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WheelSectorState {
    pub sector: WheelSector,
    pub subtitle: String,
    pub badge_tint: WheelTint,
    pub badge_count: usize,
    pub primary_action_id: String,
    pub primary_command: ShellCommand,
    pub is_hidden_in_sidebar: bool,
}

/// Ring-2 display metadata & typed command for a single Command Wheel wedge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WheelActionItem {
    pub id: String,
    pub sector: WheelSector,
    pub command: ShellCommand,
    pub title: String,
    pub detail: Option<String>,
    pub is_active: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

/// Curated Work or Regents integration surfaced inside Ring 2 (pinned first, max 4 slots).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WheelAppDescriptor {
    pub slug: String,
    pub title: String,
    pub detail: String,
    pub is_pinned: bool,
}

/// Live inputs used to construct an immutable `0.11.5` `RadialCommandWheelSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandWheelContext {
    pub profile: ShellSecurityProfile,
    pub offline_session_enforced: bool,
    pub local_ready: bool,
    pub connected_apps_count: usize,
    pub apps_paused: bool,
    pub pending_proposals_count: usize,
    pub balance_summary: Option<String>,
    pub platform: WheelPlatform,
    pub local_visible: bool,
    pub cloud_visible: bool,
    pub private_visible: bool,
    pub work_visible: bool,
    pub regents_visible: bool,
    pub pinned_sphere_apps: BTreeSet<String>,
    pub darkbloom_available: bool,
}

impl Default for CommandWheelContext {
    fn default() -> Self {
        let platform = WheelPlatform::current();
        Self {
            profile: ShellSecurityProfile::PrivateCloud,
            offline_session_enforced: false,
            local_ready: true,
            connected_apps_count: 0,
            apps_paused: false,
            pending_proposals_count: 0,
            balance_summary: None,
            platform,
            local_visible: true,
            cloud_visible: true,
            private_visible: true,
            work_visible: true,
            regents_visible: true,
            pinned_sphere_apps: BTreeSet::new(),
            darkbloom_available: platform == WheelPlatform::MacOs,
        }
    }
}

impl CommandWheelContext {
    /// Applies Settings -> Interface `hidden_spheres` IDs (`"sphere-local"`, etc.).
    pub fn with_hidden_spheres(mut self, hidden: &BTreeSet<String>) -> Self {
        self.local_visible = !hidden.contains("sphere-local");
        self.cloud_visible = !hidden.contains("sphere-cloud");
        self.private_visible = !hidden.contains("sphere-private-funds");
        self.work_visible = !hidden.contains("sphere-work");
        self.regents_visible = !hidden.contains("sphere-regents");
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadialCommandWheelSnapshot {
    pub hub_title: String,
    pub hub_subtitle: String,
    pub hub_tint: WheelTint,
    pub offline_session_enforced: bool,
    pub sector_states: BTreeMap<WheelSector, WheelSectorState>,
    pub sectors: BTreeMap<WheelSector, Vec<WheelActionItem>>,
}

const WORK_CATALOG_MAC: &[(&str, &str, &str)] = &[
    ("taskmarket", "Taskmarket", "Verifiable USDC agent tasks"),
    ("yukon", "Yukon", "Benchmarks & leaderboards"),
    ("bio", "Bio", "Bio Protocol & BioEmu2-MLX"),
    ("pearl", "Pearl", "Prepaid USD & EU inference"),
    ("poidh", "POIDH", "On-chain proof bounties"),
    ("arkhai", "Arkhai", "GPU escrow & quotes"),
    ("malibu", "Malibu", "Host Apple Silicon MLX"),
    ("antseed", "Antseed", "P2P compute marketplace"),
    ("imd", "IMD", "Swarm workers & jobs"),
];

const WORK_CATALOG_DESKTOP: &[(&str, &str, &str)] = &[
    ("taskmarket", "Taskmarket", "Verifiable USDC agent tasks"),
    ("yukon", "Yukon", "Benchmarks & leaderboards"),
    ("arkhai", "Arkhai", "GPU escrow & quotes"),
    ("antseed", "Antseed", "P2P compute marketplace"),
    ("bio", "Bio", "Bio Protocol & notebooks"),
    ("pearl", "Pearl", "Prepaid USD & EU inference"),
    ("poidh", "POIDH", "On-chain proof bounties"),
    ("malibu", "Malibu", "Apple Silicon pool"),
    ("imd", "IMD", "Swarm workers & jobs"),
];

const REGENTS_CATALOG: &[(&str, &str, &str)] = &[
    ("keyfleet", "Keyfleet", "Rooms & shared notebooks"),
    ("patchbay", "Patchbay", "Agent updates & threads"),
    ("siwa", "SIWA", "Agent identity & keys"),
    ("autolaunch", "Autolaunch", "Read-only launch telemetry"),
    ("techtree", "Techtree", "Research graph & claims"),
    ("chainagent", "ChainAgent", "On-chain agent workflows"),
    ("defend", "Defend", "Security checks & defense"),
    ("protocol", "Protocol", "Regents protocol registry"),
    ("mobile", "Mobile", "iOS & Android Companion"),
];

fn select_wheel_apps(
    catalog: &[(&str, &str, &str)],
    is_pinned: impl Fn(&str) -> bool,
) -> Vec<WheelAppDescriptor> {
    let mut ordered: Vec<_> = catalog
        .iter()
        .map(|entry| (is_pinned(entry.0), entry))
        .collect();
    ordered.sort_by_key(|(pinned, _)| !pinned);
    ordered
        .into_iter()
        .take(4)
        .map(|(is_pinned, &(slug, title, detail))| WheelAppDescriptor {
            slug: slug.to_owned(),
            title: title.to_owned(),
            detail: detail.to_owned(),
            is_pinned,
        })
        .collect()
}

impl WheelSector {
    fn command(self, id: &str) -> ShellCommand {
        ShellCommand::from_wheel_action(id)
            .unwrap_or_else(|| ShellCommand::Navigate(CloakDestination::from_wheel_sector(self)))
    }

    fn item(
        self,
        id: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> WheelActionItem {
        let id = id.into();
        WheelActionItem {
            command: self.command(&id),
            id,
            sector: self,
            title: title.into(),
            detail: Some(detail.into()),
            is_active: false,
            enabled: true,
            disabled_reason: None,
        }
    }
}

impl WheelActionItem {
    fn active(mut self, active: bool) -> Self {
        self.is_active = active;
        self
    }

    fn disabled(mut self, reason: Option<&str>) -> Self {
        self.enabled = reason.is_none();
        self.disabled_reason = reason.map(str::to_owned);
        self
    }
}

fn make_sector_state(
    sector: WheelSector,
    subtitle: impl Into<String>,
    primary_action_id: &str,
    badge_tint: WheelTint,
    badge_count: usize,
    is_hidden_in_sidebar: bool,
) -> (WheelSector, WheelSectorState) {
    (
        sector,
        WheelSectorState {
            sector,
            subtitle: subtitle.into(),
            badge_tint,
            badge_count,
            primary_action_id: primary_action_id.to_owned(),
            primary_command: sector.command(primary_action_id),
            is_hidden_in_sidebar,
        },
    )
}

impl RadialCommandWheelSnapshot {
    pub fn item(&self, sector: WheelSector, slice_index: usize) -> Option<&WheelActionItem> {
        self.sectors.get(&sector)?.get(slice_index)
    }

    pub fn slice_count(&self, sector: WheelSector) -> usize {
        self.sectors.get(&sector).map_or(1, |v| v.len().max(1))
    }

    pub fn find_item(&self, id: &str) -> Option<&WheelActionItem> {
        self.sectors
            .values()
            .flat_map(|v| v.iter())
            .find(|item| item.id == id)
    }

    pub fn sector_state(&self, sector: WheelSector) -> Option<&WheelSectorState> {
        self.sector_states.get(&sector)
    }

    /// Selects up to 4 pinned-first Work integrations beside `All Work` (`Darkbloom` availability gated).
    pub fn select_work_apps(
        pinned_keys: &BTreeSet<String>,
        darkbloom_available: bool,
        platform: WheelPlatform,
    ) -> Vec<WheelAppDescriptor> {
        let (base, db_detail) = match platform {
            WheelPlatform::MacOs => (WORK_CATALOG_MAC, "Serve idle Mac compute"),
            WheelPlatform::Windows | WheelPlatform::Linux => {
                (WORK_CATALOG_DESKTOP, "Serve idle compute")
            }
        };
        let mut catalog = Vec::with_capacity(base.len() + 1);
        if darkbloom_available {
            catalog.push(("darkbloom", "Darkbloom", db_detail));
        }
        catalog.extend_from_slice(base);
        select_wheel_apps(&catalog, |slug| {
            pinned_keys.contains(&format!("work.{slug}"))
                || (slug == "arkhai" && pinned_keys.contains("work.arkhai scm"))
        })
    }

    /// Selects up to 4 pinned-first Regents integrations beside `All Apps`.
    pub fn select_regents_apps(pinned_keys: &BTreeSet<String>) -> Vec<WheelAppDescriptor> {
        select_wheel_apps(REGENTS_CATALOG, |slug| {
            pinned_keys.contains(&format!("regents.{slug}"))
        })
    }

    /// Builds the `0.11.5`-parity 6-sector 2-ring Radial Command Wheel snapshot.
    pub fn build(ctx: &CommandWheelContext) -> Self {
        use WheelSector::{Ask, Cloud, Local, Private, Regents, Work};

        let offline = ctx.offline_session_enforced;
        let effective = if offline {
            ShellSecurityProfile::LocalOnly
        } else {
            ctx.profile
        };
        let cloud_allowed = effective.allows_any_cloud();
        let (hub_title, hub_tint) = match effective {
            _ if offline => ("Offline", WheelTint::Amber),
            ShellSecurityProfile::LocalOnly => ("Local only", WheelTint::Green),
            ShellSecurityProfile::AnonCloud => ("Anon only", WheelTint::Purple),
            ShellSecurityProfile::PrivateCloud => ("All modes", WheelTint::Accent),
        };
        let balance = ctx.balance_summary.as_deref().filter(|_| cloud_allowed);
        let app_part = if ctx.apps_paused {
            "Apps paused".to_owned()
        } else if ctx.connected_apps_count == 1 {
            "1 app".to_owned()
        } else if ctx.connected_apps_count > 1 {
            format!("{} apps", ctx.connected_apps_count)
        } else if ctx.local_ready {
            "Local ready".to_owned()
        } else {
            "Ready".to_owned()
        };
        let hub_subtitle = if let Some(bal) = balance {
            format!("{app_part} · {bal}")
        } else if ctx.local_ready && ctx.connected_apps_count > 0 && !ctx.apps_paused {
            format!("Local ready · {app_part}")
        } else {
            app_part
        };

        let hidden = |visible: bool| (!visible).then_some("Hidden in Sidebar");
        let offline_reason = offline.then_some("Off in Offline Session");
        let cloud_blocked_reason =
            offline_reason.or((!cloud_allowed).then_some("Off in Local only"));
        let local_chat_detail = if ctx.local_ready {
            format!("Free · on this {}", ctx.platform.device_noun())
        } else {
            "Choose a local model".into()
        };
        let cloud_chat_detail = if effective == ShellSecurityProfile::AnonCloud {
            "Anon Inference via Tor"
        } else {
            "Private cloud chat"
        };
        let ask_items = vec![
            Ask.item("quickBar", "Quick Bar", "Ask Cloak anywhere"),
            Ask.item("newLocalChat", "Local Chat", local_chat_detail)
                .active(ctx.local_ready),
            Ask.item("newCloudChat", "Cloud Chat", cloud_chat_detail)
                .disabled(cloud_blocked_reason),
            Ask.item("openChat", "Open Chat", "Resume active thread"),
            Ask.item("settings", "Settings", "Preferences, Tor & hotkeys"),
        ];

        let local = |id, title, detail| {
            Local
                .item(id, title, detail)
                .disabled(hidden(ctx.local_visible))
        };
        let model_detail = if ctx.local_ready {
            "Installed & ready"
        } else {
            "Download local models"
        };
        let mut local_items = vec![
            local("localModels", "Models", model_detail).active(ctx.local_ready),
            local("localLibrary", "Files", "Search folders & Obsidian"),
        ];
        match ctx.platform {
            WheelPlatform::MacOs => local_items.extend([
                local("localNotebooks", "Notebooks", "Local Marimo notebooks"),
                local(
                    "localVoiceNotes",
                    "Voice Notes",
                    "Offline record & transcribe",
                ),
                local("localMemory", "Memory", "AI profile, memory & Swarm"),
            ]),
            WheelPlatform::Windows | WheelPlatform::Linux => {
                let (title, detail) = if ctx.platform == WheelPlatform::Linux {
                    ("Translate", "Offline translation")
                } else {
                    ("Voice & Media", "Offline voice & media")
                };
                local_items.extend([
                    local("localVoiceNotes", title, detail),
                    local("localMemory", "Memory", "AI profile, memory & projects"),
                    local("localSecrets", "Secrets & SSH", "Local secrets broker"),
                ]);
            }
        }

        let apps_detail = if ctx.connected_apps_count == 0 {
            "Wire coding agents".into()
        } else {
            format!("{} connected", ctx.connected_apps_count)
        };
        let (pause_title, pause_detail) = if ctx.apps_paused {
            ("Resume Apps", "Allow connected app traffic")
        } else {
            ("Pause Apps", "Pause all connected apps")
        };
        let pending = (ctx.pending_proposals_count > 0)
            .then(|| format!("{} awaiting review", ctx.pending_proposals_count));
        let cloud_items = vec![
            Cloud
                .item(
                    "cloudProviders",
                    "Cloud AI",
                    balance.unwrap_or("Providers & credits"),
                )
                .disabled(hidden(ctx.cloud_visible)),
            Cloud
                .item("connectedApps", "External Apps", apps_detail)
                .active(ctx.connected_apps_count > 0 && !ctx.apps_paused),
            Cloud
                .item("togglePauseApps", pause_title, pause_detail)
                .active(ctx.apps_paused),
            Cloud.item(
                "liveActivity",
                "Live Activity",
                "Requests, masks & receipts",
            ),
            Cloud
                .item(
                    "trustProofs",
                    "Trust & Proofs",
                    pending.as_deref().unwrap_or("Enclave & Tor checks"),
                )
                .active(pending.is_some()),
        ];

        let local_only_detail = if offline {
            "Offline Session active"
        } else {
            "Zero cloud traffic"
        };
        let private_items = vec![
            Private
                .item("privateWallet", "Private Wallet", "Shielded EVM & Zcash")
                .disabled(hidden(ctx.private_visible)),
            Private
                .item("profileLocalOnly", "Local Only", local_only_detail)
                .active(effective == ShellSecurityProfile::LocalOnly),
            Private
                .item("profileAnonOnly", "Anon Only", "Tor + Anon Inference")
                .active(effective == ShellSecurityProfile::AnonCloud)
                .disabled(offline_reason),
            Private
                .item("profileAllModes", "All Modes", "Local + private cloud")
                .active(effective == ShellSecurityProfile::PrivateCloud)
                .disabled(offline_reason),
            Private.item("scrubClipboard", "Scrub Clipboard", "Strip leaked keys now"),
        ];

        let app_sector = |overview: WheelActionItem,
                          apps: Vec<WheelAppDescriptor>,
                          visible: bool,
                          default_sub: &str| {
            let sector = overview.sector;
            let reason = hidden(visible);
            let pinned = apps.iter().filter(|app| app.is_pinned).count();
            let (subtitle, tint) = if let Some(reason) = reason {
                (reason.to_owned(), WheelTint::None)
            } else if pinned > 0 {
                (
                    format!("{pinned} pinned · {} apps", sector.title()),
                    WheelTint::Accent,
                )
            } else {
                (default_sub.to_owned(), WheelTint::None)
            };
            let state = make_sector_state(sector, subtitle, &overview.id, tint, 0, !visible);
            let mut items = vec![overview.disabled(reason)];
            items.extend(apps.into_iter().map(|app| {
                let id = format!("{}App:{}", sector.slug(), app.slug);
                sector
                    .item(id, app.title, app.detail)
                    .active(app.is_pinned)
                    .disabled(reason)
            }));
            (state, items)
        };
        let (work_state, work_items) = app_sector(
            Work.item("workOverview", "All Work", "Browse earning & research apps"),
            Self::select_work_apps(
                &ctx.pinned_sphere_apps,
                ctx.darkbloom_available,
                ctx.platform,
            ),
            ctx.work_visible,
            if ctx.platform == WheelPlatform::MacOs {
                "Taskmarket, Yukon, Bio & Pearl"
            } else {
                "Taskmarket, Yukon & Arkhai"
            },
        );
        let (regents_state, regents_items) = app_sector(
            Regents.item("regentsHome", "All Apps", "Regents apps & overview"),
            Self::select_regents_apps(&ctx.pinned_sphere_apps),
            ctx.regents_visible,
            "All Apps, Keyfleet, Patchbay & SIWA",
        );

        let (cloud_sub, cloud_tint) = if ctx.apps_paused {
            ("External apps paused", WheelTint::Amber)
        } else if let Some(pending) = pending.as_deref() {
            (pending, WheelTint::Amber)
        } else {
            let tint = if ctx.connected_apps_count > 0 {
                WheelTint::Green
            } else {
                WheelTint::None
            };
            (balance.unwrap_or("Cloud AI & external apps"), tint)
        };
        let local_sub = match (ctx.platform, ctx.local_ready) {
            _ if !ctx.local_visible => "Hidden in Sidebar",
            (WheelPlatform::MacOs, true) => "Models ready · files & notebooks",
            (WheelPlatform::MacOs, false) => "Models, files & notebooks",
            (_, true) => "Models ready · files & voice",
            (_, false) => "Models, files & memory",
        };
        let (private_sub, private_action) = if ctx.private_visible {
            ("Wallet, posture & scrub", "privateWallet")
        } else {
            ("Posture & clipboard scrub", "scrubClipboard")
        };

        let sector_states = BTreeMap::from([
            make_sector_state(
                Ask,
                "Quick Bar, Chat & Settings",
                "quickBar",
                WheelTint::None,
                0,
                false,
            ),
            make_sector_state(
                Local,
                local_sub,
                "localModels",
                if ctx.local_visible && ctx.local_ready {
                    WheelTint::Green
                } else {
                    WheelTint::None
                },
                0,
                !ctx.local_visible,
            ),
            make_sector_state(
                Cloud,
                cloud_sub,
                if ctx.cloud_visible {
                    "cloudProviders"
                } else {
                    "connectedApps"
                },
                cloud_tint,
                ctx.pending_proposals_count,
                !ctx.cloud_visible,
            ),
            make_sector_state(Private, private_sub, private_action, hub_tint, 0, false),
            work_state,
            regents_state,
        ]);

        let sectors = BTreeMap::from([
            (Ask, ask_items),
            (Local, local_items),
            (Cloud, cloud_items),
            (Private, private_items),
            (Work, work_items),
            (Regents, regents_items),
        ]);

        Self {
            hub_title: hub_title.to_owned(),
            hub_subtitle,
            hub_tint,
            offline_session_enforced: offline,
            sector_states,
            sectors,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelHit {
    Center,
    Ring1(WheelSector),
    Ring2(WheelSector, usize),
}

impl WheelHit {
    pub const fn active_sector(self) -> Option<WheelSector> {
        match self {
            Self::Center => None,
            Self::Ring1(sector) | Self::Ring2(sector, _) => Some(sector),
        }
    }

    pub const fn ring2_slice_index(self) -> Option<usize> {
        match self {
            Self::Ring2(_, idx) => Some(idx),
            _ => None,
        }
    }
}

/// Exact `0.11.5` 2-ring polar geometry (`504px` diameter, `60px` hub, `66..136` Ring 1,
/// `142..236` Ring 2, `8°` sector hysteresis, and bottom-hemisphere reversed reading order).
pub struct RadialCommandWheelGeometry;

impl RadialCommandWheelGeometry {
    pub const PANEL_DIAMETER: f64 = 504.0;
    pub const HUB_RADIUS: f64 = 60.0;
    pub const RING1_INNER_RADIUS: f64 = 66.0;
    pub const RING1_OUTER_RADIUS: f64 = 136.0;
    pub const RING2_INNER_RADIUS: f64 = 142.0;
    pub const RING2_OUTER_RADIUS: f64 = 236.0;
    pub const RING1_SECTOR_SPAN_DEGREES: f64 = 60.0;
    pub const RING2_SLICE_STEP_DEGREES: f64 = 34.0;
    pub const RING2_MAX_SPAN_DEGREES: f64 = 176.0;
    pub const RING2_HYSTERESIS_DEGREES: f64 = 8.0;

    pub fn ring2_span_degrees(count: usize) -> f64 {
        let n = count.max(1);
        if n == 1 {
            52.0
        } else {
            Self::RING2_MAX_SPAN_DEGREES.min((n as f64) * Self::RING2_SLICE_STEP_DEGREES)
        }
    }

    pub const fn reverses_reading_order(sector: WheelSector) -> bool {
        matches!(
            sector,
            WheelSector::Private | WheelSector::Work | WheelSector::Regents
        )
    }

    pub fn ring2_slice_angles(sector: WheelSector, count: usize) -> Vec<(f64, f64)> {
        let n = count.max(1);
        let span = Self::ring2_span_degrees(n);
        let half = span / 2.0;
        let step = span / (n as f64);
        let reverses = Self::reverses_reading_order(sector);
        (0..n)
            .map(|idx| {
                let visual_slot = if reverses { n - 1 - idx } else { idx };
                let start = sector.center_degrees() - half + (visual_slot as f64) * step;
                (start, start + step)
            })
            .collect()
    }

    pub fn ring2_slice_index(degrees: f64, sector: WheelSector, count: usize) -> usize {
        if !degrees.is_finite() {
            return 0;
        }
        let n = count.max(1);
        let span = Self::ring2_span_degrees(n);
        let half = span / 2.0;
        let clamped =
            Self::signed_delta(sector.center_degrees(), degrees).clamp(-half, half - 0.0001);
        let raw = (((clamped + half) / span) * (n as f64))
            .floor()
            .clamp(0.0, (n - 1) as f64) as usize;
        if Self::reverses_reading_order(sector) {
            n - 1 - raw
        } else {
            raw
        }
    }

    pub fn hit_test_with_counts(
        dx: f64,
        dy: f64,
        active_sector: Option<WheelSector>,
        slice_count: impl Fn(WheelSector) -> usize,
    ) -> WheelHit {
        if !dx.is_finite() || !dy.is_finite() {
            return WheelHit::Center;
        }
        let dist = dx.hypot(dy);
        if dist < Self::HUB_RADIUS {
            return WheelHit::Center;
        }
        let deg = dy.atan2(dx).to_degrees();
        if dist <= Self::RING1_OUTER_RADIUS {
            return WheelHit::Ring1(Self::sector_for_degrees(deg));
        }
        let target = match active_sector {
            Some(prev)
                if Self::signed_delta(prev.center_degrees(), deg).abs()
                    <= (Self::ring2_span_degrees(slice_count(prev)) / 2.0
                        + Self::RING2_HYSTERESIS_DEGREES) =>
            {
                prev
            }
            _ => Self::sector_for_degrees(deg),
        };
        let idx = Self::ring2_slice_index(deg, target, slice_count(target));
        WheelHit::Ring2(target, idx)
    }

    pub fn hit_test(dx: f64, dy: f64, locked: Option<WheelSector>) -> WheelHit {
        Self::hit_test_with_counts(dx, dy, locked, |_| 5)
    }

    pub fn polar_point(radius: f64, degrees: f64) -> (f64, f64) {
        let rad = degrees.to_radians();
        (radius * rad.cos(), radius * rad.sin())
    }

    pub fn sector_for_degrees(deg: f64) -> WheelSector {
        if !deg.is_finite() {
            return WheelSector::Ask;
        }
        let n = Self::norm_deg(deg);
        if (-120.0..-60.0).contains(&n) {
            WheelSector::Ask
        } else if (-60.0..0.0).contains(&n) {
            WheelSector::Local
        } else if (0.0..60.0).contains(&n) {
            WheelSector::Cloud
        } else if (60.0..120.0).contains(&n) {
            WheelSector::Private
        } else if n >= 120.0 {
            WheelSector::Work
        } else {
            WheelSector::Regents
        }
    }

    pub fn norm_deg(deg: f64) -> f64 {
        let mut v = deg % 360.0;
        if v >= 180.0 {
            v -= 360.0;
        }
        if v < -180.0 {
            v += 360.0;
        }
        if v == 0.0 { 0.0 } else { v }
    }

    pub fn signed_delta(from: f64, to: f64) -> f64 {
        Self::norm_deg(to - from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TripwireDecision {
    Block,
    ScrubAndSend,
    RerouteLocal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TripwirePrompt {
    pub id: String,
    pub app_name: String,
    pub destination: String,
    pub secret_kinds: Vec<String>,
    pub can_reroute_local: bool,
    pub remaining_ms: u64,
    pub total_ms: u64,
    pub is_preview: bool,
}

#[derive(Debug, Default, Clone)]
pub struct TripwireHudController {
    active: Option<TripwirePrompt>,
    queue: VecDeque<TripwirePrompt>,
    generation: u64,
    window_gen: Option<u64>,
}

impl TripwireHudController {
    pub fn enqueue(&mut self, prompt: TripwirePrompt, mgr: &mut TransientWindowManager) {
        if prompt.is_preview
            && (self.active.as_ref().is_some_and(|p| p.is_preview)
                || self.queue.iter().any(|p| p.is_preview))
        {
            return;
        }
        self.queue.push_back(prompt);
        if self.active.is_none() {
            self.advance(mgr);
        }
    }

    pub fn active(&self) -> Option<&TripwirePrompt> {
        self.active.as_ref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// Advances countdown timer; reaching 0 ms automatically resolves to `Block`.
    pub fn tick(
        &mut self,
        elapsed_ms: u64,
        expected_gen: u64,
        mgr: &mut TransientWindowManager,
    ) -> Option<(String, TripwireDecision)> {
        if expected_gen != self.generation {
            return None;
        }
        let expired = if let Some(cur) = self.active.as_mut() {
            cur.remaining_ms = cur.remaining_ms.saturating_sub(elapsed_ms);
            cur.remaining_ms == 0
        } else {
            false
        };
        if expired {
            self.resolve(expected_gen, TripwireDecision::Block, mgr)
        } else {
            None
        }
    }

    pub fn resolve(
        &mut self,
        expected_gen: u64,
        decision: TripwireDecision,
        mgr: &mut TransientWindowManager,
    ) -> Option<(String, TripwireDecision)> {
        if expected_gen != self.generation {
            return None;
        }
        let cur = self.active.take()?;
        let effective = if decision == TripwireDecision::RerouteLocal && !cur.can_reroute_local {
            TripwireDecision::Block
        } else {
            decision
        };
        self.advance(mgr);
        Some((cur.id, effective))
    }

    pub fn block_all_on_lock(&mut self, mgr: &mut TransientWindowManager) -> Vec<String> {
        let mut blocked = Vec::new();
        if let Some(a) = self.active.take() {
            blocked.push(a.id);
        }
        while let Some(q) = self.queue.pop_front() {
            blocked.push(q.id);
        }
        self.generation = self.generation.saturating_add(1);
        mgr.hide(TransientSurfaceKind::TripwireHud, self.window_gen.take());
        blocked
    }

    fn advance(&mut self, mgr: &mut TransientWindowManager) {
        self.generation = self.generation.saturating_add(1);
        if let Some(next) = self.queue.pop_front() {
            self.active = Some(next);
            self.window_gen = Some(mgr.show(TransientSurfaceKind::TripwireHud, true));
        } else {
            mgr.hide(TransientSurfaceKind::TripwireHud, self.window_gen.take());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionPrompt {
    pub id: String,
    pub app_name: String,
    pub tool_name: String,
    pub resource_scope: String,
}

#[derive(Debug, Default, Clone)]
pub struct PermissionHudController {
    active: Option<PermissionPrompt>,
    queue: VecDeque<PermissionPrompt>,
    generation: u64,
    window_gen: Option<u64>,
}

impl PermissionHudController {
    pub fn enqueue(&mut self, prompt: PermissionPrompt, mgr: &mut TransientWindowManager) {
        self.queue.push_back(prompt);
        if self.active.is_none() {
            self.advance(mgr);
        }
    }

    pub fn active(&self) -> Option<&PermissionPrompt> {
        self.active.as_ref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn resolve(
        &mut self,
        expected_gen: u64,
        decision: PermissionDecision,
        mgr: &mut TransientWindowManager,
    ) -> Option<(String, PermissionDecision)> {
        if expected_gen != self.generation {
            return None;
        }
        let cur = self.active.take()?;
        self.advance(mgr);
        Some((cur.id, decision))
    }

    fn advance(&mut self, mgr: &mut TransientWindowManager) {
        self.generation = self.generation.saturating_add(1);
        if let Some(next) = self.queue.pop_front() {
            self.active = Some(next);
            self.window_gen = Some(mgr.show(TransientSurfaceKind::PermissionHud, true));
        } else {
            mgr.hide(TransientSurfaceKind::PermissionHud, self.window_gen.take());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalBrowserConfirmState {
    pub url: String,
    pub host: String,
    pub open_allowed: bool,
    pub copy_only_reason: Option<String>,
}

impl ExternalBrowserConfirmState {
    pub fn prepare(raw_url: &str, offline: bool) -> Result<Self, String> {
        let trimmed = raw_url.trim();
        let has_bidi = trimmed
            .chars()
            .any(|c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'));
        if trimmed.is_empty()
            || trimmed.len() > 2048
            || trimmed.chars().any(|c| c.is_control())
            || has_bidi
        {
            return Err("Invalid or empty URL.".into());
        }
        let lower = trimmed.to_ascii_lowercase();
        let rest = if lower.starts_with("https://") {
            &trimmed[8..]
        } else if lower.starts_with("http://") {
            &trimmed[7..]
        } else {
            return Err("Only http:// and https:// web links can be opened.".into());
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
        if authority.is_empty()
            || authority.contains(char::is_whitespace)
            || authority.contains('\\')
        {
            return Err("URL is missing a valid hostname.".into());
        }
        if authority.contains('@') {
            return Err("Embedded credentials in URLs are blocked.".into());
        }
        let host_only = if let Some(inner) = authority.strip_prefix('[') {
            inner.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        if host_only.is_empty() || host_only == "." {
            return Err("URL is missing a valid hostname.".into());
        }
        Ok(Self {
            url: trimmed.to_owned(),
            host: authority.to_owned(),
            open_allowed: !offline,
            copy_only_reason: offline.then(|| {
                "Offline Session is active — copy the link instead of opening a browser.".into()
            }),
        })
    }

    pub fn clamp_for_offline(&mut self, offline: bool) {
        if offline {
            self.open_allowed = false;
            self.copy_only_reason = Some(
                "Offline Session is active — copy the link instead of opening a browser.".into(),
            );
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PopOutChatState {
    pub popped_out_thread_id: Option<String>,
    pub unsaved_thread: bool,
    pub active_stream_owner: Option<String>,
    pub visibility_generation: u64,
}

impl PopOutChatState {
    pub fn dock(&mut self, mgr: &mut TransientWindowManager) {
        if let Some(tid) = self.popped_out_thread_id.take() {
            self.active_stream_owner = Some(format!("main:{tid}"));
        }
        mgr.hide(
            TransientSurfaceKind::PopOutChat,
            Some(self.visibility_generation),
        );
    }

    pub fn close_on_lock(&mut self, mgr: &mut TransientWindowManager) {
        self.active_stream_owner = None;
        self.popped_out_thread_id = None;
        self.unsaved_thread = false;
        mgr.hide(
            TransientSurfaceKind::PopOutChat,
            Some(self.visibility_generation),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_distinguishes_commands_from_destinations() {
        assert_eq!(CloakDestination::from_wheel_action("quickBar"), None);
        assert_eq!(CloakDestination::from_wheel_action("quick_bar"), None);
        assert_eq!(CloakDestination::from_wheel_action("newLocalChat"), None);
        assert_eq!(CloakDestination::from_wheel_action("new_local_chat"), None);
        assert_eq!(CloakDestination::from_wheel_action("newCloudChat"), None);
        assert_eq!(CloakDestination::from_wheel_action("new_cloud_chat"), None);

        assert_eq!(
            ShellCommand::from_wheel_action("quickBar"),
            Some(ShellCommand::ToggleQuickBar)
        );
        assert_eq!(
            ShellCommand::from_wheel_action("newLocalChat"),
            Some(ShellCommand::NewLocalChat)
        );
        assert_eq!(
            ShellCommand::from_wheel_action("newCloudChat"),
            Some(ShellCommand::NewCloudChat)
        );
        assert_eq!(
            ShellCommand::from_wheel_action("openChat"),
            Some(ShellCommand::Navigate(CloakDestination::Chat {
                item_id: None
            }))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("settings"),
            Some(ShellCommand::Navigate(CloakDestination::Settings {
                sub: SettingsSubRoute::General
            }))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("workApp:yukon"),
            Some(ShellCommand::Navigate(CloakDestination::work(
                WorkSubRoute::Yukon
            )))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("regentsApp:keyfleet"),
            Some(ShellCommand::Navigate(CloakDestination::regents(
                RegentsSubRoute::Keyfleet
            )))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("pauseApps"),
            Some(ShellCommand::TogglePauseApps)
        );
        assert_eq!(
            ShellCommand::from_wheel_action("scrubClipboard"),
            Some(ShellCommand::ScrubClipboard)
        );
        assert_eq!(
            ShellCommand::from_wheel_action("localOnly"),
            Some(ShellCommand::SetSecurityProfile(
                ShellSecurityProfile::LocalOnly
            ))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("anonOnly"),
            Some(ShellCommand::SetSecurityProfile(
                ShellSecurityProfile::AnonCloud
            ))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("allModes"),
            Some(ShellCommand::SetSecurityProfile(
                ShellSecurityProfile::PrivateCloud
            ))
        );
        assert_eq!(
            ShellCommand::from_wheel_action("localAiProfile"),
            Some(ShellCommand::Navigate(CloakDestination::Local {
                sub: LocalSubRoute::AiProfile
            }))
        );
        assert_eq!(
            ShellCommand::parse_cloak_url("cloak://wheel/quickBar").unwrap(),
            ShellCommand::ToggleQuickBar
        );
        assert_eq!(
            ShellCommand::parse_cloak_url("cloak://wheel").unwrap(),
            ShellCommand::ToggleCommandWheel
        );
        assert!(ShellCommand::parse_cloak_url("cloak://wheel/allModes").is_err());
        assert!(ShellCommand::parse_cloak_url("cloak://wheel/localOnly").is_err());
        assert!(ShellCommand::parse_cloak_url("cloak://wheel/pauseApps").is_err());
        assert!(ShellCommand::parse_cloak_url("cloak://wheel/lockNow").is_err());
        assert!(ShellCommand::parse_cloak_url("cloak://wheel/quit").is_err());
    }

    #[test]
    fn radial_wheel_snapshot_matches_0115_platforms_pins_and_gating() {
        let mut hidden = BTreeSet::new();
        hidden.insert("sphere-work".to_owned());
        let mut pinned = BTreeSet::new();
        pinned.insert("work.poidh".to_owned());
        pinned.insert("regents.techtree".to_owned());

        let mac = RadialCommandWheelSnapshot::build(
            &CommandWheelContext {
                profile: ShellSecurityProfile::LocalOnly,
                offline_session_enforced: false,
                local_ready: true,
                connected_apps_count: 2,
                apps_paused: false,
                pending_proposals_count: 3,
                platform: WheelPlatform::MacOs,
                pinned_sphere_apps: pinned.clone(),
                darkbloom_available: true,
                ..CommandWheelContext::default()
            }
            .with_hidden_spheres(&hidden),
        );
        assert_eq!(mac.hub_title, "Local only");
        assert_eq!(mac.hub_tint, WheelTint::Green);
        assert_eq!(mac.sectors[&WheelSector::Ask].len(), 5);
        let cloud_chat = mac.find_item("newCloudChat").unwrap();
        assert!(!cloud_chat.enabled);
        assert_eq!(
            cloud_chat.disabled_reason.as_deref(),
            Some("Off in Local only")
        );
        assert!(mac.find_item("localNotebooks").is_some());
        assert_eq!(mac.sector_state(WheelSector::Cloud).unwrap().badge_count, 3);
        let work_items = &mac.sectors[&WheelSector::Work];
        assert_eq!(work_items[0].id, "workOverview");
        assert_eq!(work_items[1].id, "workApp:poidh");
        assert_eq!(work_items[2].id, "workApp:darkbloom");
        assert!(!work_items[0].enabled);
        assert_eq!(
            work_items[0].disabled_reason.as_deref(),
            Some("Hidden in Sidebar")
        );
        assert_eq!(
            mac.sectors[&WheelSector::Regents][1].id,
            "regentsApp:techtree"
        );

        let linux = RadialCommandWheelSnapshot::build(&CommandWheelContext {
            profile: ShellSecurityProfile::PrivateCloud,
            offline_session_enforced: true,
            platform: WheelPlatform::Linux,
            darkbloom_available: false,
            ..CommandWheelContext::default()
        });
        assert_eq!(linux.hub_title, "Offline");
        assert_eq!(linux.hub_tint, WheelTint::Amber);
        assert_eq!(
            linux.find_item("localVoiceNotes").unwrap().title,
            "Translate"
        );
        assert!(linux.find_item("localSecrets").is_some());
        assert!(!linux.find_item("profileAnonOnly").unwrap().enabled);
        assert!(!linux.find_item("profileAllModes").unwrap().enabled);
        assert!(linux.find_item("workApp:darkbloom").is_none());

        let win = RadialCommandWheelSnapshot::build(&CommandWheelContext {
            platform: WheelPlatform::Windows,
            ..CommandWheelContext::default()
        });
        assert_eq!(
            win.find_item("localVoiceNotes").unwrap().title,
            "Voice & Media"
        );
        assert!(win.find_item("localSecrets").is_some());

        for snap in [&mac, &linux, &win] {
            for items in snap.sectors.values() {
                for item in items {
                    assert_eq!(
                        ShellCommand::from_wheel_action(&item.id),
                        Some(item.command.clone()),
                        "wheel item '{}' must parse via ShellCommand::from_wheel_action",
                        item.id
                    );
                }
            }
            for meta in snap.sector_states.values() {
                assert_eq!(
                    ShellCommand::from_wheel_action(&meta.primary_action_id),
                    Some(meta.primary_command.clone()),
                    "primary action '{}' must parse via ShellCommand::from_wheel_action",
                    meta.primary_action_id
                );
            }
        }
    }

    #[test]
    fn radial_geometry_matches_0115_radii_hysteresis_and_hemisphere_order() {
        assert_eq!(RadialCommandWheelGeometry::PANEL_DIAMETER, 504.0);
        assert_eq!(RadialCommandWheelGeometry::HUB_RADIUS, 60.0);
        assert_eq!(RadialCommandWheelGeometry::RING1_INNER_RADIUS, 66.0);
        assert_eq!(RadialCommandWheelGeometry::RING1_OUTER_RADIUS, 136.0);
        assert_eq!(RadialCommandWheelGeometry::RING2_INNER_RADIUS, 142.0);
        assert_eq!(RadialCommandWheelGeometry::RING2_OUTER_RADIUS, 236.0);
        assert_eq!(RadialCommandWheelGeometry::ring2_span_degrees(1), 52.0);
        assert_eq!(RadialCommandWheelGeometry::ring2_span_degrees(4), 136.0);
        assert_eq!(RadialCommandWheelGeometry::ring2_span_degrees(5), 170.0);
        assert_eq!(RadialCommandWheelGeometry::ring2_span_degrees(6), 176.0);

        assert!(!RadialCommandWheelGeometry::reverses_reading_order(
            WheelSector::Ask
        ));
        assert!(RadialCommandWheelGeometry::reverses_reading_order(
            WheelSector::Private
        ));
        assert!(RadialCommandWheelGeometry::reverses_reading_order(
            WheelSector::Work
        ));
        assert!(RadialCommandWheelGeometry::reverses_reading_order(
            WheelSector::Regents
        ));

        // Top hemisphere (`Ask`, center -90°): slice 0 is left (-175°), slice 4 is right (-5°).
        let ask_angles = RadialCommandWheelGeometry::ring2_slice_angles(WheelSector::Ask, 5);
        assert!(ask_angles[0].0 < ask_angles[4].0);
        // Bottom hemisphere (`Private`, center +90°): reversed reading order puts slice 0 on right/larger deg.
        let priv_angles = RadialCommandWheelGeometry::ring2_slice_angles(WheelSector::Private, 5);
        assert!(priv_angles[0].0 > priv_angles[4].0);

        // 8° hysteresis keeps active sector `Ask` (-90°, half-span 85°, +8° = 93° from -90° -> +3°)
        let (dx, dy) = RadialCommandWheelGeometry::polar_point(180.0, 2.0);
        assert_eq!(
            RadialCommandWheelGeometry::hit_test_with_counts(dx, dy, Some(WheelSector::Ask), |_| 5),
            WheelHit::Ring2(WheelSector::Ask, 4)
        );
        // Beyond 8° hysteresis (+10° is 100° away from -90°): switches to `Cloud` (+30°).
        let (dx2, dy2) = RadialCommandWheelGeometry::polar_point(180.0, 10.0);
        assert!(matches!(
            RadialCommandWheelGeometry::hit_test_with_counts(
                dx2,
                dy2,
                Some(WheelSector::Ask),
                |_| 5
            ),
            WheelHit::Ring2(WheelSector::Cloud, _)
        ));
    }
}
