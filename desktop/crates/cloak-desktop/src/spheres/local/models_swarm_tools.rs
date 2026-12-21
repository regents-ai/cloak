//! Modular `Local -> Swarm` tools: Tor/`.onion` mirror selector helpers, Live Browse,
//! Endangered Model Rescue (`< 3` seeders), PirateFace quant picker, Swarm MCP proposal
//! approval inbox, Seeding Policy editor, Pack Local Dir (v1.1), and zero-network
//! Inspect / SHA-256 `find` / BEP-44 & NIP-35 Serverless Pointer verification.

use crate::spheres::local::content_tools::read_input_trimmed;
use crate::spheres::local::models_swarm::{
    PendingSwarmTarget, SwarmDownloads, SwarmGen, SwarmUiState, catalog_notice, model_card,
    swarm_ui_entity,
};
use crate::spheres::local::registry::{
    adaptive_row, blocked_download_reason, render_empty_state, vrow_line,
};
use crate::spheres::local::state::{
    LocalUiState, SwarmMirrorChoice, SwarmToolsTab, local_ui_entity,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::model_share::{
    OPENFACE_TOR_ONION_MIRROR, OpenFaceBrowseQuery, OpenFaceEndangeredResponse,
    PirateFaceHomeResponse, PirateFaceRepoLookup, RemoteLookupStatus, SeedingPolicyConfig,
    SeedingPolicyPreset, SwarmDownloadProposal, SwarmInspectResult, SwarmPirateFaceStartInput,
    VerifiedServerlessPointer,
};
use cloak_ui_kit::{
    Btn, act_btn, action_group, btn, choice_strip, col, end_truncate, format_bytes, grouped_rows,
    human_plural, labeled_checkbox, middle_truncate, pick, quiet_value, row_sub, row_wrap,
};
use gpui_kit::component::input::Input;
use gpui_kit::*;
use std::path::PathBuf;

pub(super) const QUANT_PRESET_CHIPS: &[(&str, &str)] = &[
    ("All files", ""),
    ("Q4_K_M", "*Q4_K_M*"),
    ("Q5_K_M", "*Q5_K_M*"),
    ("Q6_K", "*Q6_K*"),
    ("Q8_0", "*Q8_0*"),
];

const PACK_LICENSES: &[(&str, &str)] = &[
    ("Apache-2.0", "Apache-2.0"),
    ("MIT", "MIT"),
    ("BSD-3-Clause", "BSD-3-Clause"),
    ("CC0-1.0", "CC0-1.0"),
];

/// Parses comma- or whitespace-separated selective quant `--include` glob patterns.
pub(super) fn parse_include_patterns(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .take(16)
        .collect()
}

/// Resolves the effective OpenFace mirror URL and Tor control-plane routing flag.
pub(super) fn resolve_mirror_and_tor(
    ui: &LocalUiState,
    custom_mirror: &str,
    anon_tor: bool,
) -> (Option<String>, bool) {
    match ui.swarm_mirror {
        SwarmMirrorChoice::TorOnion => (Some(OPENFACE_TOR_ONION_MIRROR.into()), true),
        SwarmMirrorChoice::CustomHttps => {
            let trimmed = custom_mirror.trim();
            let mirror = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            (mirror, anon_tor || ui.swarm_via_tor)
        }
        SwarmMirrorChoice::OpenFaceCo => {
            let via_tor = anon_tor || ui.swarm_via_tor;
            let mirror = via_tor.then(|| OPENFACE_TOR_ONION_MIRROR.into());
            (mirror, via_tor)
        }
    }
}

pub(super) fn set_input_text(
    input: &Option<Entity<gpui_kit::component::input::InputState>>,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(inp) = input {
        let val = value.to_owned();
        inp.update(cx, |state, cx| state.set_value(val, window, cx));
    }
}

impl WorkspaceWindow {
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
                "Anonymous cloud requires Tor for catalog lookups. Enable Tor or switch to Private cloud."
                    .into(),
                cx,
            );
            return None;
        }
        Some((profile, offline))
    }

    pub(super) fn current_mirror_and_tor(&self, cx: &mut Context<Self>) -> (Option<String>, bool) {
        let anon_tor = self.session.read(cx).security_profile == SecurityProfile::AnonCloud;
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        let custom = read_input_trimmed(&ui.swarm_mirror_custom_input, cx);
        resolve_mirror_and_tor(ui, &custom, anon_tor)
    }

    pub(super) fn current_include_patterns(&self, cx: &mut Context<Self>) -> Vec<String> {
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let ui = ui_ent.read(cx);
        parse_include_patterns(&read_input_trimmed(&ui.swarm_include_input, cx))
    }

    pub(super) fn trigger_openface_live_browse(&mut self, cx: &mut Context<Self>) {
        let (mirror_url, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) =
            self.check_swarm_browse_policy(via_tor, "live OpenFace browse", cx)
        else {
            return;
        };
        let query_text = read_input_trimmed(
            &local_ui_entity(&self.window_id, cx)
                .read(cx)
                .swarm_filter_input,
            cx,
        );
        let lower_q = query_text.to_lowercase();
        swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            s.last_search_query = lower_q;
        });
        let query = OpenFaceBrowseQuery {
            mirror_url,
            query: query_text,
            repo_type: Some("model".into()),
            limit: Some(40),
            ..Default::default()
        };
        let share = self.service.model_share_service();
        self.spawn_swarm_tokio(
            SwarmGen::LiveBrowse,
            async move {
                share
                    .browse_openface_live(query, via_tor, profile, offline)
                    .await
            },
            |s, res| {
                let count = res.map(|resp| s.live_browse_catalog.insert(resp).items.len());
                catalog_notice("Live OpenFace Mirror", count)
            },
            cx,
        );
    }

    pub(super) fn trigger_openface_endangered_fetch(&mut self, cx: &mut Context<Self>) {
        let (mirror_url, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) =
            self.check_swarm_browse_policy(via_tor, "Endangered Model Rescue", cx)
        else {
            return;
        };
        let share = self.service.model_share_service();
        self.spawn_swarm_tokio(
            SwarmGen::Endangered,
            async move {
                share
                    .fetch_openface_endangered(
                        mirror_url.as_deref(),
                        Some(25),
                        via_tor,
                        profile,
                        offline,
                    )
                    .await
            },
            |s, res| {
                let count = res.map(|feed| s.endangered_feed.insert(feed).items.len());
                catalog_notice("Endangered Rescue (<3 seeders)", count)
            },
            cx,
        );
    }

    pub(super) fn trigger_pirateface_repo_lookup(
        &mut self,
        repo_id: String,
        cx: &mut Context<Self>,
    ) {
        let (_, via_tor) = self.current_mirror_and_tor(cx);
        let Some((profile, offline)) =
            self.check_swarm_browse_policy(via_tor, "PirateFace quant lookup", cx)
        else {
            return;
        };
        let share = self.service.model_share_service();
        let repo_lbl = repo_id.clone();
        self.spawn_swarm_tokio(
            SwarmGen::PirateFaceLookup,
            async move {
                share
                    .lookup_pirateface_repo_with_tor(
                        None, &repo_id, None, via_tor, profile, offline,
                    )
                    .await
            },
            move |s, res| match res {
                Ok(lookup) => {
                    let q_count = lookup.quants.len();
                    s.pirateface_lookup = Some(lookup);
                    (
                        Some(format!(
                            "Loaded {repo_lbl} quants ({}).",
                            human_plural(q_count, "quant option", "quant options")
                        )),
                        false,
                    )
                }
                Err(err) => (
                    Some(format!(
                        "PirateFace quant lookup failed for {repo_lbl}: {err}"
                    )),
                    false,
                ),
            },
            cx,
        );
    }

    pub(super) fn refresh_swarm_proposals_async(
        &self,
        proposals_epoch: u64,
        cx: &mut Context<Self>,
    ) {
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::Proposals,
            move |s| s.last_proposals_epoch = proposals_epoch,
            move || share.list_swarm_proposals().unwrap_or_default(),
            |s, proposals| {
                s.swarm_proposals = proposals;
                (None, false)
            },
            cx,
        );
    }

    pub(super) fn trigger_swarm_proposal_resolve(
        &mut self,
        proposal_id: String,
        new_status: &'static str,
        apply_search_repo: Option<(String, Vec<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((repo, patterns)) = apply_search_repo {
            let ui = local_ui_entity(&self.window_id, cx).read(cx);
            let filter_inp = ui.swarm_filter_input.clone();
            let inc_inp = ui.swarm_include_input.clone();
            set_input_text(&filter_inp, &repo, window, cx);
            if !patterns.is_empty() {
                set_input_text(&inc_inp, &patterns.join(", "), window, cx);
            }
            swarm_ui_entity(&self.window_id, cx).update(cx, |s, _| {
                s.live_browse_catalog = None;
            });
        }
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::Proposals,
            |_| {},
            move || {
                let changed = share.resolve_swarm_proposal(&proposal_id, new_status)?;
                let refreshed = share.list_swarm_proposals().unwrap_or_default();
                Ok::<_, String>((changed, refreshed))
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

    pub(super) fn trigger_swarm_seeding_policy_save(&mut self, cx: &mut Context<Self>) {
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
            |s| s.saving_seeding_policy = true,
            move || share.save_seeding_policy(cfg),
            |s, res| {
                s.saving_seeding_policy = false;
                match res {
                    Ok(saved) => {
                        let cap_kib = (saved.upload_cap_bps / 1024) as u32;
                        s.seeding_policy = Some(saved.clone());
                        (
                            Some(format!(
                                "Saved seeding policy ({:?} · {} KiB/s · {} budget · {}h TTL).",
                                saved.preset,
                                cap_kib,
                                format_bytes(saved.byte_budget),
                                saved.ttl_hours
                            )),
                            false,
                        )
                    }
                    Err(err) => (Some(format!("Could not save seeding policy: {err}")), false),
                }
            },
            cx,
        );
    }

    pub(super) fn trigger_swarm_pack_local_dir(&mut self, cx: &mut Context<Self>) {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let dir_raw = read_input_trimmed(&ui.swarm_pack_dir_input, cx);
        let repo_id = read_input_trimmed(&ui.swarm_pack_repo_input, cx);
        let rev = read_input_trimmed(&ui.swarm_pack_rev_input, cx);
        let license = ui.swarm_pack_license.to_owned();
        if dir_raw.is_empty() || repo_id.is_empty() || rev.is_empty() {
            return self.set_local_status_notice(
                "Enter a local model directory, repository ID (org/name), and 40-hex commit revision."
                    .into(),
                cx,
            );
        }
        let share = self.service.model_share_service();
        let src = PathBuf::from(dir_raw);
        self.spawn_swarm_bg(
            SwarmGen::PackDir,
            |s| s.running_pack_dir = true,
            move || share.pack_local_dir_for_sharing(&src, &repo_id, &rev, &license),
            |s, res| {
                s.running_pack_dir = false;
                match res {
                    Ok(inst) => {
                        let msg = format!(
                            "Packed {} ({} · {}) under Packing Standard v1.1 — ready in Committed Bundles.",
                            inst.repo_id.as_deref().unwrap_or(&inst.install_id),
                            format_bytes(inst.total_bytes),
                            human_plural(inst.files.len(), "file", "files"),
                        );
                        s.last_packed_install = Some(inst);
                        (Some(msg), true)
                    }
                    Err(err) => (Some(format!("Pack local directory refused: {err}")), false),
                }
            },
            cx,
        );
    }

    pub(super) fn trigger_swarm_inspect(&mut self, cx: &mut Context<Self>) {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let raw = read_input_trimmed(&ui.swarm_inspect_input, cx);
        if raw.is_empty() {
            return self.set_local_status_notice(
                "Paste a magnet:? URI or local .torrent file path to inspect offline.".into(),
                cx,
            );
        }
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::Inspect,
            |s| s.running_inspect = true,
            move || share.inspect_torrent_or_magnet(&raw),
            |s, res| {
                s.running_inspect = false;
                match res {
                    Ok(insp) => {
                        s.last_inspect = Some(insp);
                        (
                            Some("Offline inspection complete (zero network sockets).".into()),
                            false,
                        )
                    }
                    Err(err) => (Some(format!("Inspection failed: {err}")), false),
                }
            },
            cx,
        );
    }

    pub(super) fn trigger_swarm_sha256_find(&mut self, cx: &mut Context<Self>) {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let sha = read_input_trimmed(&ui.swarm_sha256_input, cx);
        let include_pf = ui.swarm_sha_include_pf;
        if sha.is_empty() {
            return self.set_local_status_notice(
                "Enter a 64-character SHA-256 hex digest to search provenance.".into(),
                cx,
            );
        }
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
                    let hits = resp.openface_hits.len() + resp.pirateface_hits.len();
                    s.last_sha_find = Some(resp);
                    (
                        Some(format!(
                            "SHA-256 provenance lookup found {}.",
                            human_plural(hits, "match", "matches")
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

    pub(super) fn trigger_swarm_serverless_verify(&mut self, cx: &mut Context<Self>) {
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let raw = read_input_trimmed(&ui.swarm_serverless_input, cx);
        if raw.is_empty() {
            return self.set_local_status_notice(
                "Paste a BEP-44 DHT JSON record or Nostr NIP-35 event JSON to verify offline."
                    .into(),
                cx,
            );
        }
        let share = self.service.model_share_service();
        self.spawn_swarm_bg(
            SwarmGen::ServerlessVerify,
            |s| s.running_serverless_verify = true,
            move || share.verify_serverless_pointer(&raw),
            |s, res| {
                s.running_serverless_verify = false;
                match res {
                    Ok(ptr) => {
                        s.last_serverless_verify = Some(ptr);
                        (
                            Some("Verified cryptographic signature locally (zero network).".into()),
                            false,
                        )
                    }
                    Err(err) => (
                        Some(format!("Serverless verification failed: {err}")),
                        false,
                    ),
                }
            },
            cx,
        );
    }
}

pub(super) fn render_swarm_proposals_section(
    proposals: &[SwarmDownloadProposal],
    cx: &Context<WorkspaceWindow>,
) -> Option<Div> {
    let pending: Vec<&SwarmDownloadProposal> =
        proposals.iter().filter(|p| p.status == "pending").collect();
    if pending.is_empty() {
        return None;
    }
    let rows = pending.into_iter().take(8).map(|prop| {
        let id_approve = prop.id.clone();
        let id_dismiss = prop.id.clone();
        let repo = prop.repo_id.clone();
        let patterns = prop.include_patterns.clone();
        let pat_note = if prop.include_patterns.is_empty() {
            "all files".to_owned()
        } else {
            format!("filter: {}", prop.include_patterns.join(", "))
        };
        let sub = format!(
            "Proposed by {} · {} · {} · {}",
            prop.proposed_by,
            pat_note,
            pick(
                prop.verified_in_local_snapshot,
                "Matched in local verified snapshot",
                "Not yet in local snapshot"
            ),
            end_truncate(&prop.rationale, 90)
        );
        vrow_line(
            format!("swarm-proposal-{}", prop.id),
            middle_truncate(&prop.repo_id, 56),
            sub,
            row_wrap()
                .gap_1p5()
                .child(act_btn(
                    format!("swarm-proposal-approve-{}", prop.id),
                    "Approve & Search",
                    Btn::Primary,
                    cx.listener(move |this, _, window, cx| {
                        this.trigger_swarm_proposal_resolve(
                            id_approve.clone(),
                            "approved",
                            Some((repo.clone(), patterns.clone())),
                            window,
                            cx,
                        );
                    }),
                ))
                .child(act_btn(
                    format!("swarm-proposal-dismiss-{}", prop.id),
                    "Dismiss",
                    Btn::Ghost,
                    cx.listener(move |this, _, window, cx| {
                        this.trigger_swarm_proposal_resolve(
                            id_dismiss.clone(),
                            "dismissed",
                            None,
                            window,
                            cx,
                        );
                    }),
                )),
            cx,
        )
        .into_any_element()
    });
    Some(action_group(
        "swarm-mcp-proposals-group",
        "Agent Download Proposals (MCP Review Queue)",
        Some(
            "Connected coding agents can propose verified Swarm models via cloak_swarm_propose_download, \
             but never start downloads without your explicit click."
                .into(),
        ),
        rows,
        cx,
    ))
}

pub(super) fn render_swarm_endangered_section(
    endangered: Option<&OpenFaceEndangeredResponse>,
    pf: Option<&PirateFaceHomeResponse>,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Option<Div> {
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(feed) = endangered {
        for (ix, item) in feed.items.iter().take(6).enumerate() {
            let repo_for_search = item.repo_id.clone();
            let repo_for_pf = item.repo_id.clone();
            let pf_target =
                PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
                    repo_id: item.repo_id.clone(),
                    expected_revision: (!item.revision.is_empty()).then(|| item.revision.clone()),
                    expected_infohash: (!item.infohash_v1.is_empty())
                        .then(|| item.infohash_v1.clone()),
                    license_hint: item.license.clone(),
                    ..Default::default()
                }));
            let org_badge = pick(item.is_official_org, "Official org · ", "");
            let sub = format!(
                "{org_badge}{} · {} · {} · {}",
                format_bytes(item.total_size_bytes),
                human_plural(item.seeder_count as usize, "seeder", "seeders"),
                item.license.as_deref().unwrap_or("license unspecified"),
                pick(item.seeding_eligible, "SPDX seedable", "Download-only")
            );
            rows.push(
                vrow_line(
                    format!("swarm-endangered-of-{ix}-{}", item.repo_id),
                    format!("Endangered · {}", middle_truncate(&item.repo_id, 52)),
                    sub,
                    row_wrap()
                        .gap_1p5()
                        .child(act_btn(
                            format!("swarm-endangered-find-{ix}-{}", item.repo_id),
                            "Find in Catalog",
                            Btn::Ghost,
                            cx.listener(move |this, _, window, cx| {
                                let inp = local_ui_entity(&this.window_id, cx)
                                    .read(cx)
                                    .swarm_filter_input
                                    .clone();
                                set_input_text(&inp, &repo_for_search, window, cx);
                                swarm_ui_entity(&this.window_id, cx).update(cx, |s, _| {
                                    s.live_browse_catalog = None;
                                });
                                this.search_swarm_offline_catalog_async(
                                    repo_for_search.to_lowercase(),
                                    cx,
                                );
                            }),
                        ))
                        .child(downloads.button(
                            format!("swarm-endangered-dl-{ix}-{repo_for_pf}"),
                            pf_target,
                            true,
                            false,
                            cx,
                        )),
                    cx,
                )
                .into_any_element(),
            );
        }
    }
    if let Some(pf_home) = pf {
        for (ix, need) in pf_home.needs_seeders.iter().take(4).enumerate() {
            let repo = need.repo_id.clone();
            let repo_q = need.repo_id.clone();
            let target = PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
                repo_id: need.repo_id.clone(),
                ..Default::default()
            }));
            rows.push(
                vrow_line(
                    format!("swarm-endangered-pf-{ix}-{repo}"),
                    format!("Needs Seeder · {}", middle_truncate(&need.repo_id, 52)),
                    format!(
                        "PirateFace community rescue · {}",
                        human_plural(need.request_count as usize, "request", "requests")
                    ),
                    row_wrap()
                        .gap_1p5()
                        .child(act_btn(
                            format!("swarm-endangered-pf-q-{ix}-{repo_q}"),
                            "Quants…",
                            Btn::Ghost,
                            cx.listener(move |this, _, _, cx| {
                                this.trigger_pirateface_repo_lookup(repo_q.clone(), cx);
                            }),
                        ))
                        .child(downloads.button(
                            format!("swarm-endangered-pf-dl-{ix}-{repo}"),
                            target,
                            true,
                            false,
                            cx,
                        )),
                    cx,
                )
                .into_any_element(),
            );
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some(action_group(
        "swarm-endangered-rescue-group",
        "Endangered Model Rescue (< 3 Seeders)",
        Some(
            "Open-weight archives with low seeder redundancy. Download verified files first; \
             seeding stays opt-in and restricted to permissive SPDX licenses."
                .into(),
        ),
        rows,
        cx,
    ))
}

pub(super) fn render_swarm_pirateface_quant_picker(
    lookup: &PirateFaceRepoLookup,
    downloads: SwarmDownloads,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::new();
    for (ix, q) in lookup.quants.iter().take(12).enumerate() {
        let target = PendingSwarmTarget::PirateFaceRepo(Box::new(SwarmPirateFaceStartInput {
            api_base: Some(lookup.api_base.clone()),
            repo_id: lookup.repo_id.clone(),
            quant: Some(q.quant_id.clone()),
            license_hint: lookup.license.clone(),
            expected_revision: (!q.revision.is_empty()).then(|| q.revision.clone()),
            ..Default::default()
        }));
        let aux_note = if q.auxiliary_gguf_filtered_count > 0 {
            format!(" · {} auxiliary filtered", q.auxiliary_gguf_filtered_count)
        } else {
            String::new()
        };
        let warn = if !q.pickle_warning_files.is_empty() || q.has_python_code {
            " · ⚠ Contains pickle/Python files"
        } else {
            ""
        };
        rows.push(
            vrow_line(
                format!("swarm-pf-quant-{ix}-{}", q.quant_id),
                format!("{} ({})", q.label, q.quant_id),
                format!(
                    "{} · rev {}{aux_note}{warn}",
                    human_plural(q.file_count, "file", "files"),
                    middle_truncate(&q.revision, 12)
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
            .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(
            render_empty_state(
                "swarm-pf-quant-empty",
                "Single-bundle archive",
                "This repository does not split into separate quant variants; download the full verified package.",
                None,
                cx,
            )
            .into_any_element(),
        );
    }
    rows.push(
        row_sub(
            "Done picking quants?",
            lookup.note.clone(),
            act_btn(
                "swarm-pf-quant-close",
                "Close Quant Picker",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    swarm_ui_entity(&this.window_id, cx).update(cx, |s, cx| {
                        s.pirateface_lookup = None;
                        cx.notify();
                    });
                }),
            ),
            cx,
        )
        .into_any_element(),
    );
    action_group(
        "swarm-pf-quant-picker-group",
        format!("Select Quant · {}", middle_truncate(&lookup.repo_id, 52)),
        Some(
            format!(
                "{} · {} · {} · {}",
                lookup.license.as_deref().unwrap_or("license unspecified"),
                human_plural(lookup.seeders as usize, "seeder", "seeders"),
                pick(lookup.seeding_eligible, "SPDX seedable", "Download-only"),
                pick(
                    lookup.openface_witness_verified,
                    "Cross-verified in OpenFace snapshot",
                    "PirateFace SHA-256 verified"
                )
            )
            .into(),
        ),
        rows,
        cx,
    )
}

pub(super) fn render_swarm_tools_workbench(
    ui: &LocalUiState,
    sw: &SwarmUiState,
    browse_ok: bool,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let tab = ui.swarm_tools_tab;
    let body: AnyElement = match tab {
        SwarmToolsTab::SeedingPolicy => render_seeding_policy_panel(sw, cx).into_any_element(),
        SwarmToolsTab::PackLocalDir => render_pack_dir_panel(ui, sw, cx).into_any_element(),
        SwarmToolsTab::InspectVerify => {
            render_inspect_verify_panel(ui, sw, browse_ok, cx).into_any_element()
        }
    };
    col()
        .gap_2()
        .child(row_sub(
            "Swarm Power Tools & Verification Workbench",
            "Configure seeding policy, pack a local directory under Packing Standard v1.1, or inspect \
             torrents, SHA-256 provenance, and BEP-44/NIP-35 witness pointers offline.",
            choice_strip(
                "swarm-tools-tabs",
                &[
                    (SwarmToolsTab::SeedingPolicy, "Seeding Policy"),
                    (SwarmToolsTab::PackLocalDir, "Pack Local Dir"),
                    (SwarmToolsTab::InspectVerify, "Inspect & Verify"),
                ],
                tab,
                cx.processor(|this, next, _, cx| {
                    this.update_local_ui(cx, |s| s.swarm_tools_tab = next);
                }),
            ),
            cx,
        ))
        .child(body)
}

fn mutate_seeding_policy(
    this: &mut WorkspaceWindow,
    cx: &mut Context<WorkspaceWindow>,
    f: impl FnOnce(&mut SeedingPolicyConfig),
) {
    let new_cap = swarm_ui_entity(&this.window_id, cx).update(cx, |sw, cx| {
        let cfg = sw
            .seeding_policy
            .get_or_insert_with(SeedingPolicyConfig::default);
        f(cfg);
        let cap_kib = (cfg.upload_cap_bps / 1024).clamp(64, 262_144) as u32;
        cx.notify();
        cap_kib
    });
    this.update_local_ui(cx, |u| u.swarm_upload_kib_s = new_cap);
}

fn render_seeding_policy_panel(sw: &SwarmUiState, cx: &Context<WorkspaceWindow>) -> Stateful<Div> {
    let cfg = sw.seeding_policy.clone().unwrap_or_default();
    let preset_row = row_sub(
        "Seeding Policy Preset",
        "Controls upload caps, byte budgets, TTL, and automatic pauses on battery or active chat.",
        choice_strip(
            "swarm-policy-preset",
            &[
                (SeedingPolicyPreset::Conservative, "Conservative"),
                (SeedingPolicyPreset::Polite, "Polite"),
                (SeedingPolicyPreset::Contributor, "Contributor"),
                (SeedingPolicyPreset::Custom, "Custom"),
            ],
            cfg.preset,
            cx.processor(|this, preset, _, cx| {
                mutate_seeding_policy(this, cx, |c| {
                    if preset == SeedingPolicyPreset::Custom {
                        c.preset = SeedingPolicyPreset::Custom;
                    } else {
                        *c = SeedingPolicyConfig::for_preset(preset);
                    }
                });
            }),
        ),
        cx,
    );
    let limits_row = row_sub(
        format!(
            "Upload Cap: {}/s · Budget: {} · TTL: {}h · Storage Cap: {}",
            format_bytes(cfg.upload_cap_bps),
            format_bytes(cfg.byte_budget),
            cfg.ttl_hours,
            format_bytes(cfg.storage_budget_bytes),
        ),
        "Adjusting any limit switches to Custom until saved.",
        row_wrap()
            .gap_1p5()
            .child(act_btn(
                "swarm-pol-cap-down",
                "-1 MiB/s",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.upload_cap_bps = c.upload_cap_bps.saturating_sub(1 << 20).max(128 << 10);
                    });
                }),
            ))
            .child(act_btn(
                "swarm-pol-cap-up",
                "+1 MiB/s",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.upload_cap_bps = c.upload_cap_bps.saturating_add(1 << 20).min(256 << 20);
                    });
                }),
            ))
            .child(act_btn(
                "swarm-pol-budget-down",
                "-10 GiB",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.byte_budget = c.byte_budget.saturating_sub(10 << 30).max(1 << 30);
                    });
                }),
            ))
            .child(act_btn(
                "swarm-pol-budget-up",
                "+10 GiB",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.byte_budget = c.byte_budget.saturating_add(10 << 30).min(2 << 40);
                    });
                }),
            ))
            .child(act_btn(
                "swarm-pol-ttl-down",
                "-24h TTL",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.ttl_hours = c.ttl_hours.saturating_sub(24).max(1);
                    });
                }),
            ))
            .child(act_btn(
                "swarm-pol-ttl-up",
                "+24h TTL",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    mutate_seeding_policy(this, cx, |c| {
                        c.preset = SeedingPolicyPreset::Custom;
                        c.ttl_hours = c.ttl_hours.saturating_add(24).min(24 * 30);
                    });
                }),
            )),
        cx,
    );
    let guards_row = row_sub(
        "Automatic Resource Guards",
        "Persisted to model-share/seeding-policy.json (owner-only 0600).",
        row_wrap()
            .gap_2()
            .child(labeled_checkbox(
                "swarm-pol-battery",
                "Pause on battery",
                cfg.pause_on_battery,
                false,
                cx.listener(|this, checked, _, cx| {
                    let v = *checked;
                    mutate_seeding_policy(this, cx, |c| c.pause_on_battery = v);
                }),
            ))
            .child(labeled_checkbox(
                "swarm-pol-active",
                "Pause during active chat/install",
                cfg.pause_when_active,
                false,
                cx.listener(|this, checked, _, cx| {
                    let v = *checked;
                    mutate_seeding_policy(this, cx, |c| c.pause_when_active = v);
                }),
            ))
            .child(labeled_checkbox(
                "swarm-pol-rescue",
                "Prioritize endangered models",
                cfg.auto_rescue_endangered,
                false,
                cx.listener(|this, checked, _, cx| {
                    let v = *checked;
                    mutate_seeding_policy(this, cx, |c| c.auto_rescue_endangered = v);
                }),
            ))
            .child(btn(
                "swarm-pol-save",
                pick(sw.saving_seeding_policy, "Saving…", "Save Seeding Policy"),
                Btn::Primary,
                sw.saving_seeding_policy,
                cx.listener(|this, _, _, cx| this.trigger_swarm_seeding_policy_save(cx)),
            )),
        cx,
    );
    grouped_rows(
        "swarm-seeding-policy-group",
        [preset_row, limits_row, guards_row],
        cx,
    )
}

