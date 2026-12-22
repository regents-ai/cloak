//! Modular `Local -> Swarm` GPUI tools backed by `cloak-pack-p2p-serving`.

#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::break_ui::{SwarmCatalogRow, swarm_rows_for_mode};
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::content_tools::read_input_trimmed;
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::models_swarm::{
    PendingSwarmTarget, SeedSetting, SwarmDownloads, SwarmGen, SwarmUiState,
    bind_swarm_window_lifecycle, catalog_notice, choice_strip, model_card, percent_u64,
    remaining_seed_budget, swarm_ui_entity,
};
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::registry::{
    LocalPage, blocked_download_reason, direct_downloads_allowed, render_inline_mode_switch_bar,
    render_virtual_or_empty, vrow_line,
};
#[cfg(feature = "pack-p2p-serving")]
use crate::spheres::local::state::{
    LocalUiState, SwarmMirrorChoice, SwarmToolsTab, SwarmTransportMode, local_ui_entity,
};
#[cfg(feature = "pack-p2p-serving")]
use crate::state::CloakSphere;
#[cfg(feature = "pack-p2p-serving")]
use crate::workspace::WorkspaceWindow;
#[cfg(feature = "pack-p2p-serving")]
use cloak_core::security_profile::SecurityProfile;
#[cfg(feature = "pack-p2p-serving")]
use cloak_desktop_service::domains::model_share::{
    CommittedInstallRecord, CrossSeedMatchedFile, DownloadTransportMode, LiveTransferStatus,
    ModelShareService, NostrFaceCatalogResponse, OPENFACE_TOR_ONION_MIRROR,
    OfflineSha256LookupResult, OpenFaceBrowseQuery, OpenFaceBrowseRow, PirateFaceHomeResponse,
    RemoteLookupStatus, SeedingPolicyConfig, SeedingPolicyPreset, SwarmInspectResult,
    SwarmPirateFaceStartInput, VerifiedServerlessPointer, is_active_transfer_phase,
    sandbox_posture_short_label,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_pack_p2p_serving::swarm::{
    format_serverless_summary, format_swarm_catalog_row_meta, nostrface_format_hint,
    nostrface_warnings, parse_include_patterns, swarm_warnings,
};
#[cfg(feature = "pack-p2p-serving")]
use cloak_ui_kit::{
    BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, MeterCard, MetricStrip, NoticeTone,
    PageHeader, PrivacyBadgeTone, Row, StatusPill, UiSurface,
};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::component::{
    VirtualListScrollHandle,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
};
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::prelude::FluentBuilder as _;
#[cfg(feature = "pack-p2p-serving")]
use gpui_kit::*;
#[cfg(feature = "pack-p2p-serving")]
use std::future::Future;
#[cfg(feature = "pack-p2p-serving")]
use std::path::PathBuf;

#[cfg(feature = "pack-p2p-serving")]
const PACK_LICENSES: &[(&str, &str)] = &[
    ("Apache-2.0", "Apache-2.0"),
    ("MIT", "MIT"),
    ("BSD-3-Clause", "BSD-3-Clause"),
    ("CC0-1.0", "CC0-1.0"),
];
#[cfg(feature = "pack-p2p-serving")]
const SEED_PRESETS: &[(SeedingPolicyPreset, &str)] = &[
    (SeedingPolicyPreset::Conservative, "Conservative"),
    (SeedingPolicyPreset::Polite, "Polite"),
    (SeedingPolicyPreset::Contributor, "Contributor"),
    (SeedingPolicyPreset::Custom, "Custom"),
];
#[cfg(feature = "pack-p2p-serving")]
const TOOL_TABS: &[(SwarmToolsTab, &str)] = &[
    (SwarmToolsTab::SeedingPolicy, "Seeding Policy"),
    (SwarmToolsTab::PackLocalDir, "Pack Local Dir"),
    (SwarmToolsTab::InspectVerify, "Inspect & Verify"),
];

#[cfg(feature = "pack-p2p-serving")]
pub(crate) fn resolve_mirror_and_tor(
    ui: &LocalUiState,
    custom_mirror: &str,
    anon_tor: bool,
) -> (Option<String>, bool) {
    match ui.swarm_mirror {
        SwarmMirrorChoice::TorOnion => (Some(OPENFACE_TOR_ONION_MIRROR.into()), true),
        SwarmMirrorChoice::CustomHttps => {
            let t = custom_mirror.trim();
            (
                (!t.is_empty()).then(|| t.to_owned()),
                anon_tor || ui.swarm_via_tor,
            )
        }
        SwarmMirrorChoice::OpenFaceCo => {
            let tor = anon_tor || ui.swarm_via_tor;
            (tor.then(|| OPENFACE_TOR_ONION_MIRROR.into()), tor)
        }
    }
}

#[cfg(feature = "pack-p2p-serving")]
pub(crate) fn set_input_text(
    input: &Option<Entity<InputState>>,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(inp) = input {
        let val = value.to_owned();
        inp.update(cx, |s, cx| s.set_value(val, window, cx));
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn mutate_seeding_policy(
    this: &mut WorkspaceWindow,
    cx: &mut Context<WorkspaceWindow>,
    f: impl FnOnce(&mut SeedingPolicyConfig),
) {
    let cap = swarm_ui_entity(&this.window_id, cx).update(cx, |sw, cx| {
        let cfg = sw
            .seeding_policy
            .get_or_insert_with(SeedingPolicyConfig::default);
        f(cfg);
        cx.notify();
        (cfg.upload_cap_bps / 1024).clamp(64, 262_144) as u32
    });
    this.update_local_ui(cx, |u| u.swarm_upload_kib_s = cap);
}

#[cfg(feature = "pack-p2p-serving")]
fn tool_card(
    id: &'static str,
    title: &'static str,
    sub: &'static str,
    input: (&'static str, Option<Entity<InputState>>),
    controls: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::titled_card(id, title, Some(sub.into()), None, cx)
        .when_some(input.1, |c, inp| {
            c.child(Input::new(&inp).id(input.0).w_full())
        })
        .child(controls)
}

#[cfg(feature = "pack-p2p-serving")]
fn format_inspect_summary(insp: &SwarmInspectResult) -> String {
    let opt = |h: &Option<String>, n| {
        h.as_deref()
            .map_or_else(|| "none".into(), |s| Format::middle_truncate(s, n))
    };
    match insp {
        SwarmInspectResult::Magnet(m) => format!(
            "Magnet · v1: {} · v2: {} · {} · {} tracker hint(s) · {}",
            Format::middle_truncate(&m.infohash_v1, 20),
            opt(&m.infohash_v2, 20),
            Format::pick(m.is_hybrid_v2, "BEP-52 hybrid", "v1 only"),
            m.tracker_hints.len(),
            m.display_name.as_deref().unwrap_or("unnamed"),
        ),
        SwarmInspectResult::Torrent(t) => format!(
            "Torrent '{}' · {} · {} · v1: {} · v2: {} · {} · {}",
            Format::middle_truncate(&t.name, 40),
            Format::plural(t.file_count, "file", "files"),
            t.total_bytes_decimal,
            Format::middle_truncate(&t.infohash_v1, 16),
            opt(&t.infohash_v2, 16),
            Format::pick(t.is_hybrid_v2, "BEP-52 hybrid", "v1"),
            Format::pick(
                t.pickle_warning_files.is_empty(),
                "No pickle warnings",
                "⚠ Pickle files detected"
            ),
        ),
    }
}

#[cfg(feature = "pack-p2p-serving")]
impl WorkspaceWindow {
    fn read_local_field(
        &self,
        pick_input: fn(&LocalUiState) -> &Option<Entity<InputState>>,
        cx: &mut App,
    ) -> String {
        read_input_trimmed(
            pick_input(local_ui_entity(&self.window_id, cx).read(cx)),
            cx,
        )
    }

    fn check_swarm_browse_policy(
        &mut self,
        via_tor: bool,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Option<(SecurityProfile, bool)> {
        self.ensure_local_session_policy_observer(cx);
        let (epoch, profile, offline, locked) = self.service.model_share_live_policy_with_epoch();
        if locked || self.session.read(cx).locked {
            self.set_local_status_notice(format!("Unlock Cloak before running {label}."), cx);
            return None;
        }
        if epoch != self.session.read(cx).policy_epoch {
            return None;
        }
        if offline || profile == SecurityProfile::LocalOnly {
            self.set_local_status_notice(blocked_download_reason(profile, offline), cx);
            return None;
        }
        if profile == SecurityProfile::AnonCloud && !via_tor {
            self.set_local_status_notice(
                "Anonymous cloud requires Tor for catalog lookups. Enable Tor or switch to Private cloud.".into(),
                cx,
            );
            return None;
        }
        Some((profile, offline))
    }

    fn spawn_swarm_browse<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &mut self,
        slot: SwarmGen,
        label: &str,
        make_fut: impl FnOnce(ModelShareService, Option<String>, bool, SecurityProfile, bool) -> F,
        done: impl FnOnce(&mut SwarmUiState, T) -> (Option<String>, bool) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (mirror, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) = self.check_swarm_browse_policy(via_tor, label, cx) else {
            return;
        };
        let fut = make_fut(
            self.service.model_share_service(),
            mirror,
            via_tor,
            profile,
            offline,
        );
        self.spawn_swarm_tokio(slot, fut, done, cx);
    }

    pub(crate) fn current_mirror_and_tor(&self, cx: &mut Context<Self>) -> (Option<String>, bool) {
        let anon_tor = self.session.read(cx).security_profile == SecurityProfile::AnonCloud;
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        resolve_mirror_and_tor(
            ui,
            &read_input_trimmed(&ui.swarm_mirror_custom_input, cx),
            anon_tor,
        )
    }

    pub(crate) fn current_include_patterns(&self, cx: &mut Context<Self>) -> Vec<String> {
        parse_include_patterns(&self.read_local_field(|u| &u.swarm_include_input, cx))
    }

    pub(crate) fn trigger_openface_live_browse(&mut self, cx: &mut Context<Self>) {
        let query_text = self.read_local_field(|u| &u.swarm_filter_input, cx);
        let lower = query_text.to_lowercase();
        self.spawn_swarm_browse(
            SwarmGen::LiveBrowse,
            "live OpenFace browse",
            move |share, mirror_url, via_tor, profile, offline| {
                let q = OpenFaceBrowseQuery {
                    mirror_url,
                    query: query_text,
                    repo_type: Some("model".into()),
                    limit: Some(40),
                    ..Default::default()
                };
                async move {
                    share
                        .browse_openface_live(q, via_tor, profile, offline)
                        .await
                }
            },
            move |s, res| {
                s.last_search_query = lower;
                catalog_notice(
                    "Live OpenFace Mirror",
                    res.map(|r| s.live_browse_catalog.insert(r).items.len()),
                )
            },
            cx,
        );
    }

    pub(crate) fn trigger_openface_endangered_fetch(&mut self, cx: &mut Context<Self>) {
        self.spawn_swarm_browse(
            SwarmGen::Endangered,
            "Endangered Model Rescue",
            |share, mirror, via_tor, profile, offline| async move {
                share
                    .fetch_openface_endangered(
                        mirror.as_deref(),
                        Some(25),
                        via_tor,
                        profile,
                        offline,
                    )
                    .await
            },
            |s, res| {
                catalog_notice(
                    "Endangered Rescue (<3 seeders)",
                    res.map(|f| s.endangered_feed.insert(f).items.len()),
                )
            },
            cx,
        );
    }

    pub(crate) fn trigger_pirateface_repo_lookup(
        &mut self,
        repo_id: String,
        cx: &mut Context<Self>,
    ) {
        let lbl = repo_id.clone();
        self.spawn_swarm_browse(
            SwarmGen::PirateFaceLookup,
            "PirateFace quant lookup",
            move |share, _, via_tor, profile, offline| async move {
                share
                    .lookup_pirateface_repo_with_tor(
                        None, &repo_id, None, via_tor, profile, offline,
                    )
                    .await
            },
            move |s, res| match res {
                Ok(lk) => {
                    let n = lk.quants.len();
                    s.pirateface_lookup = Some(lk);
                    (
                        Some(format!(
                            "Loaded {lbl} quants ({}).",
                            Format::plural(n, "quant option", "quant options")
                        )),
                        false,
                    )
                }
                Err(err) => (
                    Some(format!("PirateFace quant lookup failed for {lbl}: {err}")),
                    false,
                ),
            },
            cx,
        );
    }

    pub(crate) fn refresh_swarm_proposals_async(&self, epoch: u64, cx: &mut Context<Self>) {
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::Proposals,
            move |s| s.last_proposals_epoch = epoch,
            move || share.list_swarm_proposals().unwrap_or_default(),
            |s, proposals| {
                s.swarm_proposals = proposals;
                (None, false)
            },
            cx,
        );
    }

    pub(crate) fn trigger_swarm_proposal_resolve(
        &mut self,
        proposal_id: String,
        new_status: &'static str,
        apply_search_repo: Option<(String, Vec<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((repo, patterns)) = apply_search_repo {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            let (f_inp, i_inp) = (
                ui.swarm_filter_input.clone(),
                ui.swarm_include_input.clone(),
            );
            set_input_text(&f_inp, &repo, window, cx);
            if !patterns.is_empty() {
                set_input_text(&i_inp, &patterns.join(", "), window, cx);
            }
            swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| s.live_browse_catalog = None);
        }
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::Proposals,
            |_| {},
            move || {
                let changed = share.resolve_swarm_proposal(&proposal_id, new_status)?;
                Ok::<_, String>((changed, share.list_swarm_proposals().unwrap_or_default()))
            },
            move |s, res| match res {
                Ok((changed, refreshed)) => {
                    s.swarm_proposals = refreshed;
                    let msg = if changed {
                        format!("Marked Swarm MCP proposal as {new_status}.")
                    } else {
                        "Proposal was already resolved.".into()
                    };
                    (Some(msg), false)
                }
                Err(err) => (
                    Some(format!("Could not update Swarm proposal: {err}")),
                    false,
                ),
            },
            cx,
        );
    }

    pub(crate) fn trigger_swarm_seeding_policy_save(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = swarm_ui_entity(&self.window_id, cx)
            .read(cx)
            .seeding_policy
            .clone()
        else {
            return;
        };
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::SeedingPolicy,
            |_| {},
            move || share.save_seeding_policy(cfg),
            |s, res| match res {
                Ok(saved) => {
                    let msg = format!(
                        "Saved seeding policy ({:?} · {} KiB/s · {} budget · {}h TTL).",
                        saved.preset,
                        (saved.upload_cap_bps / 1024) as u32,
                        Format::bytes(saved.byte_budget),
                        saved.ttl_hours
                    );
                    s.seeding_policy = Some(saved);
                    (Some(msg), false)
                }
                Err(err) => (Some(format!("Could not save seeding policy: {err}")), false),
            },
            cx,
        );
    }

    pub(crate) fn trigger_swarm_pack_local_dir(&mut self, cx: &mut Context<Self>) {
        let (dir_raw, repo_id, rev) = (
            self.read_local_field(|u| &u.swarm_pack_dir_input, cx),
            self.read_local_field(|u| &u.swarm_pack_repo_input, cx),
            self.read_local_field(|u| &u.swarm_pack_rev_input, cx),
        );
        if dir_raw.is_empty() || repo_id.is_empty() || rev.is_empty() {
            return self.set_local_status_notice(
                "Enter a local model directory, repository ID (org/name), and 40-hex commit revision.".into(),
                cx,
            );
        }
        let license = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_pack_license
            .to_owned();
        let (share, src) = (self.service.model_share_service(), PathBuf::from(dir_raw));
        self.spawn_swarm_bg(
            SwarmGen::PackDir,
            |_| {},
            move || share.pack_local_dir_for_sharing(&src, &repo_id, &rev, &license),
            |s, res| match res {
                Ok(inst) => {
                    let msg = format!(
                        "Packed {} ({} · {}) under Packing Standard v1.1 — ready in Committed Bundles.",
                        inst.repo_id.as_deref().unwrap_or(&inst.install_id),
                        Format::bytes(inst.total_bytes),
                        Format::plural(inst.files.len(), "file", "files"),
                    );
                    s.last_packed_install = Some(inst);
                    (Some(msg), true)
                }
                Err(err) => (Some(format!("Pack local directory refused: {err}")), false),
            },
            cx,
        );
    }

    pub(crate) fn trigger_swarm_inspect(&mut self, cx: &mut Context<Self>) {
        self.run_offline_swarm_lookup(
            SwarmGen::Inspect,
            |u| &u.swarm_inspect_input,
            |s| &mut s.last_inspect,
            ModelShareService::inspect_torrent_or_magnet,
            (
                Some("Paste a magnet:? URI or local .torrent file path to inspect offline."),
                "Offline inspection complete (zero network sockets).",
                "Inspection failed:",
            ),
            cx,
        );
    }

    pub(crate) fn trigger_swarm_sha256_find(&mut self, cx: &mut Context<Self>) {
        let sha = self.read_local_field(|u| &u.swarm_sha256_input, cx);
        if sha.is_empty() {
            return self.set_local_status_notice(
                "Enter a 64-character SHA-256 hex digest to search provenance.".into(),
                cx,
            );
        }
        let include_pf = local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_sha_include_pf;
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let (profile, offline) = if include_pf {
            let Some(p) = self.check_swarm_browse_policy(via_tor, "PirateFace SHA-256 lookup", cx)
            else {
                return;
            };
            p
        } else {
            self.service.model_share_live_policy()
        };
        let share = self.service.model_share_service();
        self.spawn_swarm_tokio(
            SwarmGen::ShaFind,
            async move {
                share
                    .find_sha256_provenance(&sha, include_pf, None, via_tor, profile, offline)
                    .await
            },
            |s, res| match res {
                Ok(resp) => {
                    let n = resp.openface_hits.len() + resp.pirateface_hits.len();
                    s.last_sha_find = Some(resp);
                    (
                        Some(format!(
                            "SHA-256 provenance lookup found {}.",
                            Format::plural(n, "match", "matches")
                        )),
                        false,
                    )
                }
                Err(err) => (
                    Some(format!("SHA-256 provenance lookup failed: {err}")),
                    false,
                ),
            },
            cx,
        );
    }

    pub(crate) fn trigger_swarm_serverless_verify(&mut self, cx: &mut Context<Self>) {
        self.run_offline_swarm_lookup(
            SwarmGen::ServerlessVerify,
            |u| &u.swarm_serverless_input,
            |s| &mut s.last_serverless_verify,
            ModelShareService::verify_serverless_pointer,
            (
                Some(
                    "Paste a BEP-44 DHT JSON record or Nostr NIP-35 event JSON to verify offline.",
                ),
                "Verified cryptographic signature locally (zero network).",
                "Serverless verification failed:",
            ),
            cx,
        );
    }

    fn render_swarm_proposals_section(sw: &SwarmUiState, cx: &Context<Self>) -> Option<Div> {
        let rows: Vec<AnyElement> = sw
            .swarm_proposals
            .iter()
            .filter(|p| p.status == "pending")
            .take(8)
            .map(|p| {
                let (id_a, id_d, repo, pats) = (
                    p.id.clone(),
                    p.id.clone(),
                    p.repo_id.clone(),
                    p.include_patterns.clone(),
                );
                let pat = if p.include_patterns.is_empty() {
                    "all files".to_owned()
                } else {
                    format!("filter: {}", p.include_patterns.join(", "))
                };
                let sub = format!(
                    "Proposed by {} · {pat} · {} · {}",
                    p.proposed_by,
                    Format::pick(
                        p.verified_in_local_snapshot,
                        "Matched in local verified snapshot",
                        "Not yet in local snapshot"
                    ),
                    Format::end_truncate(&p.rationale, 90)
                );
                let acts = Btn::pair(
                    Btn::act(
                        format!("swarm-proposal-approve-{}", p.id),
                        "Approve & Search",
                        Btn::Primary,
                        cx.listener(move |t, _, w, cx| {
                            t.trigger_swarm_proposal_resolve(
                                id_a.clone(),
                                "approved",
                                Some((repo.clone(), pats.clone())),
                                w,
                                cx,
                            );
                        }),
                    ),
                    Btn::ghost(
                        format!("swarm-proposal-dismiss-{}", p.id),
                        "Dismiss",
                        cx.listener(move |t, _, w, cx| {
                            t.trigger_swarm_proposal_resolve(id_d.clone(), "dismissed", None, w, cx)
                        }),
                    ),
                );
                vrow_line(
                    format!("swarm-proposal-{}", p.id),
                    Format::middle_truncate(&p.repo_id, 56),
                    sub,
                    acts,
                    cx,
                )
                .into_any_element()
            })
            .collect();
        (!rows.is_empty()).then(|| {
            FormPageBuilder::group_section(
                "swarm-mcp-proposals-group",
                "Agent Download Proposals (MCP Review Queue)",
                Some(
                    concat!(
                        "Connected coding agents can propose verified Swarm models via ",
                        "cloak_swarm_propose_download, but never start downloads without your ",
                        "explicit click.",
                    )
                    .into(),
                ),
                rows,
                None,
                cx,
            )
        })
    }

    fn render_swarm_endangered_section(
        sw: &SwarmUiState,
        downloads: SwarmDownloads,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, item) in sw
            .endangered_feed
            .iter()
            .flat_map(|f| f.items.iter().take(6))
            .enumerate()
        {
            let repo = item.repo_id.clone();
            let target = pf_target(
                &item.repo_id,
                None,
                item.license.as_deref(),
                non_empty(&item.revision),
                non_empty(&item.infohash_v1),
                None,
            );
            let sub = format!(
                "{}{} · {} · {} · {}",
                Format::pick(item.is_official_org, "Official org · ", ""),
                Format::bytes(item.total_size_bytes),
                Format::plural(item.seeder_count as usize, "seeder", "seeders"),
                item.license.as_deref().unwrap_or("license unspecified"),
                Format::pick(item.seeding_eligible, "SPDX seedable", "Download-only"),
            );
            let find = Btn::ghost(
                format!("swarm-endangered-find-{ix}-{}", item.repo_id),
                "Find in Catalog",
                cx.listener(move |t, _, w, cx| {
                    let inp = local_ui_entity(&t.window_id, cx)
                        .read(cx)
                        .swarm_filter_input
                        .clone();
                    set_input_text(&inp, &repo, w, cx);
                    swarm_ui_entity(&t.window_id, cx)
                        .update(cx, |s, _| s.live_browse_catalog = None);
                    t.search_swarm_offline_catalog_async(repo.to_lowercase(), cx);
                }),
            );
            rows.push(
                vrow_line(
                    format!("swarm-endangered-of-{ix}-{}", item.repo_id),
                    format!(
                        "Endangered · {}",
                        Format::middle_truncate(&item.repo_id, 52)
                    ),
                    sub,
                    Btn::pair(
                        find,
                        downloads.button(
                            format!("swarm-endangered-dl-{ix}-{}", item.repo_id),
                            target,
                            true,
                            false,
                            cx,
                        ),
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        for (ix, need) in sw
            .pirateface_home
            .iter()
            .flat_map(|p| p.needs_seeders.iter().take(4))
            .enumerate()
        {
            let repo_q = need.repo_id.clone();
            let target = pf_target(&need.repo_id, None, None, None, None, None);
            let acts = Btn::pair(
                Btn::ghost(
                    format!("swarm-endangered-pf-q-{ix}-{}", need.repo_id),
                    "Quants…",
                    cx.listener(move |t, _, _, cx| {
                        t.trigger_pirateface_repo_lookup(repo_q.clone(), cx)
                    }),
                ),
                downloads.button(
                    format!("swarm-endangered-pf-dl-{ix}-{}", need.repo_id),
                    target,
                    true,
                    false,
                    cx,
                ),
            );
            rows.push(
                vrow_line(
                    format!("swarm-endangered-pf-{ix}-{}", need.repo_id),
                    format!(
                        "Needs Seeder · {}",
                        Format::middle_truncate(&need.repo_id, 52)
                    ),
                    format!(
                        "PirateFace community rescue · {}",
                        Format::plural(need.request_count as usize, "request", "requests")
                    ),
                    acts,
                    cx,
                )
                .into_any_element(),
            );
        }
        (!rows.is_empty()).then(|| {
            FormPageBuilder::group_section(
                "swarm-endangered-rescue-group",
                "Endangered Model Rescue (< 3 Seeders)",
                Some(
                    concat!(
                        "Open-weight archives with low seeder redundancy. Download verified ",
                        "files first; seeding stays opt-in and restricted to permissive SPDX ",
                        "licenses.",
                    )
                    .into(),
                ),
                rows,
                None,
                cx,
            )
        })
    }

    fn render_swarm_pirateface_quant_picker(
        sw: &SwarmUiState,
        downloads: SwarmDownloads,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let lookup = sw.pirateface_lookup.as_ref()?;
        let mut rows: Vec<AnyElement> = lookup
            .quants
            .iter()
            .take(12)
            .enumerate()
            .map(|(ix, q)| {
                let target = pf_target(
                    &lookup.repo_id,
                    Some((&lookup.api_base, Some(&q.quant_id))),
                    lookup.license.as_deref(),
                    non_empty(&q.revision),
                    None,
                    None,
                );
                let aux = if q.auxiliary_gguf_filtered_count > 0 {
                    format!(" · {} auxiliary filtered", q.auxiliary_gguf_filtered_count)
                } else {
                    String::new()
                };
                let warn = Format::pick(
                    !q.pickle_warning_files.is_empty() || q.has_python_code,
                    " · ⚠ Contains pickle/Python files",
                    "",
                );
                vrow_line(
                    format!("swarm-pf-quant-{ix}-{}", q.quant_id),
                    format!("{} ({})", q.label, q.quant_id),
                    format!(
                        "{} · rev {}{aux}{warn}",
                        Format::plural(q.file_count, "file", "files"),
                        Format::middle_truncate(&q.revision, 12)
                    ),
                    downloads.button(
                        format!("swarm-pf-quant-dl-{ix}-{}", q.quant_id),
                        target,
                        true,
                        false,
                        cx,
                    ),
                    cx,
                )
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(
                EmptyState::new(
                    "swarm-pf-quant-empty",
                    "Single-bundle archive",
                    concat!(
                        "This repository does not split into separate quant variants; ",
                        "download the full verified package.",
                    ),
                )
                .render(cx)
                .into_any_element(),
            );
        }
        rows.push(Row::action(
            "Done picking quants?",
            lookup.note.clone(),
            (
                "swarm-pf-quant-close",
                "Close Quant Picker",
                Btn::Ghost,
                false,
            ),
            cx.listener(|t, _, _, cx| {
                swarm_ui_entity(&t.window_id, cx).update(cx, |s, cx| {
                    s.pirateface_lookup = None;
                    cx.notify();
                })
            }),
            cx,
        ));
        let sub = format!(
            "{} · {} · {} · {}",
            lookup.license.as_deref().unwrap_or("license unspecified"),
            Format::plural(lookup.seeders as usize, "seeder", "seeders"),
            Format::pick(lookup.seeding_eligible, "SPDX seedable", "Download-only"),
            Format::pick(
                lookup.openface_witness_verified,
                "Cross-verified in OpenFace snapshot",
                "PirateFace SHA-256 verified"
            ),
        );
        Some(FormPageBuilder::group_section(
            "swarm-pf-quant-picker-group",
            format!(
                "Select Quant · {}",
                Format::middle_truncate(&lookup.repo_id, 52)
            ),
            Some(sub.into()),
            rows,
            None,
            cx,
        ))
    }

    fn render_swarm_tools_workbench(
        u: &LocalUiState,
        sw: &SwarmUiState,
        browse_ok: bool,
        cx: &Context<Self>,
    ) -> Div {
        let tab = u.swarm_tools_tab;
        let body: AnyElement = match tab {
            SwarmToolsTab::SeedingPolicy => {
                Self::render_seeding_policy_panel(sw, cx).into_any_element()
            }
            SwarmToolsTab::PackLocalDir => {
                Self::render_pack_dir_panel(u, sw, cx).into_any_element()
            }
            SwarmToolsTab::InspectVerify => {
                Self::render_inspect_verify_panel(u, sw, browse_ok, cx).into_any_element()
            }
        };
        UiSurface::col()
            .child(Row::sub(
                "Swarm Power Tools & Verification Workbench",
                concat!(
                    "Configure seeding policy, pack a local directory under Packing Standard ",
                    "v1.1, or inspect torrents, SHA-256 provenance, and BEP-44/NIP-35 witness ",
                    "pointers offline.",
                ),
                choice_strip(
                    "swarm-tools-tabs",
                    TOOL_TABS,
                    tab,
                    |t, next, cx| t.update_local_ui(cx, |s| s.swarm_tools_tab = next),
                    cx,
                ),
                cx,
            ))
            .child(body)
    }

    fn render_seeding_policy_panel(sw: &SwarmUiState, cx: &Context<Self>) -> Stateful<Div> {
        let fallback = SeedingPolicyConfig::default();
        let cfg = sw.seeding_policy.as_ref().unwrap_or(&fallback);
        let saving = sw.is_busy(SwarmGen::SeedingPolicy);
        type PolicyStep = (&'static str, &'static str, fn(&mut SeedingPolicyConfig));
        type PolicyGuard = (
            &'static str,
            &'static str,
            bool,
            fn(&mut SeedingPolicyConfig, bool),
        );
        let steps: [PolicyStep; 6] = [
            ("swarm-pol-cap-down", "-1 MiB/s", |c| {
                c.upload_cap_bps = c.upload_cap_bps.saturating_sub(1 << 20).max(128 << 10)
            }),
            ("swarm-pol-cap-up", "+1 MiB/s", |c| {
                c.upload_cap_bps = c.upload_cap_bps.saturating_add(1 << 20).min(256 << 20)
            }),
            ("swarm-pol-budget-down", "-10 GiB", |c| {
                c.byte_budget = c.byte_budget.saturating_sub(10 << 30).max(1 << 30)
            }),
            ("swarm-pol-budget-up", "+10 GiB", |c| {
                c.byte_budget = c.byte_budget.saturating_add(10 << 30).min(2 << 40)
            }),
            ("swarm-pol-ttl-down", "-24h TTL", |c| {
                c.ttl_hours = c.ttl_hours.saturating_sub(24).max(1)
            }),
            ("swarm-pol-ttl-up", "+24h TTL", |c| {
                c.ttl_hours = c.ttl_hours.saturating_add(24).min(24 * 30)
            }),
        ];
        let guards: [PolicyGuard; 3] = [
            (
                "swarm-pol-battery",
                "Pause on battery",
                cfg.pause_on_battery,
                |c, v| c.pause_on_battery = v,
            ),
            (
                "swarm-pol-active",
                "Pause during active chat/install",
                cfg.pause_when_active,
                |c, v| c.pause_when_active = v,
            ),
            (
                "swarm-pol-rescue",
                "Prioritize endangered models",
                cfg.auto_rescue_endangered,
                |c, v| c.auto_rescue_endangered = v,
            ),
        ];
        let step_bar = UiSurface::row_wrap().children(steps.into_iter().map(|(id, lbl, f)| {
            Btn::ghost(
                id,
                lbl,
                cx.listener(move |t, _, _, cx| {
                    mutate_seeding_policy(t, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        f(c);
                    })
                }),
            )
        }));
        let guard_bar = UiSurface::row_wrap()
            .gap_2()
            .children(guards.into_iter().map(|(id, lbl, val, set)| {
                UiSurface::checkbox(
                    id,
                    lbl,
                    val,
                    false,
                    cx.listener(move |t, ch, _, cx| mutate_seeding_policy(t, cx, |c| set(c, *ch))),
                )
            }))
            .child(Btn::of(
                "swarm-pol-save",
                Format::pick(saving, "Saving…", "Save Seeding Policy"),
                Btn::Primary,
                saving,
                cx.listener(|t, _, _, cx| t.trigger_swarm_seeding_policy_save(cx)),
            ));
        let presets = choice_strip(
            "swarm-policy-preset",
            SEED_PRESETS,
            cfg.preset,
            |t, p, cx| {
                mutate_seeding_policy(t, cx, |c| {
                    if p == SeedingPolicyPreset::Custom {
                        c.preset = p;
                    } else {
                        *c = SeedingPolicyConfig::for_preset(p);
                    }
                });
            },
            cx,
        );
        FormPageBuilder::new("swarm-seeding-policy-wrap")
            .bare_section("swarm-seeding-policy-group", cx)
            .sub(
                "Seeding Policy Preset",
                "Controls upload caps, byte budgets, TTL, and automatic pauses on battery or active chat.",
                presets,
                cx,
            )
            .sub(
                format!(
                    "Upload Cap: {}/s · Budget: {} · TTL: {}h · Storage Cap: {}",
                    Format::bytes(cfg.upload_cap_bps),
                    Format::bytes(cfg.byte_budget),
                    cfg.ttl_hours,
                    Format::bytes(cfg.storage_budget_bytes),
                ),
                "Adjusting any limit switches to Custom until saved.",
                step_bar,
                cx,
            )
            .sub("Automatic Resource Guards", "Persisted to model-share/seeding-policy.json (owner-only 0600).", guard_bar, cx)
            .finish(cx)
    }

    fn render_pack_dir_panel(
        u: &LocalUiState,
        sw: &SwarmUiState,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let running = sw.is_busy(SwarmGen::PackDir);
        let controls = UiSurface::row_wrap()
            .gap_2()
            .child(choice_strip(
                "swarm-pack-spdx",
                PACK_LICENSES,
                u.swarm_pack_license,
                |t, spdx, cx| t.update_local_ui(cx, |s| s.swarm_pack_license = spdx),
                cx,
            ))
            .child(Btn::of(
                "swarm-pack-dir-submit",
                Format::pick(running, "Packing…", "Pack Local Directory"),
                Btn::Primary,
                running,
                cx.listener(|t, _, _, cx| t.trigger_swarm_pack_local_dir(cx)),
            ));
        UiSurface::titled_card(
            "swarm-pack-dir-card",
            "Pack Local Directory for Sharing (Packing Standard v1.1)",
            Some(
                concat!(
                    "Builds a deterministic BEP-52 hybrid v1+v2 torrent, filters auxiliary ",
                    "-imatrix.gguf and secret/credential files automatically, and commits a ",
                    "read-only bundle.",
                )
                .into(),
            ),
            None,
            cx,
        )
        .children(
            [
                ("swarm-pack-dir-input", &u.swarm_pack_dir_input),
                ("swarm-pack-repo-input", &u.swarm_pack_repo_input),
                ("swarm-pack-rev-input", &u.swarm_pack_rev_input),
            ]
            .into_iter()
            .filter_map(|(id, slot)| slot.as_ref().map(|inp| Input::new(inp).id(id).w_full())),
        )
        .child(Row::sub(
            "Permissive SPDX License",
            "Only open-weight permissive licenses are eligible for opt-in seeding.",
            controls,
            cx,
        ))
        .when_some(sw.last_packed_install.as_ref(), |c, inst| {
            c.child(UiSurface::quiet(
                format!(
                    "Last packed: {} · {} · {} · install {}",
                    inst.repo_id.as_deref().unwrap_or(&inst.install_id),
                    Format::bytes(inst.total_bytes),
                    Format::plural(inst.files.len(), "file", "files"),
                    Format::middle_truncate(&inst.install_id, 24),
                ),
                cx,
            ))
        })
    }

    fn render_inspect_verify_panel(
        u: &LocalUiState,
        sw: &SwarmUiState,
        browse_ok: bool,
        cx: &Context<Self>,
    ) -> Div {
        let run_btn = |id, slot, busy_lbl, idle_lbl, f: fn(&mut Self, &mut Context<Self>)| {
            let busy = sw.is_busy(slot);
            Btn::of(
                id,
                Format::pick(busy, busy_lbl, idle_lbl),
                Btn::Primary,
                busy,
                cx.listener(move |t, _, _, cx| f(t, cx)),
            )
        };
        let inspect_card = tool_card(
            "swarm-inspect-card",
            "Inspect Local .torrent File or Magnet URI (Zero Network)",
            concat!(
                "Parses BitTorrent v1 and OpenFace BEP-52 hybrid v1+v2 metadata offline ",
                "without opening any network socket or adding a transfer.",
            ),
            ("swarm-inspect-input", u.swarm_inspect_input.clone()),
            run_btn(
                "swarm-inspect-run",
                SwarmGen::Inspect,
                "Inspecting…",
                "Inspect Offline",
                Self::trigger_swarm_inspect,
            ),
            cx,
        )
        .when_some(sw.last_inspect.as_ref(), |c, i| {
            c.child(UiSurface::quiet(format_inspect_summary(i), cx))
        });
        let sha_controls = UiSurface::row_wrap()
            .gap_2()
            .child(UiSurface::checkbox(
                "swarm-sha-pf-toggle",
                "Also query PirateFace (network)",
                u.swarm_sha_include_pf,
                !browse_ok,
                cx.listener(|t, ch, _, cx| t.update_local_ui(cx, |s| s.swarm_sha_include_pf = *ch)),
            ))
            .child(run_btn(
                "swarm-sha256-run",
                SwarmGen::ShaFind,
                "Searching…",
                "Find Provenance",
                Self::trigger_swarm_sha256_find,
            ));
        let mut sha_card = tool_card(
            "swarm-sha256-card",
            "Reverse SHA-256 Provenance Lookup (`find`)",
            concat!(
                "Traces any local weight SHA-256 back to verified OpenFace snapshot entries ",
                "offline. Optionally also queries PirateFace when checked.",
            ),
            ("swarm-sha256-input", u.swarm_sha256_input.clone()),
            sha_controls,
            cx,
        );
        if let Some(resp) = sw.last_sha_find.as_ref() {
            if resp.openface_hits.is_empty() && resp.pirateface_hits.is_empty() {
                let note = match resp.pirateface_status {
                    RemoteLookupStatus::Skipped => "Local snapshot only (PirateFace skipped).",
                    RemoteLookupStatus::Ok => "Checked local snapshot and PirateFace.",
                    RemoteLookupStatus::PolicyDenied => {
                        "PirateFace query blocked by active security profile."
                    }
                    RemoteLookupStatus::Unavailable => "PirateFace lookup unavailable.",
                };
                sha_card = sha_card.child(UiSurface::quiet(
                    format!("No provenance matches found. {note}"),
                    cx,
                ));
            } else {
                sha_card = sha_card
                    .children(resp.openface_hits.iter().take(4).map(|h| {
                        Row::kv_sub(
                            format!("OpenFace · {}", Format::middle_truncate(&h.repo_id, 48)),
                            format!(
                                "{} · rev {} · {} · {} verified witness(es)",
                                Format::middle_truncate(&h.file_path, 48),
                                Format::middle_truncate(&h.revision, 12),
                                Format::bytes(h.size_bytes),
                                h.locally_verified_witnesses
                            ),
                            "Verified Snapshot",
                            cx,
                        )
                    }))
                    .children(resp.pirateface_hits.iter().take(4).map(|h| {
                        Row::kv_sub(
                            format!("PirateFace · {}", Format::middle_truncate(&h.repo_id, 48)),
                            format!(
                                "{} · rev {}",
                                Format::middle_truncate(&h.path, 48),
                                h.revision.as_deref().map_or_else(
                                    || "unspecified".into(),
                                    |r| Format::middle_truncate(r, 12)
                                )
                            ),
                            "PirateFace",
                            cx,
                        )
                    }));
            }
        }
        let sl_card = tool_card(
            "swarm-serverless-card",
            "Verify Serverless BEP-44 DHT / Nostr NIP-35 Pointer (Zero Network)",
            "Verifies Ed25519 / BIP-340 witness signatures offline against Cloak's pinned witness keys.",
            ("swarm-serverless-input", u.swarm_serverless_input.clone()),
            run_btn(
                "swarm-serverless-run",
                SwarmGen::ServerlessVerify,
                "Verifying…",
                "Verify Pointer Offline",
                Self::trigger_swarm_serverless_verify,
            ),
            cx,
        )
            .when_some(sw.last_serverless_verify.as_ref(), |c, p| c.child(UiSurface::quiet(format_serverless_summary(p), cx)));
        UiSurface::col()
            .child(inspect_card)
            .child(sha_card)
            .child(sl_card)
    }

    fn observe_swarm_inputs(
        &self,
        ui: &Entity<LocalUiState>,
        sw: &Entity<SwarmUiState>,
        cx: &mut Context<Self>,
    ) {
        if !sw.read(cx).input_subs.is_empty() {
            return;
        }
        let ui = ui.read(cx);
        let inputs = [
            (ui.swarm_filter_input.clone(), SwarmGen::Search),
            (ui.swarm_pointer_input.clone(), SwarmGen::PointerVerify),
            (ui.swarm_offline_sha256_input.clone(), SwarmGen::Sha256Find),
            (
                ui.swarm_pirateface_repo_input.clone(),
                SwarmGen::PirateFaceLookup,
            ),
        ];
        let subs: Vec<_> = inputs
            .into_iter()
            .filter_map(|(inp, slot)| inp.map(|i| (i, slot)))
            .map(|(input, slot)| {
                cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    if matches!(slot, SwarmGen::Search) {
                        if this.is_swarm_visible(cx) {
                            let q = input.read(cx).value().trim().to_lowercase();
                            this.search_swarm_offline_catalog_async(q, cx);
                        }
                        return cx.notify();
                    }
                    let clear = swarm_ui_entity(&this.window_id, cx).update(cx, |s, _| {
                        s.bump(slot);
                        match slot {
                            SwarmGen::PointerVerify => s.verified_pointer = None,
                            SwarmGen::Sha256Find => s.sha256_lookup = None,
                            SwarmGen::PirateFaceLookup => {
                                s.abort_slot(SwarmGen::PirateFaceLookup);
                                s.pirateface_lookup = None;
                            }
                            _ => {}
                        }
                        matches!(
                            (slot, &s.pending_p2p_target),
                            (
                                SwarmGen::PointerVerify,
                                Some(PendingSwarmTarget::NostrFaceEvent { .. })
                            ) | (
                                SwarmGen::PirateFaceLookup,
                                Some(PendingSwarmTarget::PirateFaceRepo(_))
                            )
                        )
                    });
                    if clear {
                        this.set_pending_p2p_target(None, cx);
                    }
                    cx.notify();
                })
            })
            .collect();
        sw.update(cx, |s, _| s.input_subs = subs);
    }

    pub(crate) fn render_local_swarm_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.ensure_local_session_policy_observer(cx);
        let (ui_ent, swarm_ent) = (
            local_ui_entity(&self.window_id, cx),
            swarm_ui_entity(&self.window_id, cx),
        );
        let online_ok = !sess.locked
            && direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let anon_tor = sess.security_profile == SecurityProfile::AnonCloud;
        let live_bound_win = ui_ent.read(cx).bound_window_id;
        let first_bind = swarm_ent.read(cx).bound_window_id != live_bound_win;
        bind_swarm_window_lifecycle(&self.window_id, live_bound_win, &swarm_ent, cx);
        self.observe_swarm_inputs(&ui_ent, &swarm_ent, cx);
        let break_mode = self.break_ui_mode(cx);
        let live = break_mode == BreakUiMode::Normal && !sess.locked;
        let need_refresh = swarm_ent.update(cx, |sw, _| {
            let entering = live && !sw.was_visible;
            sw.was_visible = live;
            if first_bind {
                sw.last_policy_epoch = sess.policy_epoch;
                sw.last_online_allowed = online_ok;
            }
            entering
        });
        let filter_input = ui_ent.read(cx).swarm_filter_input.clone();
        let query = read_input_trimmed(&filter_input, cx).to_lowercase();
        let proposals_epoch = self.service.model_share_proposals_epoch();
        if need_refresh {
            self.refresh_swarm_runtime_async(cx);
        } else {
            if live && swarm_ent.read(cx).last_search_query != query {
                swarm_ent.update(cx, |s, _| s.live_browse_catalog = None);
                self.search_swarm_offline_catalog_async(query.clone(), cx);
            }
            if live && swarm_ent.read(cx).last_proposals_epoch != proposals_epoch {
                self.refresh_swarm_proposals_async(proposals_epoch, cx);
            }
        }
        let include_patterns = self.current_include_patterns(cx);
        let browse_ok = live && !sess.offline_session_enforced && (online_ok || anon_tor);
        let mode_switch = (!online_ok).then(|| {
            render_inline_mode_switch_bar(
                "swarm-mode-switch-bar",
                "Swarm model downloads",
                sess.security_profile,
                sess.offline_session_enforced,
                cx,
            )
        });
        let ((page, workbench), catalog, downloads, swarm_scroll) = {
            let (u, sw) = (ui_ent.read(cx), swarm_ent.read(cx));
            let posture = sw.sandbox_posture.as_ref();
            let p2p_ok = sw.p2p_available();
            let posture_label = posture
                .map(sandbox_posture_short_label)
                .unwrap_or("Probing sandbox…");
            let posture_sub = match posture {
                Some(p) if !p.sandbox_enforced => Format::end_truncate(&p.detail, 54),
                Some(_) if sw.worker_binary_available => "cloak-share-worker ready".into(),
                Some(_) => "HTTPS ready · worker binary absent".into(),
                None => "Checking OS confinement".into(),
            };
            let active = sw
                .live_transfers
                .iter()
                .filter(|t| is_active_transfer_phase(&t.phase));
            let (active_n, seed_n) = (
                active.clone().count(),
                active.filter(|t| t.kind == "seed").count(),
            );
            let snapshot_sub = sw.snapshot_info.as_ref().map_or_else(
                || "No cached snapshot on disk".into(),
                |i| {
                    format!(
                        "{} verified · {}",
                        Format::thousands(i.verified_entries as u64),
                        i.fetched_at.format("%Y-%m-%d %H:%M UTC")
                    )
                },
            );
            let (catalog, catalog_count, live_mirror) = if break_mode == BreakUiMode::Normal {
                let (p, mir) = match sw.live_browse_catalog.as_ref() {
                    Some(lp) => (Some(lp), Some(lp.mirror_url.clone())),
                    None => (sw.offline_catalog.as_ref(), None),
                };
                let rows = p.map(|x| x.items.clone()).unwrap_or_default();
                let n = p.map_or(0, |x| x.total.max(x.items.len() as u64));
                (
                    SwarmCatalog::Live(rows, n > 0 || sw.snapshot_info.is_some()),
                    n,
                    mir,
                )
            } else {
                let m = |f: &str| query.is_empty() || f.to_lowercase().contains(&query);
                let rows: Vec<_> = swarm_rows_for_mode(break_mode)
                    .into_iter()
                    .filter(|r| m(&r.repo_id) || m(&r.revision))
                    .collect();
                let n = rows.len() as u64;
                (SwarmCatalog::Preview(rows), n, None)
            };
            let downloads = SwarmDownloads {
                name_limit: if narrow_320 { 16 } else { 40 },
                p2p: u.swarm_transport == SwarmTransportMode::ConfinedP2p,
                online_ok: online_ok && live,
                posture_p2p_allowed: p2p_ok,
                starting: sw.is_busy(SwarmGen::Start) || sw.is_busy(SwarmGen::Stop),
            };
            let (pill_text, pill_tone) = if seed_n > 0 {
                ("P2P Seeding Active", PrivacyBadgeTone::Caution)
            } else if u.swarm_seeding_enabled {
                ("Seeding Armed · Opt-in", PrivacyBadgeTone::Caution)
            } else {
                ("Seeding OFF · Confined Swarm", PrivacyBadgeTone::LocalOnly)
            };
            let tor_sub = if seed_n > 0 {
                format!(
                    "{} · {} KiB/s",
                    Format::plural(seed_n, "seed", "seeds"),
                    u.swarm_upload_kib_s
                )
            } else {
                format!(
                    "{} · {} KiB/s cap",
                    Format::pick(u.swarm_seeding_enabled, "Seeding armed", "Seeding off"),
                    u.swarm_upload_kib_s
                )
            };
            let committed_section = (live && !sw.installs.is_empty()).then(|| {
                let remaining =
                    remaining_seed_budget(u.swarm_storage_budget_gib << 30, &sw.live_transfers);
                let seed_ok = downloads.p2p_allowed()
                    && u.swarm_seeding_enabled
                    && !downloads.starting
                    && !sw.is_busy(SwarmGen::StopSeeds);
                let rows: Vec<AnyElement> = sw
                    .installs
                    .values()
                    .enumerate()
                    .map(|(ix, inst)| {
                        let block = match &sw.seed_blocks {
                            Some(b) => b.get(&inst.install_id).copied().or_else(|| {
                                (inst.total_bytes > remaining)
                                    .then_some("Increase the budget or pause another seed first.")
                            }),
                            None => Some("Enable seeding to check sharing permissions."),
                        };
                        render_committed_install_row(
                            ix,
                            inst,
                            block,
                            seed_ok,
                            downloads.name_limit,
                            sw,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect();
                FormPageBuilder::group_section(
                    "swarm-committed-installs-group",
                    "Committed Verified Swarm Bundles",
                    Some(
                        concat!(
                            "SHA-256 verified installs ready to adopt into Local Chat, export ",
                            "to HF/Ollama, or seed when permitted.",
                        )
                        .into(),
                    ),
                    rows,
                    None,
                    cx,
                )
            });
            let page = UiSurface::scroll_pane("local-swarm-page")
                .child(
                    PageHeader::new("Swarm · OpenFace, PirateFace & NostrFace")
                        .subtitle(concat!(
                            "Verify Ed25519-witnessed snapshots locally or via Tor .onion, ",
                            "download via 8x parallel HTTPS or confined P2P with selective ",
                            "quant filters, adopt into Chat, and deduplicate weights.",
                        ))
                        .posture(pill_text, pill_tone)
                        .render(cx),
                )
                .children(mode_switch)
                .child(MetricStrip::tuples(
                    [
                        ("Worker Sandbox", posture_label.to_owned(), posture_sub),
                        (
                            "Witness Catalog",
                            Format::thousands(catalog_count),
                            snapshot_sub,
                        ),
                        (
                            "Committed Bundles",
                            Format::thousands(sw.installs.len() as u64),
                            format!(
                                "{} active",
                                Format::plural(active_n, "transfer", "transfers")
                            ),
                        ),
                        (
                            "Tor Control Plane",
                            Format::pick(sw.tor_proxy_ready, "Tor Ready", "Tor Offline").into(),
                            tor_sub,
                        ),
                    ],
                    cx,
                ))
                .when(live, |el| {
                    el.child(Self::render_swarm_controls_group(
                        u,
                        sw,
                        (online_ok, p2p_ok, browse_ok, anon_tor),
                        downloads,
                        cx,
                    ))
                    .when_some(sw.pending_p2p_target.as_ref(), |el, t| {
                        el.child(render_swarm_p2p_confirm_card(
                            t,
                            downloads,
                            &include_patterns,
                            u.swarm_allow_dht,
                            cx,
                        ))
                    })
                    .children(Self::render_swarm_proposals_section(sw, cx))
                    .child(Self::render_swarm_reports_and_transfers(
                        sw,
                        active_n,
                        u.swarm_cow_cross_seed,
                        downloads.name_limit,
                        cx,
                    ))
                    .child(Self::render_swarm_tools_section(u, sw, downloads, cx))
                })
                .children(committed_section)
                .when(live, |el| {
                    el.children(Self::render_swarm_pirateface_quant_picker(
                        sw, downloads, cx,
                    ))
                    .children(Self::render_swarm_endangered_section(sw, downloads, cx))
                })
                .children(
                    live.then(|| {
                        sw.pirateface_home
                            .as_ref()
                            .map(|pf| render_swarm_pirateface_section(pf, downloads, cx))
                    })
                    .flatten(),
                )
                .when_some(filter_input, |el, inp| {
                    el.child(Input::new(&inp).id("swarm-catalog-search").w_full())
                })
                .when_some(live_mirror, |el, mirror| {
                    el.child(Row::action(
                        format!("Showing Live Mirror Results ({mirror})"),
                        "Switch back to your local verified offline snapshot at any time.",
                        (
                            "swarm-clear-live-browse",
                            "Show Offline Snapshot",
                            Btn::Ghost,
                            false,
                        ),
                        cx.listener(|t, _, _, cx| {
                            swarm_ui_entity(&t.window_id, cx).update(cx, |s, cx| {
                                s.live_browse_catalog = None;
                                cx.notify();
                            });
                        }),
                        cx,
                    ))
                })
                .children(
                    live.then(|| {
                        sw.nostrface_catalog
                            .as_ref()
                            .map(|nf| render_swarm_nostrface_section(nf, &query, downloads, cx))
                    })
                    .flatten(),
                );
            (
                (
                    page,
                    live.then(|| Self::render_swarm_tools_workbench(u, sw, browse_ok, cx)),
                ),
                catalog,
                downloads,
                u.swarm_scroll.clone(),
            )
        };
        page.child(render_swarm_catalog_section(
            catalog,
            downloads,
            narrow_320,
            &swarm_scroll,
            cx,
        ))
        .children(workbench)
    }

    fn render_swarm_controls_group(
        u: &LocalUiState,
        sw: &SwarmUiState,
        (online_ok, posture_p2p_allowed, browse_ok, anon_tor): (bool, bool, bool, bool),
        downloads: SwarmDownloads,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (transport, mirror, seeding_on, cap, budget, rescue) = (
            u.swarm_transport,
            u.swarm_mirror,
            u.swarm_seeding_enabled,
            u.swarm_upload_kib_s,
            u.swarm_storage_budget_gib,
            u.swarm_endangered_rescue,
        );
        let (policy_hydrated, starting_seed) = (sw.policy_hydrated, sw.starting_seed.is_some());
        let via_tor_eff = anon_tor || u.swarm_via_tor || mirror == SwarmMirrorChoice::TorOnion;
        let transport_sub = if !online_ok {
            "Local only, Anonymous cloud and Offline session block HTTPS and P2P transfers."
        } else if posture_p2p_allowed {
            "8x HTTPS is the default. Confined P2P requires consent to share your IP address."
        } else {
            "8x HTTPS is available. Confined P2P requires OS worker confinement."
        };
        let mirror_sub = if via_tor_eff && !sw.tor_proxy_ready {
            "Tor proxy is offline. Start Cloak's Tor service before using Tor or .onion mirrors (BitTorrent P2P never routes over Tor)."
        } else if via_tor_eff {
            "Catalog sync, Nostr relays, and mirror browsing route through Cloak's Tor SOCKS5 proxy. BitTorrent P2P stays off Tor."
        } else {
            "Select openface.co, EU Tor (.onion), or a custom HTTPS mirror for catalog and snapshot requests."
        };
        let mirror_controls = UiSurface::row_wrap()
            .gap_2()
            .child(choice_strip(
                "swarm-mirror-choice",
                &[
                    (SwarmMirrorChoice::OpenFaceCo, "openface.co"),
                    (SwarmMirrorChoice::TorOnion, "EU Tor (.onion)"),
                    (SwarmMirrorChoice::CustomHttps, "Custom HTTPS"),
                ],
                mirror,
                |t, m, cx| {
                    t.update_local_ui(cx, |s| {
                        s.swarm_mirror = m;
                        if m == SwarmMirrorChoice::TorOnion {
                            s.swarm_via_tor = true;
                        }
                    });
                },
                cx,
            ))
            .child(UiSurface::checkbox(
                "swarm-via-tor-toggle",
                Format::pick(
                    anon_tor,
                    "Tor required (Anon cloud)",
                    "Route catalog via Tor",
                ),
                via_tor_eff,
                anon_tor || mirror == SwarmMirrorChoice::TorOnion || !browse_ok,
                cx.listener(|t, ch, _, cx| t.update_local_ui(cx, |s| s.swarm_via_tor = *ch)),
            ));
        let mirror_row = UiSurface::col()
            .gap_1p5()
            .child(Row::sub(
                "Catalog Mirror & Tor Control Plane",
                mirror_sub,
                mirror_controls,
                cx,
            ))
            .when(mirror == SwarmMirrorChoice::CustomHttps, |el| {
                el.when_some(u.swarm_mirror_custom_input.as_ref(), |e, inp| {
                    e.child(Input::new(inp).id("swarm-mirror-custom-input").w_full())
                })
            });
        const QUANTS: &[(&str, &str)] = &[
            ("", "All files"),
            ("*Q4_K_M*.gguf", "Q4_K_M"),
            ("*Q5_K_M*.gguf", "Q5_K_M"),
            ("*Q6_K*.gguf", "Q6_K"),
            ("*Q8_0*.gguf", "Q8_0"),
            ("*IQ4_XS*.gguf", "IQ4_XS"),
        ];
        let quant_controls = UiSurface::row_wrap()
            .gap_1p5()
            .children(QUANTS.iter().enumerate().map(|(ix, &(pat, lbl))| {
                Btn::choice(
                    format!("swarm-quant-{ix}"),
                    Format::end_truncate(lbl, 12),
                    u.swarm_quant_filter == pat,
                    cx.listener(move |t, _, w, cx| {
                        t.update_local_ui(cx, |s| s.swarm_quant_filter = pat.into());
                        let inp = local_ui_entity(&t.window_id, cx)
                            .read(cx)
                            .swarm_include_input
                            .clone();
                        set_input_text(&inp, pat, w, cx);
                        t.set_pending_p2p_target(None, cx);
                        swarm_ui_entity(&t.window_id, cx).update(cx, |s, _| {
                            s.abort_slot(SwarmGen::PirateFaceLookup);
                            s.bump(SwarmGen::PirateFaceLookup);
                            s.pirateface_lookup = None;
                        });
                    }),
                )
            }))
            .child(UiSurface::checkbox(
                "swarm-dht-toggle",
                "Allow Mainline DHT (opt-in)",
                u.swarm_allow_dht,
                !downloads.p2p_allowed(),
                cx.listener(|t, ch, _, cx| t.update_local_ui(cx, |s| s.swarm_allow_dht = *ch)),
            ));
        let quant_row = UiSurface::col()
            .gap_1p5()
            .child(Row::sub(
                "Selective Quant Filter (`--include`) & Mainline DHT",
                concat!(
                    "Select a single GGUF quant or custom globs (automatically keeps sibling ",
                    "shards, mmproj, and LICENSE files). Mainline DHT is opt-in and off by default.",
                ),
                quant_controls,
                cx,
            ))
            .when_some(u.swarm_include_input.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("swarm-include-input").w_full())
            });
        let adj = |id, lbl, dis, set, f: fn(&mut LocalUiState)| {
            Btn::of(
                id,
                lbl,
                Btn::Ghost,
                dis || !policy_hydrated || starting_seed,
                cx.listener(move |t, _, _, cx| {
                    if t.is_swarm_visible(cx) {
                        t.update_local_ui(cx, f);
                        t.persist_swarm_seeding_policy_async(set, cx);
                    }
                }),
            )
        };
        let seed_controls = UiSurface::row_wrap()
            .gap_2()
            .child(UiSurface::checkbox(
                "swarm-seeding-toggle",
                "Allow seeding",
                seeding_on,
                sw.is_busy(SwarmGen::StopSeeds)
                    || (!seeding_on && (!downloads.p2p_allowed() || !policy_hydrated)),
                cx.listener(|t, ch, _, cx| {
                    if *ch && t.swarm_live_policy(false, cx).is_none() {
                        return;
                    }
                    t.update_local_ui(cx, |s| {
                        s.swarm_seeding_enabled = *ch;
                        if !*ch {
                            s.swarm_endangered_rescue = false;
                        }
                    });
                    if *ch {
                        t.check_swarm_seed_permissions(false, cx);
                    } else {
                        t.persist_swarm_seeding_policy_async(SeedSetting::Rescue, cx);
                        t.stop_active_swarm_seeds_async(cx);
                    }
                }),
            ))
            .child(UiSurface::quiet(format!("Upload: {cap} KiB/s"), cx))
            .child(adj(
                "swarm-cap-down",
                "-256 KiB/s",
                cap <= 128,
                SeedSetting::UploadCap,
                |s| s.swarm_upload_kib_s = s.swarm_upload_kib_s.saturating_sub(256).max(128),
            ))
            .child(adj(
                "swarm-cap-up",
                "+256 KiB/s",
                cap >= 16_384,
                SeedSetting::UploadCap,
                |s| s.swarm_upload_kib_s = (s.swarm_upload_kib_s + 256).min(16_384),
            ))
            .child(UiSurface::quiet(format!("Budget: {budget} GiB"), cx))
            .child(adj(
                "swarm-budget-down",
                "-10 GiB",
                budget <= 10,
                SeedSetting::StorageBudget,
                |s| {
                    s.swarm_storage_budget_gib =
                        s.swarm_storage_budget_gib.saturating_sub(10).max(10)
                },
            ))
            .child(adj(
                "swarm-budget-up",
                "+10 GiB",
                budget >= 1000,
                SeedSetting::StorageBudget,
                |s| s.swarm_storage_budget_gib = (s.swarm_storage_budget_gib + 10).min(1000),
            ))
            .child(UiSurface::checkbox(
                "swarm-rescue-toggle",
                "Endangered rescue",
                rescue,
                !rescue
                    && (!seeding_on
                        || !downloads.p2p_allowed()
                        || !policy_hydrated
                        || downloads.starting),
                cx.listener(|t, ch, _, cx| {
                    if *ch && t.swarm_live_policy(false, cx).is_none() {
                        return;
                    }
                    t.update_local_ui(cx, |s| {
                        s.swarm_endangered_rescue = *ch && s.swarm_seeding_enabled
                    });
                    t.persist_swarm_seeding_policy_async(SeedSetting::Rescue, cx);
                    if !*ch {
                        swarm_ui_entity(&t.window_id, cx).update(cx, |s, _| s.cancel_rescue());
                    }
                    t.check_swarm_seed_permissions(*ch, cx);
                }),
            ));
        type SyncSpec = (
            &'static str,
            SwarmGen,
            &'static str,
            &'static str,
            &'static str,
            Btn,
            fn(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>),
        );
        const SYNC_SPECS: [SyncSpec; 6] = [
            (
                "swarm-sync-snapshot-btn",
                SwarmGen::SnapshotSync,
                "Syncing…",
                "Sync OpenFace (.onion)",
                "Sync OpenFace Snapshot",
                Btn::Primary,
                WorkspaceWindow::trigger_openface_snapshot_sync,
            ),
            (
                "swarm-live-browse-btn",
                SwarmGen::LiveBrowse,
                "Browsing…",
                "Browse Mirror (Tor)",
                "Browse Live Mirror",
                Btn::Ghost,
                WorkspaceWindow::trigger_openface_live_browse,
            ),
            (
                "swarm-endangered-btn",
                SwarmGen::Endangered,
                "Loading…",
                "Endangered (<3)",
                "Endangered (<3)",
                Btn::Ghost,
                WorkspaceWindow::trigger_openface_endangered_fetch,
            ),
            (
                "swarm-pirateface-load-btn",
                SwarmGen::PirateFace,
                "Loading…",
                "PirateFace Spotlight",
                "PirateFace Spotlight",
                Btn::Ghost,
                WorkspaceWindow::trigger_pirateface_home_fetch,
            ),
            (
                "swarm-nostrface-load-btn",
                SwarmGen::NostrFace,
                "Loading NostrFace…",
                "NostrFace (.onion)",
                "NostrFace Catalog",
                Btn::Ghost,
                WorkspaceWindow::trigger_nostrface_catalog_fetch,
            ),
            (
                "swarm-nostr-relays-btn",
                SwarmGen::NostrRelay,
                "Querying…",
                "Relays (.onion)",
                "Query Relays",
                Btn::Ghost,
                WorkspaceWindow::trigger_nostrface_relay_fetch,
            ),
        ];
        let (busy_dedupe, busy_cs) = (
            sw.is_busy(SwarmGen::Dedupe),
            sw.is_busy(SwarmGen::CrossSeed),
        );
        let cache_controls = UiSurface::row_wrap()
            .children(SYNC_SPECS.into_iter().map(|(id, slot, b_l, t_l, l, k, f)| {
                let b = sw.is_busy(slot);
                Btn::of(
                    id,
                    Format::pick(b, b_l, Format::pick(via_tor_eff, t_l, l)),
                    k,
                    !browse_ok || b,
                    cx.listener(move |t, _, _, cx| f(t, cx)),
                )
            }))
            .child(UiSurface::checkbox(
                "swarm-cow-toggle",
                "OS CoW",
                u.swarm_cow_cross_seed,
                false,
                cx.listener(|t, ch, _, cx| t.update_local_ui(cx, |s| s.swarm_cow_cross_seed = *ch)),
            ))
            .child(Btn::of(
                "swarm-cache-dedupe",
                Format::pick(busy_dedupe, "Scanning…", "Dedupe Cache"),
                Btn::Ghost,
                busy_dedupe,
                cx.listener(|t, _, _, cx| t.trigger_swarm_dedupe(false, cx)),
            ))
            .child(Btn::of(
                "swarm-cross-seed-scan",
                Format::pick(busy_cs, "Scanning…", "Cross-Seed Scan"),
                Btn::Ghost,
                busy_cs,
                cx.listener(|t, _, _, cx| t.trigger_swarm_cross_seed_scan(cx)),
            ))
            .child(Btn::ghost(
                "swarm-refresh-btn",
                "Refresh",
                cx.listener(|t, _, _, cx| t.refresh_swarm_runtime_async(cx)),
            ));
        let transport_strip = choice_strip(
            "swarm-transport",
            &[
                (SwarmTransportMode::ParallelHttps8x, "8x Parallel HTTPS"),
                (SwarmTransportMode::ConfinedP2p, "Confined P2P"),
            ],
            transport,
            |t, m, cx| {
                t.update_local_ui(cx, |s| s.swarm_transport = m);
                if m == SwarmTransportMode::ParallelHttps8x {
                    t.set_pending_p2p_target(None, cx);
                }
            },
            cx,
        );
        FormPageBuilder::new("swarm-controls-wrap")
            .bare_section("swarm-transport-group", cx)
            .sub("Transfer Transport", transport_sub, transport_strip, cx)
            .child(mirror_row)
            .child(quant_row)
            .sub(
                "Confined P2P seeding",
                concat!(
                    "Seeding exposes your IP address. Rescue shares one eligible installed ",
                    "bundle with fewer than 3 seeders, within your budget. Caps apply to new seeds.",
                ),
                seed_controls,
                cx,
            )
            .sub(
                "Catalog Sync, Live Mirror, Relays & Cache Tools",
                concat!(
                    "Sync offline snapshots, browse NostrFace/live mirrors, query Nostr relays ",
                    "(all support Tor .onion in Anonymous cloud), rescue endangered models ",
                    "(<3 seeders), or deduplicate caches.",
                ),
                cache_controls,
                cx,
            )
            .finish(cx)
    }

    fn render_swarm_reports_and_transfers(
        sw: &SwarmUiState,
        active_n: usize,
        cow_cross_seed: bool,
        name_limit: usize,
        cx: &Context<Self>,
    ) -> Div {
        let live_transfers = &sw.live_transfers;
        UiSurface::col()
            .when_some(sw.last_adopted.as_ref(), |el, adopted| {
                let adopted_open = adopted.clone();
                el.child(
                    model_card(
                        "swarm-adopted-chat-card",
                        format!(
                            "Ready for Local Chat · {}",
                            Format::middle_truncate(&adopted.display_name, name_limit)
                        ),
                        format!(
                            "model_id: {} · file: {} · format: {} · {}",
                            Format::middle_truncate(&adopted.model_id, name_limit),
                            Format::middle_truncate(&adopted.filename, name_limit),
                            adopted.format.to_uppercase(),
                            Format::bytes(adopted.total_bytes)
                        ),
                        cx,
                    )
                    .child(Btn::pair(
                        Btn::act(
                            "swarm-open-adopted-chat",
                            "Use in Chat",
                            Btn::Primary,
                            cx.listener(move |this, _, window, cx| {
                                if this.service.model_share_live_policy_with_epoch().3 {
                                    return;
                                }
                                let _ = this.service.model_share_use_adopted_in_chat(&adopted_open);
                                this.select_sphere(CloakSphere::Chat, window, cx);
                            }),
                        ),
                        Btn::act(
                            "swarm-view-in-local-models",
                            "View in Local Models",
                            Btn::Ghost,
                            cx.listener(|this, _, _, cx| {
                                this.navigate_local_page(LocalPage::Models, cx)
                            }),
                        ),
                    )),
                )
            })
            .when(!live_transfers.is_empty(), |el| {
                let mut rows: Vec<AnyElement> = Vec::new();
                if active_n > 0 {
                    rows.push(Row::action(
                        "Active Swarm Transfers",
                        format!(
                            "{} running inside Cloak's transfer boundary.",
                            Format::plural(active_n, "transfer", "transfers")
                        ),
                        (
                            "swarm-stop-all-btn",
                            "Stop All Transfers",
                            Btn::Danger,
                            sw.is_busy(SwarmGen::Stop),
                        ),
                        cx.listener(|this, _, _, cx| {
                            this.stop_swarm_transfers_async(None, None, cx)
                        }),
                        cx,
                    ));
                }
                let active = live_transfers
                    .iter()
                    .filter(|t| is_active_transfer_phase(&t.phase));
                let finished = live_transfers
                    .iter()
                    .filter(|t| !is_active_transfer_phase(&t.phase));
                rows.extend(
                    active
                        .chain(finished)
                        .take(active_n.max(8))
                        .enumerate()
                        .map(|(ix, tr)| {
                            render_live_transfer_row(ix, tr, sw, name_limit, cx).into_any_element()
                        }),
                );
                el.child(UiSurface::group_rows(
                    "swarm-live-transfers-group",
                    rows,
                    cx,
                ))
            })
            .when_some(sw.last_dedupe_report.as_ref(), |el, d| {
                let has_dups = d.dry_run && d.duplicate_files > 0 && !sw.is_busy(SwarmGen::Dedupe);
                el.child(
                    model_card(
                        "swarm-dedupe-report-card",
                        format!(
                            "Weight Cache Dedupe · {} scanned · {} duplicate(s)",
                            Format::thousands(d.files_scanned as u64),
                            Format::thousands(d.duplicate_files as u64)
                        ),
                        format!(
                            "Reclaimable: {} · Reclaimed: {} · {}",
                            Format::bytes(d.reclaimable_bytes),
                            Format::bytes(d.reclaimed_bytes),
                            d.note
                        ),
                        cx,
                    )
                    .when(has_dups, |card| {
                        card.child(
                            UiSurface::row_wrap()
                                .gap_2()
                                .child(Btn::of(
                                    "swarm-cache-dedupe-apply",
                                    format!(
                                        "Apply OS CoW Dedupe ({})",
                                        Format::bytes(d.reclaimable_bytes)
                                    ),
                                    Btn::Primary,
                                    !cow_cross_seed,
                                    cx.listener(|this, _, _, cx| {
                                        this.trigger_swarm_dedupe(true, cx)
                                    }),
                                ))
                                .when(!cow_cross_seed, |r| {
                                    r.child(UiSurface::quiet(
                                        "Enable OS CoW above to apply Copy-on-Write deduplication.",
                                        cx,
                                    ))
                                }),
                        )
                    }),
                )
            })
            .when_some(sw.last_cross_seed_report.as_ref(), |el, cs| {
                let ingestable = cs
                    .matches
                    .iter()
                    .filter(|m| m.full_match && m.seeding_eligible && !m.already_installed)
                    .take(4);
                el.child(
                    model_card(
                        "swarm-cross-seed-report-card",
                        format!(
                            "Local Cross-Seed Scan · {} repo match(es) · {} full",
                            Format::thousands(cs.stats.matched_repos as u64),
                            Format::thousands(cs.stats.full_repos as u64)
                        ),
                        format!(
                            "Visited {} file(s) across {} cache dir(s); {} matched.",
                            Format::thousands(cs.stats.files_visited as u64),
                            cs.scanned_dirs.len(),
                            Format::bytes(cs.stats.matched_bytes)
                        ),
                        cx,
                    )
                    .children(ingestable.enumerate().map(|(ix, m)| {
                        let (v2, repo, files) = (
                            m.infohash_v2.clone(),
                            m.repo_id.clone(),
                            m.matched_files.clone(),
                        );
                        Row::sub(
                            Format::middle_truncate(&m.repo_id, name_limit),
                            format!(
                                "{} · {} · permissive license ready for isolated CoW ingest",
                                Format::bytes(m.matched_bytes),
                                m.license.as_deref().unwrap_or("License unspecified")
                            ),
                            Btn::of(
                                format!("swarm-cross-seed-ingest-{ix}-{}", m.infohash_v2),
                                "CoW Ingest",
                                Btn::Primary,
                                !cow_cross_seed || sw.is_busy(SwarmGen::CrossSeed),
                                cx.listener(move |this, _, _, cx| {
                                    this.trigger_swarm_cross_seed_ingest(
                                        repo.clone(),
                                        v2.clone(),
                                        files.clone(),
                                        cx,
                                    )
                                }),
                            ),
                            cx,
                        )
                    })),
                )
            })
            .when_some(sw.last_hf_export.as_ref(), |el, hf| {
                el.child(model_card(
                    "swarm-hf-export-card",
                    format!(
                        "Exported to Hugging Face Cache · {}",
                        Format::middle_truncate(&hf.repo_id, name_limit)
                    ),
                    format!(
                        "{} ({}) · {} CoW clone(s), {} atomic copy(ies) · {}",
                        Format::plural(hf.files_written, "file", "files"),
                        Format::bytes(hf.total_bytes),
                        hf.cow_clones,
                        hf.atomic_copies,
                        Format::middle_truncate(&hf.repo_cache_dir, name_limit)
                    ),
                    cx,
                ))
            })
            .when_some(sw.last_ollama_export.as_ref(), |el, ol| {
                let cmd = ol.command_hint.clone();
                el.child(
                    model_card(
                        "swarm-ollama-export-card",
                        format!(
                            "Prepared Ollama Modelfile · {}",
                            Format::middle_truncate(&ol.model_name, name_limit)
                        ),
                        format!(
                            "Isolated GGUF + owner-only Modelfile ready: {}",
                            Format::middle_truncate(&ol.command_hint, name_limit)
                        ),
                        cx,
                    )
                    .child(Btn::act(
                        "swarm-ollama-copy-cmd",
                        "Copy ollama create command",
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                            this.set_local_status_notice(
                                format!("Copied Ollama command: {cmd}"),
                                cx,
                            );
                        }),
                    )),
                )
            })
    }

    fn render_swarm_tools_section(
        ui: &LocalUiState,
        sw: &SwarmUiState,
        downloads: SwarmDownloads,
        cx: &Context<Self>,
    ) -> Div {
        let tool = |title: &'static str,
                    id: &'static str,
                    input: &Option<Entity<InputState>>,
                    button: Button| {
            UiSurface::col()
                .px_3()
                .py_2()
                .child(UiSurface::heading_sm(title))
                .child(UiSurface::input_bar(id, input.as_ref(), button))
        };
        let verify = tool(
            "Signed Nostr KIND:2003 or OpenFace BEP-44 JSON",
            "swarm-pointer-input",
            &ui.swarm_pointer_input,
            Btn::act(
                "swarm-pointer-verify",
                "Verify Offline",
                Btn::Ghost,
                cx.listener(|t, _, _, cx| t.verify_swarm_pointer(cx)),
            ),
        )
        .when_some(sw.verified_pointer.as_ref(), |row, p| {
            row.child(render_swarm_pointer(p, downloads, cx))
        });
        let find = tool(
            "Local file provenance",
            "swarm-offline-sha256-input",
            &ui.swarm_offline_sha256_input,
            Btn::act(
                "swarm-sha256-find",
                "Find SHA-256",
                Btn::Ghost,
                cx.listener(|t, _, _, cx| t.find_swarm_sha256(cx)),
            ),
        )
        .when_some(sw.sha256_lookup.as_ref(), |row, hits| {
            row.child(render_swarm_provenance(hits, downloads.name_limit, cx))
        });
        let fetching = sw.is_busy(SwarmGen::PirateFaceLookup);
        let lookup = tool(
            "Exact PirateFace repository",
            "swarm-pirateface-repo-input",
            &ui.swarm_pirateface_repo_input,
            Btn::of(
                "swarm-pirateface-lookup",
                Format::pick(fetching, "Looking up…", "Lookup PirateFace"),
                Btn::Ghost,
                !downloads.online_ok || fetching,
                cx.listener(|t, _, _, cx| t.trigger_pirateface_lookup(cx)),
            ),
        )
        .when_some(sw.pirateface_lookup.as_ref(), |row, l| {
            let target = pf_target(
                &l.repo_id,
                Some((&l.api_base, l.active_quant.as_deref())),
                l.license.as_deref(),
                Some(&l.revision),
                Some(&l.infohash),
                Some(&l.manifest_fingerprint),
            );
            let issue = if l.torrent_url.is_none() {
                Some("No torrent available")
            } else if !l.hf_backed && !downloads.p2p {
                Some("Requires confined P2P")
            } else {
                None
            };
            let warnings = swarm_warnings(
                l.typosquat_of.as_deref(),
                l.pickle_warning_files.len(),
                l.has_python_code || !l.python_warning_files.is_empty(),
                issue,
            );
            let witness = Format::pick(
                l.openface_witness_verified,
                "OpenFace witness verified",
                "No OpenFace witness",
            );
            row.child(Row::custom(
                Format::middle_truncate(&l.repo_id, downloads.name_limit),
                Some(
                    format!(
                        "{witness} · rev {}{warnings}",
                        Format::middle_truncate(&l.revision, 14)
                    )
                    .into(),
                ),
                downloads.button(
                    "swarm-pf-exact-dl".into(),
                    target,
                    true,
                    issue.is_some(),
                    cx,
                ),
                cx,
            ))
            .child(swarm_hashes(
                "swarm-pf-exact-sha256",
                format!("Manifest SHA-256\n{}", l.manifest_fingerprint),
                cx,
            ))
        });
        FormPageBuilder::group_section(
            "swarm-tools-group",
            "Offline Verification & Exact Lookups",
            Some(
                "Verification and SHA-256 search stay on this device. PirateFace uses Private cloud."
                    .into(),
            ),
            [
                verify.into_any_element(),
                find.into_any_element(),
                lookup.into_any_element(),
            ],
            None,
            cx,
        )
    }

    fn spawn_swarm_report<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
        &self,
        slot: SwarmGen,
        dest: fn(&mut SwarmUiState) -> &mut Option<T>,
        failure: impl std::fmt::Display + 'static,
        work: impl FnOnce() -> Result<T, E> + Send + 'static,
        summarize: impl FnOnce(&T) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_swarm_bg(
            slot,
            |_| {},
            work,
            move |s, res| {
                let notice = match res {
                    Ok(report) => summarize(dest(s).insert(report)),
                    Err(err) => format!("{failure}: {err}"),
                };
                (Some(notice), false)
            },
            cx,
        );
    }

    fn trigger_swarm_dedupe(&mut self, apply_cow: bool, cx: &mut Context<Self>) {
        if apply_cow
            && !local_ui_entity(&self.window_id, cx)
                .read(cx)
                .swarm_cow_cross_seed
        {
            return self.set_local_status_notice(
                "Enable OS CoW before applying Copy-on-Write cache deduplication.".into(),
                cx,
            );
        }
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Dedupe,
            |s| &mut s.last_dedupe_report,
            "Weight cache dedupe failed",
            move || {
                svc.model_share_service()
                    .dedupe_local_weights(&[], apply_cow)
            },
            move |r| {
                if apply_cow {
                    format!(
                        "CoW dedupe finished: {} file(s) deduplicated, {} reclaimed.",
                        r.files_deduped,
                        Format::bytes(r.reclaimed_bytes)
                    )
                } else {
                    format!(
                        "Dedupe dry-run scanned {} file(s): {} duplicate(s), {} reclaimable.",
                        Format::thousands(r.files_scanned as u64),
                        Format::thousands(r.duplicate_files as u64),
                        Format::bytes(r.reclaimable_bytes)
                    )
                }
            },
            cx,
        );
    }

    fn trigger_swarm_cross_seed_scan(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::CrossSeed,
            |s| &mut s.last_cross_seed_report,
            "Cross-seed scan unavailable",
            move || {
                let share = svc.model_share_service();
                let dirs: Vec<PathBuf> = share.discover_model_cache_dirs().into_iter().map(|r| PathBuf::from(r.path)).collect();
                if dirs.is_empty() {
                    return Err("No external model cache directories found (HF, LM Studio, Ollama, llama.cpp).".to_owned());
                }
                share.scan_cross_seed_dirs(&dirs).map_err(|e| e.to_string())
            },
            |r| {
                format!(
                    "Cross-seed scan visited {} file(s): {} repo match(es) ({} full).",
                    Format::thousands(r.stats.files_visited as u64),
                    Format::thousands(r.stats.matched_repos as u64),
                    Format::thousands(r.stats.full_repos as u64),
                )
            },
            cx,
        );
    }

    fn trigger_swarm_cross_seed_ingest(
        &mut self,
        repo_id: String,
        infohash_v2: String,
        matched_files: Vec<CrossSeedMatchedFile>,
        cx: &mut Context<Self>,
    ) {
        if !local_ui_entity(&self.window_id, cx)
            .read(cx)
            .swarm_cow_cross_seed
        {
            return self.set_local_status_notice(
                "Enable OS CoW before ingesting local weights into Cloak's isolated Swarm store."
                    .into(),
                cx,
            );
        }
        let svc = self.service.clone();
        self.spawn_swarm_bg(
            SwarmGen::CrossSeed,
            |_| {},
            move || {
                svc.model_share_service()
                    .ingest_cross_seed_repo(&infohash_v2, &matched_files)
            },
            move |_, res| match res {
                Ok(ing) => (
                    Some(format!(
                        "CoW-ingested {} ({}, {} clone(s), {} copy(ies)) as verified bundle {}.",
                        ing.repo_id,
                        Format::bytes(ing.total_bytes),
                        ing.cow_clones,
                        ing.atomic_copies,
                        ing.install_id
                    )),
                    true,
                ),
                Err(err) => (
                    Some(format!("CoW ingest refused for {repo_id}: {err}")),
                    false,
                ),
            },
            cx,
        );
    }

    fn trigger_swarm_hf_export(&mut self, install_id: String, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Export,
            |s| &mut s.last_hf_export,
            format!("HF cache export failed for {install_id}"),
            move || {
                svc.model_share_service()
                    .export_install_to_hf_cache(&install_id, None, true)
            },
            |r| {
                format!(
                    "Exported {} to Hugging Face cache ({}, {} CoW clones).",
                    r.repo_id,
                    Format::bytes(r.total_bytes),
                    r.cow_clones
                )
            },
            cx,
        );
    }

    fn trigger_swarm_ollama_export(&mut self, install_id: String, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        self.spawn_swarm_report(
            SwarmGen::Export,
            |s| &mut s.last_ollama_export,
            format!("Ollama export failed for {install_id}"),
            move || {
                svc.model_share_service()
                    .export_install_to_ollama(&install_id, None, false)
            },
            |r| {
                format!(
                    "Prepared Ollama Modelfile for {} ({}).",
                    r.model_name, r.modelfile_path
                )
            },
            cx,
        );
    }
}

