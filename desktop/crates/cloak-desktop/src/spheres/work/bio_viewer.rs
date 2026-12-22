//! Interactive pure-Rust GPUI `canvas` 3D molecule structure viewer for `Work -> Bio & Molecule`.
//!
//! Offline PDB / mmCIF / XYZ file reading, parsing, covalent/backbone geometry, Rg, and
//! unaligned RMSD live in `cloak-pack-science-notebooks::structure`; this module is pure
//! GPUI rendering, camera orbit/zoom, and playback state.

#[cfg(feature = "pack-science-notebooks")]
pub(crate) use enabled::BioViewerState;

#[cfg(not(feature = "pack-science-notebooks"))]
pub(crate) use disabled::BioViewerState;

#[cfg(feature = "pack-science-notebooks")]
mod enabled {
    use super::super::schema::WorkTabId;
    use super::super::shell::app_shell::{
        WorkAsyncSlot, spawn_blocking_guarded, spawn_path_picker,
    };
    use super::super::state::{Cx, WorkWorkbenchView};
    use crate::state::{AppSession, GuardToken};
    use cloak_pack_science_notebooks::structure::{
        BackboneColorMode, ParsedMolecule, RenderStyle, StructurePreviewKind, StructureSource,
        build_caffeine_sample, build_preview_molecule, chain_rgb, element_style,
        load_structure_file_blocking, mix_rgb, mobility_rgb, sanitize_single_line, spectrum_rgb,
    };
    use cloak_ui_kit::{
        BreakUiMode, Btn, EmptyState, Format, MetricStrip, NoticeTone, PageHeader, PostureBanner,
        SectionTabs, StatusPill, UiSurface,
    };
    use gpui_kit::component::{ActiveTheme as _, h_flex};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    const DEFAULT_YAW: f32 = 0.48;
    const DEFAULT_PITCH: f32 = 0.28;
    const DEFAULT_ZOOM: f32 = 1.0;
    const MIN_ZOOM: f32 = 0.25;
    const MAX_ZOOM: f32 = 4.5;
    const MAX_PITCH: f32 = 1.48;
    const VIEWPORT_HEIGHT_PX: f32 = 300.0;

    pub(crate) struct BioViewerState {
        pub yaw: f32,
        pub pitch: f32,
        pub zoom: f32,
        pub drag_anchor: Option<Point<Pixels>>,
        pub style: RenderStyle,
        pub backbone_color: BackboneColorMode,
        pub model_index: usize,
        pub playing: bool,
        pub play_gen: u64,
        play_task: Option<Task<()>>,
        pub molecule: Option<Arc<ParsedMolecule>>,
        loading: Option<(GuardToken, u64, String)>,
        pub error: Option<String>,
        load: WorkAsyncSlot,
    }

    impl Default for BioViewerState {
        fn default() -> Self {
            Self {
                yaw: DEFAULT_YAW,
                pitch: DEFAULT_PITCH,
                zoom: DEFAULT_ZOOM,
                drag_anchor: None,
                style: RenderStyle::BallAndStick,
                backbone_color: BackboneColorMode::Spectrum,
                model_index: 0,
                playing: false,
                play_gen: 0,
                play_task: None,
                molecule: None,
                loading: None,
                error: None,
                load: WorkAsyncSlot::new(1),
            }
        }
    }

    impl Drop for BioViewerState {
        fn drop(&mut self) {
            self.stop_playback();
            self.clear_and_cancel();
        }
    }

    impl BioViewerState {
        pub(crate) fn reset_camera(&mut self) {
            self.yaw = DEFAULT_YAW;
            self.pitch = DEFAULT_PITCH;
            self.zoom = DEFAULT_ZOOM;
            self.drag_anchor = None;
        }

        pub(crate) fn stop_playback(&mut self) {
            self.playing = false;
            self.play_gen = self.play_gen.wrapping_add(1);
            self.play_task = None;
        }

        pub(crate) fn cancel_in_flight(&mut self) -> u64 {
            self.stop_playback();
            self.loading = None;
            self.drag_anchor = None;
            self.load.cancel()
        }

        pub(crate) fn clear_and_cancel(&mut self) {
            self.stop_playback();
            self.cancel_in_flight();
            self.molecule = None;
            self.error = None;
            self.model_index = 0;
            self.reset_camera();
        }

        pub(crate) fn on_lock(&mut self) {
            self.stop_playback();
            self.clear_and_cancel();
        }

        pub(crate) fn has_active_data(&self) -> bool {
            self.molecule.is_some() || self.loading.is_some() || self.error.is_some()
        }

        pub(crate) fn on_break_ui_change(&mut self, mode: BreakUiMode) {
            self.stop_playback();
            self.clear_and_cancel();
            let preview = match mode {
                BreakUiMode::Normal | BreakUiMode::Empty => return,
                BreakUiMode::One => StructurePreviewKind::One,
                BreakUiMode::Huge => StructurePreviewKind::Huge,
                BreakUiMode::WorstCase => StructurePreviewKind::WorstCase,
            };
            self.install_molecule(build_preview_molecule(preview));
        }