fn render_pack_dir_panel(
    ui: &LocalUiState,
    sw: &SwarmUiState,
    cx: &Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let mut card = model_card(
        "swarm-pack-dir-card",
        "Pack Local Directory for Sharing (Packing Standard v1.1)",
        "Builds a deterministic BEP-52 hybrid v1+v2 torrent, filters auxiliary -imatrix.gguf \
         and secret/credential files automatically, and commits a read-only bundle.",
        cx,
    );
    if let Some(inp) = &ui.swarm_pack_dir_input {
        card = card.child(Input::new(inp).id("swarm-pack-dir-input").w_full());
    }
    if let Some(inp) = &ui.swarm_pack_repo_input {
        card = card.child(Input::new(inp).id("swarm-pack-repo-input").w_full());
    }
    if let Some(inp) = &ui.swarm_pack_rev_input {
        card = card.child(Input::new(inp).id("swarm-pack-rev-input").w_full());
    }
    card = card.child(row_sub(
        "Permissive SPDX License",
        "Only open-weight permissive licenses are eligible for opt-in seeding.",
        row_wrap()
            .gap_2()
            .child(choice_strip(
                "swarm-pack-spdx",
                PACK_LICENSES,
                ui.swarm_pack_license,
                cx.processor(|this, spdx, _, cx| {
                    this.update_local_ui(cx, |s| s.swarm_pack_license = spdx);
                }),
            ))
            .child(btn(
                "swarm-pack-dir-submit",
                pick(sw.running_pack_dir, "Packing…", "Pack Local Directory"),
                Btn::Primary,
                sw.running_pack_dir,
                cx.listener(|this, _, _, cx| this.trigger_swarm_pack_local_dir(cx)),
            )),
        cx,
    ));
    if let Some(inst) = &sw.last_packed_install {
        card = card.child(quiet_value(
            format!(
                "Last packed: {} · {} · {} · install {}",
                inst.repo_id.as_deref().unwrap_or(&inst.install_id),
                format_bytes(inst.total_bytes),
                human_plural(inst.files.len(), "file", "files"),
                middle_truncate(&inst.install_id, 24)
            ),
            cx,
        ));
    }
    card
}