#[cfg(feature = "pack-p2p-serving")]
enum SwarmCatalog {
    Live(Vec<OpenFaceBrowseRow>, bool),
    Preview(Vec<SwarmCatalogRow>),
}

#[cfg(feature = "pack-p2p-serving")]
fn non_empty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[cfg(feature = "pack-p2p-serving")]
fn pf_target(
    repo_id: &str,
    api_quant: Option<(&str, Option<&str>)>,
    license: Option<&str>,
    rev: Option<&str>,
    ih: Option<&str>,
    fp: Option<&str>,
) -> PendingSwarmTarget {
    PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
        api_base: api_quant.map(|(a, _)| a.to_owned()),
        repo_id: repo_id.to_owned(),
        quant: api_quant.and_then(|(_, q)| q.map(str::to_owned)),
        license_hint: license.map(str::to_owned),
        expected_revision: rev.map(str::to_owned),
        expected_infohash: ih.map(str::to_owned),
        expected_manifest_fingerprint: fp.map(str::to_owned),
        ..Default::default()
    }))
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_p2p_confirm_card(
    target: &PendingSwarmTarget,
    downloads: SwarmDownloads,
    include_patterns: &[String],
    allow_dht: bool,
    cx: &Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let target_go = target.clone();
    let filter_note = if include_patterns.is_empty() {
        "Full archive".to_owned()
    } else {
        format!("Selective quant filter: {}", include_patterns.join(", "))
    };
    model_card(
        "swarm-p2p-confirm-card",
        format!(
            "Confirm Confined P2P Download · {} ({})",
            Format::middle_truncate(target.repo_id(), downloads.name_limit),
            target.source_label(),
        ),
        format!(
            concat!(
                "Confined P2P downloads run with uploads disabled inside OS confinement, but ",
                "still expose your IP address to public trackers and peers. Seeding remains OFF ",
                "unless separately enabled. ({} · {}.)",
            ),
            filter_note,
            Format::pick(allow_dht, "Mainline DHT: ON (opt-in)", "Mainline DHT: OFF"),
        ),
        cx,
    )
    .child(Btn::pair(
        Btn::of(
            "swarm-p2p-confirm-go",
            "Download via Confined P2P",
            Btn::Primary,
            !downloads.p2p_allowed() || downloads.starting,
            cx.listener(move |this, _, _, cx| {
                this.start_swarm_download_target(
                    target_go.clone(),
                    DownloadTransportMode::P2pConfined,
                    true,
                    cx,
                );
            }),
        )
        .tooltip(target.repo_id().to_owned()),
        Btn::act(
            "swarm-p2p-confirm-cancel",
            "Cancel",
            Btn::Ghost,
            cx.listener(|this, _, _, cx| this.set_pending_p2p_target(None, cx)),
        ),
    ))
}