        fn zoom_by(&mut self, factor: f32) {
            self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        }

        pub(crate) fn install_molecule(&mut self, mol: ParsedMolecule) {
            self.stop_playback();
            let prefer_backbone = mol.models.first().is_some_and(|m| {
                m.backbone_only || (m.bonds.is_empty() && !m.backbone_links.is_empty())
            });
            self.style = if prefer_backbone {
                RenderStyle::Backbone
            } else {
                RenderStyle::BallAndStick
            };
            self.model_index = 0;
            self.error = None;
            self.molecule = Some(Arc::new(mol));
            self.reset_camera();
        }
    }

    #[derive(Clone, Copy)]
    struct Projected {
        sx: f32,
        sy: f32,
        rz: f32,
        persp: f32,
        visible: bool,
    }

    #[derive(Clone, Copy)]
    enum DrawItem {
        Bond { z: f32, a: u32, b: u32 },
        Atom { z: f32, idx: u32 },
    }

    impl DrawItem {
        fn z(self) -> f32 {
            match self {
                Self::Bond { z, .. } | Self::Atom { z, .. } => z,
            }
        }
    }

    fn blend_hex(fg: u32, bg: u32, fog: f32, alpha: f32) -> Hsla {
        let a = (alpha.clamp(0.0, 1.0) * 255.0) as u32;
        rgba((mix_rgb(fg, bg, fog) << 8) | a).into()
    }

    fn lighten_hex(hex: u32, amount: f32) -> u32 {
        let t = amount.clamp(0.0, 1.0);
        let lift = |shift: u32| -> u32 {
            let v = ((hex >> shift) & 0xFF) as f32;
            (v + (255.0 - v) * t).clamp(0.0, 255.0) as u32
        };
        (lift(16) << 16) | (lift(8) << 8) | lift(0)
    }

    fn darken_hex(hex: u32, amount: f32) -> u32 {
        let t = (1.0 - amount.clamp(0.0, 1.0)).max(0.0);
        let dim = |shift: u32| -> u32 { (((hex >> shift) & 0xFF) as f32 * t) as u32 };
        (dim(16) << 16) | (dim(8) << 8) | dim(0)
    }

    fn append_segment(path: &mut PathBuilder, a: Projected, b: Projected) {
        path.move_to(point(px(a.sx), px(a.sy)));
        path.line_to(point(px(b.sx), px(b.sy)));
    }

    fn paint_segment(window: &mut Window, a: Projected, b: Projected, width: f32, color: Hsla) {
        let mut pb = PathBuilder::stroke(px(width.max(0.75)));
        append_segment(&mut pb, a, b);
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    }

    struct PaintView {
        model_index: usize,
        camera: (f32, f32, f32),
        style: RenderStyle,
        backbone_color: BackboneColorMode,
        is_dark: bool,
    }

    fn paint_sphere_quads(
        window: &mut Window,
        geom: (f32, f32, f32),
        shade: (u32, u32, f32, bool),
    ) {
        let (sx, sy, radius) = geom;
        let (base_hex, bg_hex, fog, is_dark) = shade;
        let r = radius.max(1.2);
        let rim_col = blend_hex(
            darken_hex(base_hex, if is_dark { 0.35 } else { 0.28 }),
            bg_hex,
            fog,
            1.0,
        );
        let disc = |offset: f32, radius: f32, color: Hsla| {
            let origin = point(px(sx - offset - radius), px(sy - offset - radius));
            let diameter = px(radius * 2.0);
            fill(Bounds::new(origin, size(diameter, diameter)), color)
                .corner_radii(Corners::all(px(radius)))
        };
        let border_w = if r >= 4.0 { 0.9 } else { 0.0 };
        window.paint_quad(
            disc(0.0, r, blend_hex(base_hex, bg_hex, fog, 1.0))
                .border_widths(Edges::all(px(border_w)))
                .border_color(rim_col),
        );
        if r >= 4.0 {
            let mid = blend_hex(lighten_hex(base_hex, 0.28), bg_hex, fog * 0.85, 0.78);
            window.paint_quad(disc(r * 0.16, r * 0.66, mid));
        }
        if r >= 5.0 {
            let alpha = (0.62 * (1.0 - fog * 0.75)).clamp(0.12, 0.65);
            let specular = rgba(0xFFFFFF00 | ((alpha * 255.0) as u32));
            window.paint_quad(disc(r * 0.33, (r * 0.25).max(1.2), specular.into()));
        }
    }