fn render_inspect_verify_panel(
    ui: &LocalUiState,
    sw: &SwarmUiState,
    browse_ok: bool,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let mut inspect_card = model_card(
        "swarm-inspect-card",
        "Inspect Local .torrent File or Magnet URI (Zero Network)",
        "Parses BitTorrent v1 and OpenFace BEP-52 hybrid v1+v2 metadata offline without opening \
         any network socket or adding a transfer.",
        cx,
    );
    if let Some(inp) = &ui.swarm_inspect_input {
        inspect_card = inspect_card.child(Input::new(inp).id("swarm-inspect-input").w_full());
    }
    inspect_card = inspect_card.child(btn(
        "swarm-inspect-run",
        pick(sw.running_inspect, "Inspecting…", "Inspect Offline"),
        Btn::Primary,
        sw.running_inspect,
        cx.listener(|this, _, _, cx| this.trigger_swarm_inspect(cx)),
    ));
    if let Some(insp) = &sw.last_inspect {
        let summary = match insp {
            SwarmInspectResult::Magnet(m) => format!(
                "Magnet · v1: {} · v2: {} · {} · {} tracker hint(s) · {}",
                middle_truncate(&m.infohash_v1, 20),
                m.infohash_v2
                    .as_deref()
                    .map(|s| middle_truncate(s, 20))
                    .unwrap_or_else(|| "none".into()),
                pick(m.is_hybrid_v2, "BEP-52 hybrid", "v1 only"),
                m.tracker_hints.len(),
                m.display_name.as_deref().unwrap_or("unnamed")
            ),
            SwarmInspectResult::Torrent(t) => format!(
                "Torrent '{}' · {} · {} · v1: {} · v2: {} · {} · {}",
                middle_truncate(&t.name, 40),
                human_plural(t.file_count, "file", "files"),
                t.total_bytes_decimal,
                middle_truncate(&t.infohash_v1, 16),
                t.infohash_v2
                    .as_deref()
                    .map(|s| middle_truncate(s, 16))
                    .unwrap_or_else(|| "none".into()),
                pick(t.is_hybrid_v2, "BEP-52 hybrid", "v1"),
                pick(
                    t.pickle_warning_files.is_empty(),
                    "No pickle warnings",
                    "⚠ Pickle files detected"
                )
            ),
        };
        inspect_card = inspect_card.child(quiet_value(summary, cx));
    }

    let mut sha_card = model_card(
        "swarm-sha256-card",
        "Reverse SHA-256 Provenance Lookup (`find`)",
        "Traces any local weight SHA-256 back to verified OpenFace snapshot entries offline. \
         Optionally also queries PirateFace when checked.",
        cx,
    );
    if let Some(inp) = &ui.swarm_sha256_input {
        sha_card = sha_card.child(Input::new(inp).id("swarm-sha256-input").w_full());
    }
    let sha_running = sw.sha_find_fetch.is_armed();
    sha_card = sha_card.child(
        row_wrap()
            .gap_2()
            .child(labeled_checkbox(
                "swarm-sha-pf-toggle",
                "Also query PirateFace (network)",
                ui.swarm_sha_include_pf,
                !browse_ok,
                cx.listener(|this, checked, _, cx| {
                    let v = *checked;
                    this.update_local_ui(cx, |s| s.swarm_sha_include_pf = v);
                }),
            ))
            .child(btn(
                "swarm-sha256-run",
                pick(sha_running, "Searching…", "Find Provenance"),
                Btn::Primary,
                sha_running,
                cx.listener(|this, _, _, cx| this.trigger_swarm_sha256_find(cx)),
            )),
    );
    if let Some(resp) = &sw.last_sha_find {
        if resp.openface_hits.is_empty() && resp.pirateface_hits.is_empty() {
            let pf_note = match resp.pirateface_status {
                RemoteLookupStatus::Skipped => "Local snapshot only (PirateFace skipped).",
                RemoteLookupStatus::Ok => "Checked local snapshot and PirateFace.",
                RemoteLookupStatus::PolicyDenied => {
                    "PirateFace query blocked by active security profile."
                }
                RemoteLookupStatus::Unavailable => "PirateFace lookup unavailable.",
            };
            sha_card = sha_card.child(quiet_value(
                format!("No provenance matches found. {pf_note}"),
                cx,
            ));
        } else {
            for hit in resp.openface_hits.iter().take(4) {
                sha_card = sha_card.child(adaptive_row(
                    format!("OpenFace · {}", middle_truncate(&hit.repo_id, 48)),
                    Some(
                        format!(
                            "{} · rev {} · {} · {} verified witness(es)",
                            middle_truncate(&hit.file_path, 48),
                            middle_truncate(&hit.revision, 12),
                            format_bytes(hit.size_bytes),
                            hit.locally_verified_witnesses
                        )
                        .into(),
                    ),
                    quiet_value("Verified Snapshot", cx),
                    cx,
                ));
            }
            for hit in resp.pirateface_hits.iter().take(4) {
                sha_card = sha_card.child(adaptive_row(
                    format!("PirateFace · {}", middle_truncate(&hit.repo_id, 48)),
                    Some(
                        format!(
                            "{} · rev {}",
                            middle_truncate(&hit.path, 48),
                            hit.revision
                                .as_deref()
                                .map(|r| middle_truncate(r, 12))
                                .unwrap_or_else(|| "unspecified".into())
                        )
                        .into(),
                    ),
                    quiet_value("PirateFace", cx),
                    cx,
                ));
            }
        }
    }

    let mut sl_card = model_card(
        "swarm-serverless-card",
        "Verify Serverless BEP-44 DHT / Nostr NIP-35 Pointer (Zero Network)",
        "Verifies Ed25519 / BIP-340 witness signatures offline against Cloak's pinned witness keys.",
        cx,
    );
    if let Some(inp) = &ui.swarm_serverless_input {
        sl_card = sl_card.child(Input::new(inp).id("swarm-serverless-input").w_full());
    }
    sl_card = sl_card.child(btn(
        "swarm-serverless-run",
        pick(
            sw.running_serverless_verify,
            "Verifying…",
            "Verify Pointer Offline",
        ),
        Btn::Primary,
        sw.running_serverless_verify,
        cx.listener(|this, _, _, cx| this.trigger_swarm_serverless_verify(cx)),
    ));
    if let Some(ptr) = &sw.last_serverless_verify {
        let summary = match ptr {
            VerifiedServerlessPointer::Bep44(b) => format!(
                "Verified BEP-44 DHT pointer · seq {} · rev {} · {} · v1 {} · v2 {} · {}",
                b.seq,
                middle_truncate(&b.revision, 12),
                format_bytes(b.size_bytes),
                middle_truncate(&b.infohash_v1, 14),
                middle_truncate(&b.infohash_v2, 14),
                pick(
                    b.trusted_official_witness,
                    "Official pinned witness",
                    "Unpinned key"
                )
            ),
            VerifiedServerlessPointer::NostrNip35(n) => format!(
                "Verified Nostr NIP-35 event · {} ({}) · rev {} · v2 {} · {}",
                middle_truncate(&n.repo_id, 44),
                n.repo_type,
                middle_truncate(&n.revision, 12),
                middle_truncate(&n.witness_pointer.infohash_v2, 14),
                pick(
                    n.witness_pointer.trusted_official_witness,
                    "Official pinned witness",
                    "Unpinned key"
                )
            ),
            VerifiedServerlessPointer::NostrFace(nf) => format!(
                "Verified NostrFace BIP-340 event · {} · rev {} · {} · v2 {} · {}",
                middle_truncate(&nf.repo_id, 44),
                middle_truncate(&nf.revision, 12),
                format_bytes(nf.total_size_bytes),
                middle_truncate(&nf.infohash_v2, 14),
                pick(
                    nf.trusted_official_indexer,
                    "Official NostrFace indexer",
                    "Unpinned indexer"
                )
            ),
        };
        sl_card = sl_card.child(quiet_value(summary, cx));
    }

    col()
        .gap_2()
        .child(inspect_card)
        .child(sha_card)
        .child(sl_card)
}