#[cfg(feature = "pack-p2p-serving")]
fn swarm_hashes(id: &'static str, text: String, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(format!("{id}-scroll"))
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .child(
            UiSurface::selectable_mono(id, text, cx)
                .w_auto()
                .flex_shrink_0()
                .whitespace_nowrap(),
        )
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_pointer(
    pointer: &VerifiedServerlessPointer,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let summary =
        |repo: &str, publisher: &str, trusted: bool, v1: &str, v2: &str, detail: String| {
            let tone = if trusted {
                PrivacyBadgeTone::Neutral
            } else {
                PrivacyBadgeTone::Caution
            };
            UiSurface::col()
                .child(UiSurface::row_wrap().child(StatusPill::privacy(
                    Format::pick(trusted, publisher, "Signed · Unknown publisher"),
                    tone,
                    cx,
                )))
                .child(UiSurface::heading_sm(Format::middle_truncate(
                    repo,
                    downloads.name_limit,
                )))
                .child(UiSurface::quiet(detail, cx))
                .child(swarm_hashes(
                    "swarm-pointer-hashes",
                    format!("Infohash v1\n{v1}\nInfohash v2\n{v2}"),
                    cx,
                ))
        };
    let (repo, p) = match pointer {
        VerifiedServerlessPointer::Bep44(p) => ("BEP-44 · Repository not included", p),
        VerifiedServerlessPointer::NostrNip35(e) => (e.repo_id.as_str(), &e.witness_pointer),
        VerifiedServerlessPointer::NostrFace(e) => {
            return summary(
                &e.repo_id,
                "Official NostrFace indexer",
                e.trusted_official_indexer,
                &e.infohash_v1,
                &e.infohash_v2,
                format!(
                    "{}{}",
                    Format::pick(e.seeding_eligible, "SPDX seedable", "download-only"),
                    nostrface_warnings(e)
                ),
            )
            .child(UiSurface::row_wrap().child(downloads.button(
                "swarm-pointer-dl".into(),
                PendingSwarmTarget::nostrface(e),
                e.trusted_official_indexer,
                false,
                cx,
            )));
        }
    };
    let mut detail = format!(
        "download-only{}",
        swarm_warnings(None, 0, p.has_python_code, None)
    );
    if p.has_pickle_files {
        detail.push_str(" · ⚠ Contains pickle files");
    }
    summary(
        repo,
        "Official OpenFace witness",
        p.trusted_official_witness,
        &p.infohash_v1,
        &p.infohash_v2,
        detail,
    )
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_provenance(hits: &OfflineSha256LookupResult, name_limit: usize, cx: &App) -> Div {
    if hits.openface_matches.is_empty() && hits.nostrface_matches.is_empty() {
        return UiSurface::quiet("No local provenance matches found.", cx);
    }
    let mut rows = UiSurface::col().child(UiSurface::quiet(
        format!(
            "SHA-256 · {}",
            Format::middle_truncate(&hits.query_sha256, 22)
        ),
        cx,
    ));
    let add = |repo: &str, path: &str, rev: &str, badge: &str| {
        Row::custom(
            Format::middle_truncate(repo, name_limit),
            Some(
                format!(
                    "{} · rev {}",
                    Format::middle_truncate(path, name_limit),
                    Format::middle_truncate(rev, 14)
                )
                .into(),
            ),
            StatusPill::privacy(badge, PrivacyBadgeTone::Neutral, cx),
            cx,
        )
    };
    for h in &hits.openface_matches {
        rows = rows.child(add(
            &h.repo_id,
            &h.file_path,
            &h.revision,
            Format::pick(
                h.locally_verified_witnesses > 0,
                "OpenFace · Witness verified",
                "OpenFace · No witness",
            ),
        ));
    }
    for h in &hits.nostrface_matches {
        let e = &h.event;
        let badge = Format::pick(
            e.trusted_official_indexer,
            "NostrFace · Official signer",
            "NostrFace · Unknown signer",
        );
        if e.infohash_v2.eq_ignore_ascii_case(&hits.query_sha256) {
            rows = rows.child(add(&e.repo_id, "Bundle infohash v2", &e.revision, badge));
        }
        for f in &e.files {
            if f.sha256.eq_ignore_ascii_case(&hits.query_sha256) {
                rows = rows.child(add(&e.repo_id, &f.path, &e.revision, badge));
            }
        }
    }
    rows
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_pirateface_section(
    pf: &PirateFaceHomeResponse,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    if pf.spotlights.is_empty() {
        let hint = if pf.note.trim().is_empty() {
            "Try PirateFace Spotlight again later.".to_owned()
        } else {
            pf.note.clone()
        };
        return div()
            .child(EmptyState::new("swarm-pf-empty", "No Spotlight listings", hint).render(cx));
    }
    let rows: Vec<_> = pf
        .spotlights
        .iter()
        .take(6)
        .enumerate()
        .map(|(ix, sp)| {
            let (id, repo_q) = (
                format!("{ix}-{}-{}", sp.repo_id, sp.infohash),
                sp.repo_id.clone(),
            );
            let target = pf_target(
                &sp.repo_id,
                None,
                sp.license.as_deref(),
                None,
                non_empty(&sp.infohash),
                None,
            );
            vrow_line(
                format!("swarm-pf-spot-{ix}"),
                format!(
                    "Spotlight · {}",
                    Format::middle_truncate(&sp.repo_id, downloads.name_limit)
                ),
                format!(
                    "{} · {} · {} · {}",
                    Format::bytes(sp.size_bytes),
                    Format::plural(sp.seeders as usize, "seeder", "seeders"),
                    sp.license.as_deref().unwrap_or("license unspecified"),
                    target.verification(sp.openface_witness_verified)
                ),
                Btn::pair(
                    Btn::act(
                        format!("swarm-pf-q-{id}"),
                        "Quants…",
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_pirateface_repo_lookup(repo_q.clone(), cx)
                        }),
                    ),
                    downloads.button(format!("swarm-pf-dl-{id}"), target, true, false, cx),
                ),
                cx,
            )
            .into_any_element()
        })
        .collect();
    FormPageBuilder::group_section(
        "swarm-pirateface-group",
        "PirateFace Spotlight",
        Some(pf.note.clone().into()),
        rows,
        None,
        cx,
    )
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_nostrface_section(
    nf: &NostrFaceCatalogResponse,
    query: &str,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let matches = |f: &str| query.is_empty() || f.to_lowercase().contains(query);
    let rows: Vec<_> = nf
        .entries
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let e = &it.event;
            matches(&e.repo_id) || matches(&e.infohash_v1) || matches(&e.infohash_v2)
        })
        .take(6)
        .map(|(ix, it)| {
            let e = &it.event;
            let target = PendingSwarmTarget::nostrface(e);
            let warnings = nostrface_warnings(e);
            let title = format!(
                "{}{}",
                Format::pick(warnings.is_empty(), "", "⚠ "),
                Format::middle_truncate(&e.repo_id, downloads.name_limit)
            );
            let sub = format!(
                "{} · {} · {} · {} · {}{warnings}",
                Format::bytes(e.total_size_bytes),
                Format::plural(it.seeders as usize, "seeder", "seeders"),
                Format::end_truncate(
                    e.license.as_deref().unwrap_or("license unspecified"),
                    downloads.name_limit
                ),
                Format::pick(e.seeding_eligible, "SPDX seedable", "download-only"),
                target.verification(it.openface_witness_verified)
            );
            let right = UiSurface::row_wrap()
                .child(StatusPill::privacy(
                    nostrface_format_hint(e),
                    PrivacyBadgeTone::Neutral,
                    cx,
                ))
                .child(downloads.button(
                    format!("swarm-nf-dl-{ix}"),
                    target,
                    e.trusted_official_indexer || it.openface_witness_verified,
                    false,
                    cx,
                ));
            Row::custom(title, Some(sub.into()), right, cx)
                .id(format!("swarm-nf-{ix}"))
                .into_any_element()
        })
        .collect();
    let src = if nf.not_modified {
        "Cache up to date"
    } else if nf.from_cache {
        "Offline cache"
    } else {
        "Live catalog"
    };
    let note = format!(
        "{src} · {} · {} · {}",
        Format::pick(nf.via_tor, "Tor", "Direct"),
        Format::middle_truncate(&nf.api_base, downloads.name_limit),
        Format::end_truncate(&nf.note, 120)
    );
    if rows.is_empty() {
        return div().child(
            EmptyState::new(
                "swarm-nf-empty",
                format!(
                    "NostrFace · {}",
                    Format::pick(
                        query.is_empty(),
                        "No listings",
                        "No matches. Try another search."
                    )
                ),
                note,
            )
            .render(cx),
        );
    }
    FormPageBuilder::group_section(
        "swarm-nf-group",
        "NostrFace",
        Some(note.into()),
        rows,
        None,
        cx,
    )
}