    fn paint_molecule(
        bounds: Bounds<Pixels>,
        window: &mut Window,
        mol: &ParsedMolecule,
        view: &PaintView,
    ) {
        let PaintView {
            model_index,
            camera,
            style,
            backbone_color,
            is_dark,
        } = *view;
        let bg_hex: u32 = if is_dark { 0x0F131A } else { 0xF3F5F9 };
        window.paint_quad(fill(bounds, rgb(bg_hex)));
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if w < 8.0 || h < 8.0 {
            return;
        }
        let Some(model) = mol
            .models
            .get(model_index.min(mol.models.len().saturating_sub(1)))
        else {
            return;
        };
        let (yaw, pitch, zoom) = camera;
        let (cy_a, sy_a) = (yaw.cos(), yaw.sin());
        let (cp_a, sp_a) = (pitch.cos(), pitch.sin());
        let cx = f32::from(bounds.origin.x) + w * 0.5;
        let cy = f32::from(bounds.origin.y) + h * 0.5;
        let base_scale = w.min(h) * 0.37 * zoom;
        let cam_dist = 3.6f32;
        let ang_to_px = base_scale / mol.bounding_radius_angstrom.max(0.5);

        let mut proj = Vec::with_capacity(model.atoms.len());
        for a in &model.atoms {
            let [x, y, z] = a.pos;
            let x1 = x * cy_a + z * sy_a;
            let z1 = -x * sy_a + z * cy_a;
            let y2 = y * cp_a - z1 * sp_a;
            let z2 = y * sp_a + z1 * cp_a;
            let denom = cam_dist - z2;
            if denom < 0.35 {
                proj.push(Projected {
                    sx: 0.0,
                    sy: 0.0,
                    rz: z2,
                    persp: 0.0,
                    visible: false,
                });
                continue;
            }
            let persp = cam_dist / denom;
            proj.push(Projected {
                sx: cx + x1 * base_scale * persp,
                sy: cy - y2 * base_scale * persp,
                rz: z2,
                persp,
                visible: true,
            });
        }

        let fog_of = |rz: f32| -> f32 {
            let near = ((rz + 1.2) / 2.4).clamp(0.0, 1.0);
            (1.0 - near) * 0.52
        };

        let visible_link = |&(a, b): &(u32, u32)| {
            let (pa, pb) = (proj[a as usize], proj[b as usize]);
            (pa.visible && pb.visible).then_some(((pa.rz + pb.rz) * 0.5, a, b))
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let backbone = style == RenderStyle::Backbone;
            let mobility = backbone && backbone_color == BackboneColorMode::Mobility;
            let links = if backbone && !model.backbone_links.is_empty() {
                &model.backbone_links
            } else {
                &model.bonds
            };
            let link_mobility = |a: u32, b: u32| {
                (model.atoms[a as usize].mobility_t + model.atoms[b as usize].mobility_t) * 0.5
            };
            let bond_hex = if is_dark { 0x94A3B8 } else { 0x64748B };
            let thick_base = (if links.len() > 2_000 { 1.8 } else { 3.2 }) * zoom.sqrt();
            let draw_links_inline = style != RenderStyle::Spacefill && links.len() <= 4_000;
            if backbone && !draw_links_inline {
                const DEPTH_BANDS: usize = 8;
                const COLOR_BANDS: usize = 8;
                const MOBILITY_STEPS: f32 = 12.0;
                let mut paths = BTreeMap::new();
                let atom_len = model.atoms.len().max(1);
                for (zm, a, b) in links.iter().filter_map(visible_link) {
                    let (pa, pb) = (proj[a as usize], proj[b as usize]);
                    let db = (((zm + 1.1) / 2.2) * DEPTH_BANDS as f32)
                        .clamp(0.0, (DEPTH_BANDS - 1) as f32) as usize;
                    let cb = match backbone_color {
                        BackboneColorMode::Spectrum => {
                            ((a as usize * COLOR_BANDS) / atom_len).min(COLOR_BANDS - 1)
                        }
                        BackboneColorMode::Chain => model.atoms[a as usize].chain as usize,
                        BackboneColorMode::Mobility => {
                            (link_mobility(a, b) * MOBILITY_STEPS).round() as usize
                        }
                    };
                    let path = paths
                        .entry((db, cb))
                        .or_insert_with(|| PathBuilder::stroke(px(1.6)));
                    append_segment(path, pa, pb);
                }
                for ((db, cb), pb) in paths {
                    if let Ok(path) = pb.build() {
                        let zm_band = -1.1 + ((db as f32 + 0.5) / DEPTH_BANDS as f32) * 2.2;
                        let hex = match backbone_color {
                            BackboneColorMode::Spectrum => {
                                spectrum_rgb(cb as f32 / (COLOR_BANDS - 1) as f32)
                            }
                            BackboneColorMode::Chain => chain_rgb(cb as u32, is_dark),
                            BackboneColorMode::Mobility => {
                                mobility_rgb(cb as f32 / MOBILITY_STEPS, is_dark)
                            }
                        };
                        window.paint_path(path, blend_hex(hex, bg_hex, fog_of(zm_band), 0.95));
                    }
                }
                if !mobility {
                    return;
                }
            } else if style == RenderStyle::BallAndStick && !draw_links_inline {
                let mut pb = PathBuilder::stroke(px(1.1));
                let mut any_bond = false;
                for (_, a, b) in model.bonds.iter().filter_map(visible_link) {
                    append_segment(&mut pb, proj[a as usize], proj[b as usize]);
                    any_bond = true;
                }
                if any_bond && let Ok(path) = pb.build() {
                    window.paint_path(path, blend_hex(bond_hex, bg_hex, 0.25, 0.72));
                }
            }

            let bond_count = if draw_links_inline { links.len() } else { 0 };
            let atom_count = if !backbone || mobility { proj.len() } else { 0 };
            let mut items = Vec::with_capacity(atom_count + bond_count);
            for (z, a, b) in links[..bond_count].iter().filter_map(visible_link) {
                items.push(DrawItem::Bond { z, a, b });
            }
            for (i, p) in proj[..atom_count].iter().enumerate() {
                if p.visible && (!backbone || model.atoms[i].is_backbone) {
                    items.push(DrawItem::Atom {
                        z: p.rz,
                        idx: i as u32,
                    });
                }
            }
            items.sort_by(|x, y| x.z().total_cmp(&y.z()));

            let (r_mult, r_min, r_max) = if style == RenderStyle::Spacefill {
                (0.88f32, 2.0f32, 56.0f32)
            } else {
                (0.28f32, 1.8f32, 22.0f32)
            };
            let denom = model.atoms.len().saturating_sub(1).max(1) as f32;
            let bond_w_base = (0.14 * ang_to_px).clamp(1.2, 4.2);
            for item in items {
                match item {
                    DrawItem::Bond { z, a, b } if backbone => {
                        let (pa, pb) = (proj[a as usize], proj[b as usize]);
                        let hex = match backbone_color {
                            BackboneColorMode::Spectrum => spectrum_rgb(a as f32 / denom),
                            BackboneColorMode::Chain => {
                                chain_rgb(model.atoms[a as usize].chain, is_dark)
                            }
                            BackboneColorMode::Mobility => {
                                mobility_rgb(link_mobility(a, b), is_dark)
                            }
                        };
                        let width = (thick_base * ((pa.persp + pb.persp) * 0.5)).clamp(1.0, 7.0);
                        let color = blend_hex(hex, bg_hex, fog_of(z), 0.96);
                        paint_segment(window, pa, pb, width, color);
                    }
                    DrawItem::Bond { z, a, b } => {
                        let (pa, pb) = (proj[a as usize], proj[b as usize]);
                        let w_px = (bond_w_base * ((pa.persp + pb.persp) * 0.5)).clamp(1.0, 5.5);
                        let color = blend_hex(bond_hex, bg_hex, fog_of(z), 0.9);
                        paint_segment(window, pa, pb, w_px, color);
                    }
                    DrawItem::Atom { z, idx } => {
                        let atom = &model.atoms[idx as usize];
                        let p = proj[idx as usize];
                        let (color, radius) = if mobility {
                            let radius = (thick_base * 0.8 * p.persp).clamp(1.4, 5.5);
                            (mobility_rgb(atom.mobility_t, is_dark), radius)
                        } else {
                            let style = element_style(atom.element);
                            let color = if is_dark { style.dark } else { style.light };
                            let radius =
                                (style.vdw * r_mult * ang_to_px * p.persp).clamp(r_min, r_max);
                            (color, radius)
                        };
                        paint_sphere_quads(
                            window,
                            (p.sx, p.sy, radius),
                            (color, bg_hex, fog_of(z), is_dark),
                        );
                    }
                }
            }
        });
    }

    impl WorkWorkbenchView {
        fn bio_guard(&self, work_gen: u64, cx: &App) -> Option<GuardToken> {
            if !self.is_visible
                || self.active_tab != WorkTabId::Bio
                || self.fetch_token.generation != work_gen
                || self.break_ui_mode(cx) != BreakUiMode::Normal
            {
                return None;
            }
            GuardToken::from_session(
                self.session.read(cx),
                self.local.bio_viewer.load.gen_id,
                Some(self.active_tab.slug()),
                false,
            )
        }

        pub(crate) fn browse_bio_structure(&mut self, cx: &mut Cx) {
            let work_gen = self.fetch_token.generation;
            if self.bio_guard(work_gen, cx).is_none()
                || !self.service.snapshot().is_ok_and(|s| !s.locked)
            {
                return;
            }
            self.local.bio_viewer.cancel_in_flight();
            let opts = PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(
                    "Select a local molecular structure (.pdb, .cif, .mmcif, .xyz)".into(),
                ),
            };
            spawn_path_picker(
                self,
                cx,
                &self.service,
                &self.local.bio_viewer.load.abort,
                opts,
                move |this, cx| this.bio_guard(work_gen, cx),
                move |this, picked, cx| match picked {
                    Ok(Some(path)) => this.parse_bio_structure(path, work_gen, cx),
                    Ok(None) => {}
                    Err(()) => {
                        this.local.bio_viewer.error =
                            Some("Could not open the file picker. Try again.".into());
                        cx.notify();
                    }
                },
            );
            cx.notify();
        }

        pub(crate) fn load_bio_structure_path(&mut self, path: PathBuf, cx: &mut Cx) {
            self.parse_bio_structure(path, self.fetch_token.generation, cx);
        }

        fn parse_bio_structure(&mut self, path: PathBuf, work_gen: u64, cx: &mut Cx) {
            self.local.bio_viewer.cancel_in_flight();
            let Some(token) = self.bio_guard(work_gen, cx) else {
                return;
            };
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| sanitize_single_line(s, 80))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "structure".into());
            let started = spawn_blocking_guarded(
                self,
                cx,
                &self.service,
                &self.local.bio_viewer.load.abort,
                move |this, cx| this.bio_guard(work_gen, cx),
                move |flag| load_structure_file_blocking(&path, &flag),
                |this, parsed, cx| {
                    let viewer = &mut this.local.bio_viewer;
                    viewer.loading = None;
                    match parsed
                        .unwrap_or_else(|| Err("Structure load interrupted. Try again.".into()))
                    {
                        Ok(mol) => viewer.install_molecule(mol),
                        Err(err) => viewer.error = Some(err),
                    }
                    cx.notify();
                },
            );
            if started {
                self.local.bio_viewer.loading = Some((token, work_gen, name));
                self.local.bio_viewer.error = None;
                cx.notify();
            }
        }

        pub(crate) fn load_bio_sample_caffeine(&mut self, cx: &mut Cx) {
            if self.session.read(cx).locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
                return;
            }
            self.local.bio_viewer.cancel_in_flight();
            self.local
                .bio_viewer
                .install_molecule(build_caffeine_sample());
            cx.notify();
        }

        pub(crate) fn clear_bio_structure(&mut self, cx: &mut Cx) {
            if self.break_ui_mode(cx) != BreakUiMode::Normal {
                return;
            }
            self.local.bio_viewer.clear_and_cancel();
            cx.notify();
        }

        fn bio_playback_model_count(&self, cx: &App) -> Option<usize> {
            let count = self.local.bio_viewer.molecule.as_ref()?.models.len();
            (count > 1
                && self.is_visible
                && self.active_tab == WorkTabId::Bio
                && !self.session.read(cx).locked
                && self.break_ui_mode(cx) == BreakUiMode::Normal)
                .then_some(count)
        }

        fn toggle_bio_playback(&mut self, cx: &mut Cx) {
            if self.local.bio_viewer.playing {
                self.local.bio_viewer.stop_playback();
                cx.notify();
                return;
            }
            if self.bio_playback_model_count(cx).is_none() {
                return;
            }
            let viewer = &mut self.local.bio_viewer;
            viewer.play_gen = viewer.play_gen.wrapping_add(1);
            viewer.playing = true;
            let expected_gen = viewer.play_gen;
            viewer.play_task = Some(cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(320))
                        .await;
                    let keep_playing = weak.update(cx, |this, cx| {
                        if let Some(model_count) = this.bio_playback_model_count(cx)
                            && this.local.bio_viewer.playing
                            && this.local.bio_viewer.play_gen == expected_gen
                        {
                            let viewer = &mut this.local.bio_viewer;
                            viewer.model_index = (viewer.model_index + 1) % model_count;
                            cx.notify();
                            true
                        } else {
                            this.local.bio_viewer.stop_playback();
                            cx.notify();
                            false
                        }
                    });
                    if !matches!(keep_playing, Ok(true)) {
                        break;
                    }
                }
            }));
            cx.notify();
        }

        fn step_bio_model(&mut self, delta: isize, cx: &mut Cx) {
            self.local.bio_viewer.stop_playback();
            let viewer = &mut self.local.bio_viewer;
            if let Some(mol) = &viewer.molecule {
                viewer.model_index = viewer
                    .model_index
                    .saturating_add_signed(delta)
                    .min(mol.models.len().saturating_sub(1));
            }
            cx.notify();
        }

        fn end_bio_drag(&mut self, cx: &mut Cx) {
            if self.local.bio_viewer.drag_anchor.take().is_some() {
                cx.notify();
            }
        }

        fn zoom_bio_gesture(&mut self, delta: f32, cx: &mut Cx) {
            if delta.abs() > f32::EPSILON {
                self.local.bio_viewer.zoom_by((1.0 + delta).clamp(0.5, 1.5));
                cx.stop_propagation();
                cx.notify();
            }
        }

        pub(crate) fn render_bio_molecule_viewer(
            &self,
            s: &AppSession,
            cx: &mut Cx,
        ) -> impl IntoElement {
            let v = &self.local.bio_viewer;
            let is_normal = self.break_ui_mode(cx) == BreakUiMode::Normal;
            let loading = v
                .loading
                .as_ref()
                .filter(|(token, gen_id, _)| self.bio_guard(*gen_id, cx) == Some(*token));
            let actions_disabled = s.locked || loading.is_some() || !is_normal;
            let has_mol = v.molecule.is_some();
            let can_clear = is_normal && (has_mol || v.error.is_some() || loading.is_some());

            let header_btns = UiSurface::row_wrap()
                .child(Btn::v_primary(
                    "bio-viewer-browse-btn",
                    "Browse Structure (.pdb / .cif / .xyz)…",
                    actions_disabled,
                    Self::browse_bio_structure,
                    cx,
                ))
                .child(Btn::view(
                    "bio-viewer-sample-caffeine-btn",
                    "Load Built-In Sample (Caffeine)",
                    Btn::Ghost,
                    actions_disabled,
                    Self::load_bio_sample_caffeine,
                    cx,
                ))
                .when(can_clear, |bar| {
                    bar.child(Btn::view(
                        "bio-viewer-clear-btn",
                        "Clear",
                        Btn::Ghost,
                        s.locked,
                        Self::clear_bio_structure,
                        cx,
                    ))
                });

            let header = PageHeader::new("3D Molecule Structure Viewer")
                .compact()
                .subtitle(
                    "Pure-Rust GPUI canvas · offline parser (.pdb / .cif / .xyz, max 16 MiB) · \
                 zero outbound traffic",
                )
                .right(header_btns)
                .render(cx);

            let mut card = UiSurface::card("bio-3d-viewer-card", cx).child(header);
            if let Some(err) = &v.error {
                card = card.child(
                    PostureBanner::new(NoticeTone::ErrorRed, "Could not load molecular structure")
                        .body(err.clone())
                        .render(cx),
                );
            }

            if let Some(mol) = &v.molecule {
                let model_count = mol.models.len();
                let model_ix = v.model_index.min(model_count.saturating_sub(1));
                let model = &mol.models[model_ix];
                let style = v.style;
                let bb_color = v.backbone_color;
                let is_dark = cx.theme().is_dark();

                let style_strip = SectionTabs::view_choices(
                    "bio-viewer-style",
                    RenderStyle::ITEMS,
                    style,
                    |this, next, cx| {
                        this.local.bio_viewer.style = next;
                        cx.notify();
                    },
                    cx,
                );
                let bb_strip = SectionTabs::view_choices(
                    "bio-viewer-bb-color",
                    BackboneColorMode::ITEMS,
                    bb_color,
                    |this, next, cx| {
                        this.local.bio_viewer.backbone_color = next;
                        cx.notify();
                    },
                    cx,
                );

                let (src_lbl, src_tone) = match mol.source {
                    StructureSource::File => ("Local File", NoticeTone::InfoBlue),
                    StructureSource::BuiltInSample => ("Built-In Sample", NoticeTone::Neutral),
                    StructureSource::BreakUiPreview => ("BreakUI Preview", NoticeTone::Neutral),
                };

                let mut camera =
                    |id: &'static str, label: &'static str, action: fn(&mut BioViewerState)| {
                        let update = move |this: &mut Self, cx: &mut Cx| {
                            action(&mut this.local.bio_viewer);
                            cx.notify();
                        };
                        Btn::v_ghost(id, label, update, cx)
                    };
                let reset = BioViewerState::reset_camera;
                let zoom_controls = h_flex()
                    .gap_1()
                    .items_center()
                    .child(camera("bio-viewer-zoom-out", "−", |v| v.zoom_by(0.8)))
                    .child(camera("bio-viewer-zoom-in", "+", |v| v.zoom_by(1.25)))
                    .child(camera("bio-viewer-reset-view", "Reset View", reset));

                let controls = UiSurface::bar()
                    .justify_between()
                    .child(
                        UiSurface::row_wrap()
                            .child(style_strip)
                            .when(style == RenderStyle::Backbone, |r| r.child(bb_strip))
                            .when(model_count > 1, |r| {
                                let plus = Format::pick(mol.models_truncated, "+", "");
                                let lbl = format!("Model {}/{model_count}{plus}", model_ix + 1);
                                let step =
                                    |id: &'static str, label: &'static str, delta, disabled| {
                                        let cb = cx.listener(move |this, _, _, cx| {
                                            this.step_bio_model(delta, cx)
                                        });
                                        Btn::of(id, label, Btn::Ghost, disabled, cb)
                                    };
                                r.child(step("bio-viewer-model-prev", "Prev", -1, model_ix == 0))
                                    .child(UiSurface::quiet(lbl, cx))
                                    .child(step(
                                        "bio-viewer-model-next",
                                        "Next",
                                        1,
                                        model_ix + 1 >= model_count,
                                    ))
                                    .child(Btn::view(
                                        "bio-viewer-play-btn",
                                        Format::pick(v.playing, "Pause", "Play"),
                                        if v.playing { Btn::Primary } else { Btn::Ghost },
                                        actions_disabled,
                                        Self::toggle_bio_playback,
                                        cx,
                                    ))
                            }),
                    )
                    .child(
                        UiSurface::row_wrap()
                            .child(StatusPill::label(src_lbl, src_tone, cx))
                            .children(
                                [
                                    (model.backbone_only, "Cα/P Backbone Fallback"),
                                    (model.truncated_atoms, "Capped at 12,000 atoms"),
                                ]
                                .into_iter()
                                .filter(|(show, _)| *show)
                                .map(|(_, label)| {
                                    StatusPill::label(label, NoticeTone::SecurityOrange, cx)
                                }),
                            )
                            .child(zoom_controls),
                    );
                card = card.child(controls);

                let mol_paint = Arc::clone(mol);
                let view = PaintView {
                    model_index: model_ix,
                    camera: (v.yaw, v.pitch, v.zoom),
                    style,
                    backbone_color: bb_color,
                    is_dark,
                };
                let dragging = v.drag_anchor.is_some();
                let mol_canvas = canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, _| paint_molecule(bounds, window, &mol_paint, &view),
                )
                .size_full();

                let caption = if style == RenderStyle::Backbone && model.backbone_links.is_empty() {
                    "Drag to orbit · Scroll/pinch to zoom · No Cα/P backbone (showing bond wireframe)"
                } else {
                    "Drag to orbit · Scroll/pinch to zoom"
                };
                let stage = div()
                    .id("bio-3d-viewport")
                    .relative()
                    .w_full()
                    .h(px(VIEWPORT_HEIGHT_PX))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .when(dragging, |d| d.cursor_grabbing())
                    .when(!dragging, |d| d.cursor_grab())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            this.local.bio_viewer.drag_anchor = Some(ev.position);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.end_bio_drag(cx);
                            return;
                        }
                        let viewer = &mut this.local.bio_viewer;
                        if let Some(prev) = viewer.drag_anchor {
                            let dx = f32::from(ev.position.x - prev.x);
                            let dy = f32::from(ev.position.y - prev.y);
                            viewer.yaw = (viewer.yaw + dx * 0.01).rem_euclid(std::f32::consts::TAU);
                            viewer.pitch = (viewer.pitch + dy * 0.01).clamp(-MAX_PITCH, MAX_PITCH);
                            viewer.drag_anchor = Some(ev.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.end_bio_drag(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.end_bio_drag(cx)),
                    )
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let dy: f32 = match ev.delta {
                            ScrollDelta::Pixels(p) => f32::from(p.y) * 0.004,
                            ScrollDelta::Lines(l) => l.y * 0.10,
                            ScrollDelta::Pages(p) => p.y * 0.35,
                        };
                        this.zoom_bio_gesture(dy, cx);
                    }))
                    .on_pinch(cx.listener(|this, ev: &PinchEvent, _, cx| {
                        this.zoom_bio_gesture(ev.delta, cx);
                    }))
                    .child(mol_canvas)
                    .child(
                        div()
                            .absolute()
                            .top_2()
                            .left_2()
                            .px_2()
                            .py_0p5()
                            .rounded(px(6.))
                            .bg(rgba(if is_dark { 0x00000088 } else { 0xFFFFFFCC }))
                            .text_size(px(11.))
                            .text_color(cx.theme().foreground)
                            .child(caption),
                    );
                card = card.child(stage);

                let count = |n: usize| Format::thousands(n as u64);
                let mut atoms_val = count(model.atoms.len());
                if model.atoms.len() != model.total_atoms_in_file {
                    atoms_val.push_str(&format!(" / {}", count(model.total_atoms_in_file)));
                }
                let [x, y, z] = mol.span_angstrom;
                let span_val = format!("{x:.1} × {y:.1} × {z:.1} Å");
                let conf_val = if mol.models_truncated {
                    format!("{model_count} / {}", mol.total_models_seen)
                } else {
                    model_count.to_string()
                };
                let detail = if model_ix > 0 {
                    model.rmsd_vs_first.map_or_else(
                        || "Unaligned RMSD —".to_owned(),
                        |rmsd| format!("Unaligned RMSD {rmsd:.2} Å vs M1 (centered, no rotation)"),
                    )
                } else if model_count == 1 && mol.source == StructureSource::BuiltInSample {
                    "sample (not a disk file)".to_owned()
                } else {
                    mol.format_label.to_owned()
                };
                let conf_sub = format!("Rg {:.2} Å · {detail}", model.rg_angstrom);
                let links = model.backbone_links.len();
                let links_sub = if model.bonds.is_empty() && links > 0 {
                    Format::plural(links, "backbone link", "backbone links")
                } else {
                    Format::plural(model.bonds.len(), "bond", "bonds")
                };
                let mut atom_detail = format!("{links_sub} · {}", mol.format_label);
                if let Some((lo, hi)) = model.b_factor_range {
                    atom_detail.push_str(&format!(" · B-factor {lo:.1}–{hi:.1}"));
                }
                let chains = format!("{} / {}", mol.chain_count, count(mol.residue_count));
                let formula = mol
                    .formula
                    .as_ref()
                    .map(|f| format!("Est. formula: {f}"))
                    .unwrap_or_else(|| "Macromolecule (>500 atoms)".into());
                let radius = format!("Radius {:.1} Å", mol.bounding_radius_angstrom);
                let tiles = [
                    ("Displayed / Total Atoms", atoms_val, atom_detail),
                    ("Chains / Residues", chains, formula),
                    ("Conformations", conf_val, conf_sub),
                    ("Bounding Span", span_val, radius),
                ];
                card = card.child(MetricStrip::tuples(tiles, cx));

                let mut meta_lines =
                    vec![format!("File: {} ({})", mol.file_name, mol.format_label)];
                if mol.format_label != "XYZ" {
                    let labels = &mol.chain_labels[..mol.chain_count.min(8)];
                    let more = Format::pick(mol.chain_count > labels.len(), " …", "");
                    meta_lines.push(format!("Chains: {}{more}", labels.join(", ")));
                }
                let path = mol
                    .source_path
                    .as_ref()
                    .map(|p| Format::middle_truncate(&p.display().to_string(), 96));
                for (label, value) in [
                    ("Header", &mol.header),
                    ("Title", &mol.title),
                    ("Path", &path),
                ] {
                    if let Some(text) = value {
                        meta_lines.push(format!("{label}: {text}"));
                    }
                }
                card = card.child(UiSurface::selectable_mono(
                    "bio-viewer-metadata-text",
                    meta_lines.join("\n"),
                    cx,
                ));
            } else {
                let empty_msg = if s.locked {
                    "Cloak is locked. Unlock to open local molecular structures.".to_owned()
                } else if let Some((_, _, name)) = loading {
                    format!("Opening {name}…")
                } else if !is_normal {
                    "Empty BreakUI preview state (no disk read performed).".to_owned()
                } else {
                    "No structure loaded from disk. Click Browse Structure (.pdb / .cif / .xyz)… to \
                 inspect a local file offline, or load the built-in Caffeine sample to test 3D \
                 orbit and zoom."
                    .to_owned()
                };
                card = card.child(
                    EmptyState::new("bio-3d-viewport-empty", "3D Molecule Viewport", empty_msg)
                        .centered()
                        .render(cx)
                        .h(px(150.)),
                );
            }

            card
        }
    }
}