#[cfg(feature = "pack-p2p-serving")]
fn render_swarm_catalog_section(
    catalog: SwarmCatalog,
    downloads: SwarmDownloads,
    narrow_320: bool,
    swarm_scroll: &VirtualListScrollHandle,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    match catalog {
        SwarmCatalog::Live(rows, has_cat) => render_virtual_or_empty(
            rows,
            (
                "swarm-empty-state",
                Format::pick(
                    has_cat,
                    "No matching models",
                    "No cached OpenFace snapshot entries on this device",
                ),
                Format::pick(
                    has_cat,
                    "Try another search or clear the filter.",
                    "Sync OpenFace in Private cloud or Anonymous cloud to browse the catalog offline.",
                ),
                None,
            ),
            "swarm-catalog-virtual",
            (if narrow_320 { 132.0 } else { 88.0 }, 340.0),
            swarm_scroll,
            cx,
            move |_, row, ix, _, cx| {
                let it = &row.item;
                let target = PendingSwarmTarget::OpenFaceSelection(Box::new(row.selection.clone()));
                let url = if it.upstream_url.is_empty() {
                    format!("https://huggingface.co/{}", it.repo_id)
                } else {
                    it.upstream_url.clone()
                };
                let warn = swarm_warnings(
                    it.typosquat_of.as_deref(),
                    it.pickle_warning_files.len(),
                    it.has_python_code,
                    row.download_issue.as_deref(),
                );
                vrow_line(
                    format!("swarm-row-{ix}"),
                    Format::middle_truncate(&it.repo_id, if narrow_320 { 28 } else { 64 }),
                    format_swarm_catalog_row_meta(it, &url, &warn, narrow_320),
                    downloads.button(
                        format!("swarm-dl-{ix}"),
                        target,
                        it.locally_verified_witnesses > 0,
                        row.download_issue.is_some(),
                        cx,
                    ),
                    cx,
                )
            },
        ),
        SwarmCatalog::Preview(rows) => render_virtual_or_empty(
            rows,
            (
                "swarm-empty-state",
                "No OpenFace witness entries match",
                "Clear the search filter or switch /break-ui mode.",
                None,
            ),
            "swarm-catalog-virtual",
            (if narrow_320 { 132.0 } else { 86.0 }, 340.0),
            swarm_scroll,
            cx,
            move |_, item, ix, _, cx| {
                let (repo_for_dl, witness_ok) = (item.repo_id.clone(), item.witness_verified);
                vrow_line(
                    format!("swarm-row-{ix}-{}", item.id),
                    Format::middle_truncate(&item.repo_id, if narrow_320 { 28 } else { 64 }),
                    format!(
                        "rev {} · {} · {} · {} · {} · {}",
                        Format::middle_truncate(&item.revision, if narrow_320 { 8 } else { 14 }),
                        item.size_label,
                        Format::plural(item.seeders as usize, "peer", "peers"),
                        item.health_label,
                        Format::pick(
                            witness_ok,
                            "OpenFace Ed25519 verified",
                            "Unverified witness (P2P blocked)",
                        ),
                        Format::middle_truncate(&item.source_url, if narrow_320 { 22 } else { 48 }),
                    ),
                    Btn::of(
                        format!("swarm-dl-{ix}-{}", item.id),
                        downloads.label(),
                        Btn::Primary,
                        !downloads.online_ok || (downloads.p2p && !witness_ok),
                        cx.listener(move |this, _, _, cx| {
                            if !this.require_local_downloads_allowed(cx) {
                                return;
                            }
                            this.set_local_status_notice(
                                format!(
                                    concat!(
                                        "Stress fixture row '{}' is synthetic ",
                                        "(/break-ui mode; switch to Normal for live transfers).",
                                    ),
                                    repo_for_dl,
                                ),
                                cx,
                            );
                        }),
                    ),
                    cx,
                )
            },
        ),
    }
}

#[cfg(feature = "pack-p2p-serving")]
fn render_live_transfer_row(
    ix: usize,
    tr: &LiveTransferStatus,
    sw: &SwarmUiState,
    name_limit: usize,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let active = is_active_transfer_phase(&tr.phase);
    let (total, kind, phase) = (tr.total_bytes, &tr.kind, &tr.phase);
    let pct = percent_u64(tr.downloaded_bytes, total);
    let peers = Format::plural(tr.live_peers, "peer", "peers");
    let detail = if let Some(err) = &tr.error {
        format!(
            "{kind} · {phase} · error: {}",
            Format::end_truncate(err, 96)
        )
    } else if kind == "seed" {
        format!(
            "seed · {phase} · uploaded {} · {}/s up · {peers}",
            Format::bytes(tr.uploaded_bytes),
            Format::bytes(tr.upload_speed_bps)
        )
    } else {
        let size = if total == 0 {
            "unknown size".into()
        } else {
            format!("{} ({pct}%)", Format::bytes(total))
        };
        format!(
            "{kind} · {phase} · {} / {size} · {}/s · {peers}",
            Format::bytes(tr.downloaded_bytes),
            Format::bytes(tr.download_speed_bps)
        )
    };
    let right = if active {
        let stop_id = tr.id.clone();
        let stopping = sw.is_busy(SwarmGen::Stop)
            || tr.phase == "stopping"
            || (kind == "seed" && sw.is_busy(SwarmGen::StopSeeds));
        UiSurface::row_wrap()
            .when(kind == "seed", |row| {
                let id = tr.id.clone();
                let pause = sw
                    .seed_install_id(tr)
                    .filter(|id| sw.installs.contains_key(*id))
                    .map(|id| (id.to_owned(), tr.repo_id.clone()));
                row.child(Btn::of(
                    format!("swarm-pause-{ix}-{id}"),
                    "Pause",
                    Btn::Ghost,
                    stopping || pause.is_none(),
                    cx.listener(move |this, _, _, cx| {
                        this.stop_swarm_transfers_async(Some(id.clone()), pause.clone(), cx)
                    }),
                ))
            })
            .child(Btn::of(
                format!("swarm-stop-transfer-{ix}-{}", tr.id),
                Format::pick(kind == "seed", "Stop", "Cancel"),
                Btn::Danger,
                stopping,
                cx.listener(move |this, _, _, cx| {
                    this.stop_swarm_transfers_async(Some(stop_id.clone()), None, cx)
                }),
            ))
            .into_any_element()
    } else {
        UiSurface::quiet(tr.phase.clone(), cx).into_any_element()
    };
    UiSurface::col()
        .gap_1()
        .child(Row::custom(
            Format::middle_truncate(&tr.repo_id, name_limit),
            Some(detail.into()),
            right,
            cx,
        ))
        .when(active && tr.kind != "seed" && total > 0, |el| {
            el.child(MeterCard::bar(pct, NoticeTone::InfoBlue, cx))
        })
}