#[cfg(not(feature = "pack-science-notebooks"))]
mod disabled {
    use cloak_ui_kit::BreakUiMode;

    #[derive(Default)]
    pub(crate) struct BioViewerState;

    impl BioViewerState {
        pub(crate) fn clear_and_cancel(&mut self) {}
        pub(crate) fn on_lock(&mut self) {}
        pub(crate) fn has_active_data(&self) -> bool {
            false
        }
        pub(crate) fn on_break_ui_change(&mut self, _mode: BreakUiMode) {}
    }
}

#[cfg(test)]
#[cfg(feature = "pack-science-notebooks")]
mod tests {
    use cloak_pack_science_notebooks::structure::{
        ParsedMolecule, StructureSource, build_caffeine_sample, chain_rgb, parse_structure_text,
    };
    use std::sync::atomic::AtomicBool;

    fn cif(rows: &str) -> ParsedMolecule {
        let text = format!(
            "data_test\nloop_\n_atom_site.pdbx_PDB_model_num\n_atom_site.label_asym_id\n\
             _atom_site.label_seq_id\n_atom_site.label_comp_id\n_atom_site.label_atom_id\n\
             _atom_site.Cartn_x\n_atom_site.Cartn_y\n_atom_site.Cartn_z\n{rows}"
        );
        parse_structure_text(
            &text,
            "test.cif",
            "cif",
            None,
            StructureSource::File,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    #[test]
    fn xyz_has_no_backbone_rmsd() {
        assert_eq!(build_caffeine_sample().models[0].rmsd_vs_first, None);
    }

    #[test]
    fn rmsd_requires_the_same_ordered_backbone() {
        let mol = cif("1 AA 1 ALA CA 0 0 0\n1 AA 2 GLY CA 3 0 0\n\
             2 AA 1 ALA CA 1 0 0\n2 AA 2 GLY CA 4 0 0\n\
             3 AA 1 ALA CA 0 0 0\n\
             4 AA 2 GLY CA 3 0 0\n4 AA 1 ALA CA 0 0 0\n\
             5 AA 1 ALA CA 0 0 0\n5 AB 2 GLY CA 3 0 0");
        let rmsds: Vec<_> = mol.models.iter().map(|m| m.rmsd_vs_first).collect();
        assert_eq!(rmsds, [Some(0.0), Some(0.0), None, None, None]);
    }

    #[test]
    fn mmcif_keeps_distinct_chain_labels_and_links() {
        let mol = cif("1 AA 1 ALA CA 0 0 0\n1 AA 2 GLY CA 3 0 0\n1 AB 1 ALA CA 6 0 0");
        assert_eq!(mol.chain_labels, ["AA", "AB"]);
        assert_eq!((mol.chain_count, mol.residue_count), (2, 3));
        let model = &mol.models[0];
        assert_eq!(model.backbone_links, [(0, 1)]);
        let (a, b) = (model.atoms[0].chain, model.atoms[2].chain);
        assert_ne!(chain_rgb(a, true), chain_rgb(b, true));
    }
}