#[cfg(feature = "pack-p2p-serving")]
fn render_committed_install_row(
    ix: usize,
    inst: &CommittedInstallRecord,
    seed_block: Option<&'static str>,
    seeding_allowed: bool,
    name_limit: usize,
    sw: &SwarmUiState,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let title = inst.repo_id.as_deref().unwrap_or(&inst.install_id);
    let sub = format!(
        "{} · {} · {} · {}",
        Format::bytes(inst.total_bytes),
        Format::plural(inst.files.len(), "file", "files"),
        Format::end_truncate(
            inst.license_spdx
                .as_deref()
                .unwrap_or("license unspecified"),
            name_limit
        ),
        seed_block.unwrap_or("Eligible for opt-in seeding (off by default)")
    );
    let can_seed = seeding_allowed && seed_block.is_none();
    let (adopting, exporting) = (
        sw.running_adopt_id.as_deref() == Some(inst.install_id.as_str()),
        sw.is_busy(SwarmGen::Export),
    );
    type Act = fn(&mut WorkspaceWindow, String, &mut Context<WorkspaceWindow>);
    let actions: [(&str, &str, Btn, bool, Act); 4] = [
        (
            "swarm-adopt",
            Format::pick(adopting, "Adopting…", "Adopt & Use in Chat"),
            Btn::Primary,
            sw.running_adopt_id.is_some(),
            WorkspaceWindow::adopt_swarm_install_async,
        ),
        (
            "swarm-export-hf",
            "Export HF",
            Btn::Ghost,
            exporting,
            WorkspaceWindow::trigger_swarm_hf_export,
        ),
        (
            "swarm-export-ollama",
            "Export Ollama",
            Btn::Ghost,
            exporting,
            WorkspaceWindow::trigger_swarm_ollama_export,
        ),
        (
            "swarm-seed",
            Format::pick(
                sw.paused_seed_installs.contains(&inst.install_id),
                "Resume Seed",
                "Seed",
            ),
            Btn::Ghost,
            !can_seed,
            WorkspaceWindow::start_swarm_seed_async,
        ),
    ];
    Row::custom(
        Format::middle_truncate(title, name_limit),
        Some(sub.into()),
        UiSurface::row_wrap().children(actions.into_iter().map(|(prefix, lbl, kind, dis, act)| {
            let id_c = inst.install_id.clone();
            Btn::of(
                format!("{prefix}-{ix}-{}", inst.install_id),
                lbl,
                kind,
                dis,
                cx.listener(move |this, _, _, cx| act(this, id_c.clone(), cx)),
            )
            .tooltip(title.to_owned())
        })),
        cx,
    )
}

#[cfg(not(feature = "pack-p2p-serving"))]
mod disabled {
    use crate::spheres::local::break_ui::swarm_rows_for_mode;
    use crate::spheres::local::state::{
        SwarmMirrorChoice, SwarmToolsTab, SwarmTransportMode, local_ui_entity,
    };
    use crate::workspace::WorkspaceWindow;
    use cloak_ui_kit::{BreakUiMode, EmptyState, PageHeader, UiSurface};
    use gpui_kit::*;

    impl WorkspaceWindow {
        pub(crate) fn render_local_swarm_page(
            &self,
            _narrow_320: bool,
            cx: &mut Context<Self>,
        ) -> impl IntoElement {
            let u = local_ui_entity(&self.window_id, cx).read(cx);
            let _ = (
                SwarmTransportMode::ParallelHttps8x,
                SwarmTransportMode::ConfinedP2p,
                SwarmMirrorChoice::OpenFaceCo,
                SwarmMirrorChoice::TorOnion,
                SwarmMirrorChoice::CustomHttps,
                SwarmToolsTab::SeedingPolicy,
                SwarmToolsTab::PackLocalDir,
                SwarmToolsTab::InspectVerify,
                u.swarm_transport,
                u.swarm_mirror,
                u.swarm_via_tor,
                &u.swarm_quant_filter,
                u.swarm_upload_kib_s,
                u.swarm_storage_budget_gib,
                u.swarm_cow_cross_seed,
                u.swarm_tools_tab,
                u.swarm_pack_license,
                u.swarm_sha_include_pf,
                &u.swarm_scroll,
                &u.swarm_filter_input,
                &u.swarm_mirror_custom_input,
                &u.swarm_include_input,
                &u.swarm_pack_dir_input,
                &u.swarm_pack_repo_input,
                &u.swarm_pack_rev_input,
                &u.swarm_inspect_input,
                &u.swarm_sha256_input,
                &u.swarm_offline_sha256_input,
                &u.swarm_serverless_input,
                &u.swarm_pointer_input,
                &u.swarm_pirateface_repo_input,
                swarm_rows_for_mode as fn(BreakUiMode) -> Vec<_>,
            );
            for r in swarm_rows_for_mode(BreakUiMode::Empty) {
                let _ = (
                    &r.id,
                    &r.repo_id,
                    &r.revision,
                    &r.size_label,
                    r.seeders,
                    r.witness_verified,
                    &r.health_label,
                    &r.source_url,
                );
            }
            UiSurface::scroll_pane("local-swarm-page")
                .child(PageHeader::new("Swarm").subtitle("Optional P2P Serving & Swarm pack surface.").render(cx))
                .child(UiSurface::card("local-swarm-pack-disabled", cx).child(
                    EmptyState::new(
                        "local-swarm-pack-disabled-empty",
                        "P2P Serving & Swarm Pack Not Installed",
                        "Enable the `pack-p2p-serving` feature to browse OpenFace/NostrFace catalogs and transfer models via Swarm.",
                    )
                    .render(cx),
                ))
        }
    }
}
