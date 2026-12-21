//! Interactive pure-Rust GPUI `canvas` 3D molecule structure viewer for `Work -> Bio & Molecule`.
//!
//! Runs natively at GPU speed on macOS, Windows, and Linux with zero webview or extra crates:
//! - Strictly off-UI-thread, bounded (`16 MiB`), symlink-rejected offline parser for
//!   PDB (`.pdb`), mmCIF (`.cif` / `.mmcif`), and XYZ (`.xyz`).
//! - Bounded atom rendering cap (`12_000` atoms per model) with automatic `CA`/`P` backbone
//!   fallback and explicit badges when structures exceed the detail cap.
//! - Multi-model / conformation trajectory switcher with radius of gyration (Rg) and
//!   unaligned, translation-centered `CA`/`P` RMSD relative to model 1 (no Kabsch rotation).
//! - Depth-sorted painter's algorithm with SDF-rounded GPU quads (diffuse + specular dot),
//!   depth fog, Light/Dark mode palettes, drag-to-orbit, scroll/pinch-to-zoom, and accessible
//!   toolbar controls.
//! - Strict honesty & isolation: zero fabricated files in `BreakUiMode::Normal`, zero disk
//!   reads in `BreakUiMode != Normal`, and immediate wipe of loaded paths/atoms on lock or drop.

use super::schema::WorkTabId;
use super::shell::app_shell::{
    WorkAsyncSlot, choice_set, spawn_blocking_guarded, spawn_path_picker,
};
use super::state::{Cx, WorkWorkbenchView};
use crate::spheres::local::reject_windows_reparse_points;
use crate::state::{AppSession, GuardToken};
use cloak_core::storage::{read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, banner, btn, card_box, end_truncate, format_thousands,
    human_plural, metrics_rows, middle_truncate, pick, quiet_value, row_wrap, section_heading_sm,
    selectable_mono, status_pill, v_btn, v_ghost, v_primary, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(crate) const MAX_STRUCTURE_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_RENDER_ATOMS: usize = 12_000;
const MAX_MODELS: usize = 120;
const MAX_TOTAL_STORED_ATOMS: usize = 240_000;
const MAX_RENDER_BONDS: usize = 24_000;
const MAX_XYZ_ATOMS_PER_FRAME: usize = 500_000;
const MAX_TITLE_CHARS: usize = 220;
const DEFAULT_YAW: f32 = 0.48;
const DEFAULT_PITCH: f32 = 0.28;
const DEFAULT_ZOOM: f32 = 1.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 4.5;
const MAX_PITCH: f32 = 1.48;
const VIEWPORT_HEIGHT_PX: f32 = 300.0;
const SPATIAL_CELL_ANGSTROM: f32 = 2.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RenderStyle {
    #[default]
    BallAndStick,
    Backbone,
    Spacefill,
}

impl RenderStyle {
    pub(crate) const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::BallAndStick, "Ball & Stick"),
        (Self::Backbone, "Backbone"),
        (Self::Spacefill, "Spacefill"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BackboneColorMode {
    #[default]
    Spectrum,
    Chain,
    Mobility,
}

impl BackboneColorMode {
    pub(crate) const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Spectrum, "N→C Spectrum"),
        (Self::Chain, "By Chain"),
        (Self::Mobility, "Mobility"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StructureSource {
    File,
    BuiltInSample,
    BreakUiPreview,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Atom {
    pub pos: [f32; 3],
    pub element: [u8; 2],
    pub chain: u32,
    pub is_backbone: bool,
    pub mobility_t: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct MoleculeModel {
    pub atoms: Vec<Atom>,
    pub bonds: Vec<(u32, u32)>,
    pub backbone_links: Vec<(u32, u32)>,
    pub total_atoms_in_file: usize,
    pub backbone_only: bool,
    pub truncated_atoms: bool,
    pub rg_angstrom: f32,
    pub rmsd_vs_first: Option<f32>,
    pub b_factor_range: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedMolecule {
    pub file_name: String,
    pub source_path: Option<PathBuf>,
    pub source: StructureSource,
    pub format_label: &'static str,
    pub header: Option<String>,
    pub title: Option<String>,
    pub models: Vec<MoleculeModel>,
    pub total_models_seen: usize,
    pub models_truncated: bool,
    pub chain_count: usize,
    pub chain_labels: Vec<String>,
    pub residue_count: usize,
    pub formula: Option<String>,
    pub span_angstrom: [f32; 3],
    pub bounding_radius_angstrom: f32,
}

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
        if !matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
            self.install_molecule(build_break_ui_preview(mode));
        }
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

fn sanitize_single_line(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    end_truncate(&collapsed, max_chars)
}

fn format_for_ext(ext: &str) -> Option<&'static str> {
    match ext {
        "pdb" => Some("PDB"),
        "cif" | "mmcif" => Some("mmCIF"),
        "xyz" => Some("XYZ"),
        _ => None,
    }
}

/// Strictly bounded, symlink-rejected offline structure reader safe for background threads.
pub(crate) fn load_structure_file_blocking(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<ParsedMolecule, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Structure load cancelled.".into());
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| sanitize_single_line(s, 120))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "structure".into());
    if !path.is_absolute() {
        return Err(format!(
            "Refused {file_name}: choose an absolute local file path."
        ));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if format_for_ext(&ext).is_none() {
        return Err(format!(
            "Unsupported format for {file_name}. Choose a .pdb, .cif, .mmcif, or .xyz file."
        ));
    }
    reject_windows_reparse_points(
        path,
        &format!("Refused {file_name}: reparse points are not allowed."),
    )?;
    reject_symlink_path(path).map_err(|_| {
        format!("Refused {file_name}: symbolic links and parent traversal paths are not allowed.")
    })?;
    let bytes = read_bounded_regular_file_if_present(
        path,
        MAX_STRUCTURE_FILE_BYTES,
        "molecular structure",
    )
    .map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            let msg = e.to_string();
            if msg.contains("symlink") || msg.contains("parent traversal") {
                format!(
                    "Refused {file_name}: symbolic links and parent traversal paths are not allowed."
                )
            } else {
                format!("Refused {file_name}: permission denied while reading file.")
            }
        }
        std::io::ErrorKind::InvalidInput => format!(
            "Refused {file_name}: only regular local files (no pipes, sockets, or devices) are allowed."
        ),
        std::io::ErrorKind::InvalidData => format!(
            "Refused {file_name}: exceeds the 16 MiB local structure viewer limit."
        ),
        _ => format!("Could not read {file_name}: {e}"),
    })?
    .ok_or_else(|| format!("Structure file not found ({file_name})."))?;
    if cancel.load(Ordering::Acquire) {
        return Err("Structure load cancelled.".into());
    }
    if bytes.is_empty() {
        return Err(format!("Refused {file_name}: file is empty."));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("Could not read {file_name} as valid UTF-8 text."))?;
    parse_structure_text(
        &text,
        &file_name,
        &ext,
        Some(path.to_path_buf()),
        StructureSource::File,
        cancel,
    )
}

#[derive(Clone, Copy)]
struct RawAtom {
    pos: [f32; 3],
    b_factor: Option<f32>,
    serial: u32,
    element: [u8; 2],
    chain: u32,
    residue: (i32, [u8; 4]),
    is_backbone: bool,
    is_phosphorus: bool,
    break_before: bool,
}

#[derive(Default)]
struct RawModelBuilder {
    atoms: Vec<RawAtom>,
    total_atoms: usize,
    has_backbone: bool,
    backbone_only: bool,
    truncated_atoms: bool,
    chains: BTreeSet<u32>,
    residues: BTreeSet<(u32, i32, [u8; 4])>,
    element_counts: BTreeMap<[u8; 2], usize>,
    pending_break: bool,
}

struct AtomInput {
    serial: u32,
    pos: [f32; 3],
    b_factor: Option<f32>,
    element: [u8; 2],
    chain: u32,
    res_seq: i32,
    res_key: [u8; 4],
    is_backbone: bool,
    is_phosphorus: bool,
}

fn valid_coord(v: f32) -> bool {
    v.is_finite() && v.abs() <= 1.0e7
}

fn retain_backbone_preserving_breaks(atoms: &mut Vec<RawAtom>) -> bool {
    let mut carry_break = false;
    atoms.retain_mut(|atom| {
        carry_break |= atom.break_before;
        if atom.is_backbone {
            atom.break_before = std::mem::take(&mut carry_break);
        }
        atom.is_backbone
    });
    carry_break
}

impl RawModelBuilder {
    fn push(&mut self, item: AtomInput, track_meta: bool) {
        self.total_atoms = self.total_atoms.saturating_add(1);
        if track_meta {
            self.chains.insert(item.chain);
            self.residues
                .insert((item.chain, item.res_seq, item.res_key));
            if self.total_atoms <= 500 {
                *self.element_counts.entry(item.element).or_insert(0) += 1;
            } else if !self.element_counts.is_empty() {
                self.element_counts.clear();
            }
        }
        if !self.backbone_only && self.atoms.len() >= MAX_RENDER_ATOMS {
            if self.has_backbone || item.is_backbone {
                self.backbone_only = true;
                self.truncated_atoms = false;
                self.pending_break |= retain_backbone_preserving_breaks(&mut self.atoms);
            } else {
                self.truncated_atoms = true;
                return;
            }
        }
        if self.backbone_only && !item.is_backbone {
            return;
        }
        if self.atoms.len() >= MAX_RENDER_ATOMS {
            self.truncated_atoms = true;
            return;
        }
        self.has_backbone |= item.is_backbone;
        self.atoms.push(RawAtom {
            pos: item.pos,
            b_factor: item.b_factor,
            serial: item.serial,
            element: item.element,
            chain: item.chain,
            residue: (item.res_seq, item.res_key),
            is_backbone: item.is_backbone,
            is_phosphorus: item.is_phosphorus,
            break_before: self.pending_break,
        });
        self.pending_break = false;
    }
}

fn res_key_bytes(res_name: &str) -> [u8; 4] {
    let mut out = [b' '; 4];
    for (slot, b) in out.iter_mut().zip(res_name.bytes().take(4)) {
        *slot = b.to_ascii_uppercase();
    }
    out
}

type ElementSpec = (u8, [u8; 2], f32, f32, u32, u32);

const ELEMENTS: &[ElementSpec] = &[
    (1, *b"H ", 0.31, 1.20, 0xF3F4F6, 0xCBD5E1),
    (5, *b"B ", 0.84, 1.92, 0xFB7185, 0xFB7185),
    (6, *b"C ", 0.76, 1.70, 0x9CA3AF, 0x4B5563),
    (7, *b"N ", 0.71, 1.55, 0x60A5FA, 0x2563EB),
    (8, *b"O ", 0.66, 1.52, 0xEF4444, 0xEF4444),
    (9, *b"F ", 0.57, 1.47, 0x22C55E, 0x22C55E),
    (11, *b"Na", 1.66, 2.27, 0xA855F7, 0xA855F7),
    (12, *b"Mg", 1.41, 1.73, 0x65A30D, 0x65A30D),
    (14, *b"Si", 1.11, 2.10, 0xD6B48E, 0xD6B48E),
    (15, *b"P ", 1.07, 1.80, 0xF97316, 0xF97316),
    (16, *b"S ", 1.05, 1.80, 0xFACC15, 0xCA8A04),
    (17, *b"Cl", 1.02, 1.75, 0x16A34A, 0x16A34A),
    (19, *b"K ", 2.03, 2.75, 0x7E22CE, 0x7E22CE),
    (20, *b"Ca", 1.76, 2.31, 0x4ADE80, 0x4ADE80),
    (26, *b"Fe", 1.32, 1.94, 0xEA580C, 0xEA580C),
    (29, *b"Cu", 1.32, 1.40, 0xD97706, 0xD97706),
    (30, *b"Zn", 1.22, 1.39, 0x818CF8, 0x818CF8),
    (34, *b"Se", 1.20, 1.90, 0xF59E0B, 0xF59E0B),
    (35, *b"Br", 1.20, 1.85, 0xB91C1C, 0xB91C1C),
    (53, *b"I ", 1.39, 1.98, 0x9333EA, 0x9333EA),
];

fn normalize_element(raw: &str) -> Option<[u8; 2]> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let z = trimmed.parse::<u8>().ok()?;
        return Some(ELEMENTS.iter().find(|e| e.0 == z).map_or(*b"X ", |e| e.1));
    }
    let mut letters = trimmed.bytes().filter(|b| b.is_ascii_alphabetic());
    let first = letters.next()?.to_ascii_uppercase();
    let second = letters.next().map_or(b' ', |b| b.to_ascii_lowercase());
    Some([first, second])
}

fn infer_pdb_element(col_elem: &str, atom_name: &str, res_name: &str, is_het: bool) -> [u8; 2] {
    if let Some(el) = normalize_element(col_elem) {
        return el;
    }
    let mut letters = atom_name.bytes().filter(u8::is_ascii_alphabetic);
    let first = letters.next().unwrap_or(b'C').to_ascii_uppercase();
    let second = letters.next().unwrap_or(b' ').to_ascii_lowercase();
    let symbol = [first, second];
    let two_letter = match &symbol {
        b"Ca" => is_het || res_name.eq_ignore_ascii_case("CA"),
        b"Co" => is_het,
        _ => [
            *b"Fe", *b"Mg", *b"Zn", *b"Na", *b"Cl", *b"Br", *b"Si", *b"Se", *b"Mn", *b"Cu", *b"Ni",
            *b"Pt", *b"Au", *b"Ag", *b"Hg", *b"Li",
        ]
        .contains(&symbol),
    };
    if two_letter { symbol } else { [first, b' '] }
}

fn format_hill_formula(counts: &BTreeMap<[u8; 2], usize>) -> Option<String> {
    if counts.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut push = |el: [u8; 2], n: usize| {
        out.push(el[0] as char);
        if el[1] != b' ' {
            out.push(el[1] as char);
        }
        if n > 1 {
            out.push_str(&n.to_string());
        }
    };
    let has_carbon = counts.contains_key(b"C ");
    if has_carbon {
        for el in [*b"C ", *b"H "] {
            if let Some(&n) = counts.get(&el) {
                push(el, n);
            }
        }
    }
    for (&el, &n) in counts {
        if !has_carbon || (el != *b"C " && el != *b"H ") {
            push(el, n);
        }
    }
    Some(out)
}

struct ElementStyle {
    covalent: f32,
    vdw: f32,
    dark: u32,
    light: u32,
}

fn element_style(el: [u8; 2]) -> ElementStyle {
    let (_, _, covalent, vdw, dark, light) = ELEMENTS
        .iter()
        .find(|e| e.1 == el)
        .copied()
        .unwrap_or((0, el, 1.10, 1.70, 0xE879F9, 0xE879F9));
    ElementStyle {
        covalent,
        vdw,
        dark,
        light,
    }
}

fn chain_rgb(chain: u32, is_dark: bool) -> u32 {
    const DARK: [u32; 8] = [
        0x38BDF8, 0x34D399, 0xFBBF24, 0xF472B6, 0xA78BFA, 0xFB923C, 0x2DD4BF, 0xF87171,
    ];
    const LIGHT: [u32; 8] = [
        0x0284C7, 0x059669, 0xD97706, 0xDB2777, 0x7C3AED, 0xEA580C, 0x0D9488, 0xDC2626,
    ];
    let palette = if is_dark { &DARK } else { &LIGHT };
    // Spread extra chains over 21 bits. The low three bits avoid the theme's palette.
    palette
        .get(chain as usize)
        .copied()
        .unwrap_or_else(|| (chain.wrapping_mul(0x9E3778) & 0xFFFFFF) | if is_dark { 5 } else { 3 })
}

fn spectrum_rgb(t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let (r, g, b) = if t < 0.25 {
        let u = t / 0.25;
        (0.15, 0.35 + 0.55 * u, 0.95)
    } else if t < 0.5 {
        let u = (t - 0.25) / 0.25;
        (0.15 + 0.10 * u, 0.90, 0.95 - 0.55 * u)
    } else if t < 0.75 {
        let u = (t - 0.5) / 0.25;
        (0.25 + 0.70 * u, 0.90 - 0.10 * u, 0.40 - 0.28 * u)
    } else {
        let u = (t - 0.75) / 0.25;
        (0.95, 0.80 - 0.56 * u, 0.12 + 0.08 * u)
    };
    (((r * 255.0) as u32) << 16) | (((g * 255.0) as u32) << 8) | ((b * 255.0) as u32)
}

fn mobility_rgb(t: f32, is_dark: bool) -> u32 {
    let stops = if is_dark {
        [0x609EFF, 0x22D3D1, 0xFFC145, 0xFF7166]
    } else {
        [0x154FD1, 0x007F84, 0xB56900, 0xD93B35]
    };
    let position = t.clamp(0.0, 1.0) * 3.0;
    let i = (position as usize).min(2);
    mix_rgb(stops[i], stops[i + 1], position - i as f32)
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    dx * dx + dy * dy + dz * dz
}

fn compute_bonds(
    atoms: &[RawAtom],
    conect: &[(u32, u32)],
    backbone_only: bool,
    cancel: &AtomicBool,
) -> Result<Vec<(u32, u32)>, String> {
    if backbone_only || atoms.len() < 2 {
        return Ok(Vec::new());
    }
    let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut degree = vec![0u8; atoms.len()];
    if !conect.is_empty() {
        let mut by_serial: HashMap<u32, u32> = HashMap::with_capacity(atoms.len());
        for (i, a) in atoms.iter().enumerate() {
            by_serial.entry(a.serial).or_insert(i as u32);
        }
        for &(sa, sb) in conect {
            if seen.len() >= MAX_RENDER_BONDS {
                break;
            }
            if let (Some(&ia), Some(&ib)) = (by_serial.get(&sa), by_serial.get(&sb))
                && ia != ib
            {
                let pair = (ia.min(ib), ia.max(ib));
                if seen.insert(pair) {
                    degree[pair.0 as usize] = degree[pair.0 as usize].saturating_add(1);
                    degree[pair.1 as usize] = degree[pair.1 as usize].saturating_add(1);
                }
            }
        }
    }
    let max_deg = |el: [u8; 2]| -> u8 {
        if el == *b"H " {
            1
        } else if el == *b"F " || el == *b"Cl" || el == *b"Br" || el == *b"I " {
            2
        } else {
            6
        }
    };
    let inv_cell = 1.0 / SPATIAL_CELL_ANGSTROM;
    let cell_of = |p: [f32; 3]| -> (i32, i32, i32) {
        (
            (p[0] * inv_cell).floor() as i32,
            (p[1] * inv_cell).floor() as i32,
            (p[2] * inv_cell).floor() as i32,
        )
    };
    const MAX_BUCKET_ATOMS: usize = 48;
    let mut grid: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::with_capacity(atoms.len());
    for (i, a) in atoms.iter().enumerate() {
        let bucket = grid.entry(cell_of(a.pos)).or_default();
        if bucket.len() < MAX_BUCKET_ATOMS {
            bucket.push(i as u32);
        }
    }
    'outer: for (i, a) in atoms.iter().enumerate() {
        if i & 511 == 0 && cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        if seen.len() >= MAX_RENDER_BONDS {
            break;
        }
        let max_i = max_deg(a.element);
        if degree[i] >= max_i {
            continue;
        }
        let ra = element_style(a.element).covalent;
        let (cx, cy, cz) = cell_of(a.pos);
        for dx in -1..=1 {
            let Some(nx) = cx.checked_add(dx) else {
                continue;
            };
            for dy in -1..=1 {
                let Some(ny) = cy.checked_add(dy) else {
                    continue;
                };
                for dz in -1..=1 {
                    let Some(nz) = cz.checked_add(dz) else {
                        continue;
                    };
                    let Some(bucket) = grid.get(&(nx, ny, nz)) else {
                        continue;
                    };
                    for &j_u32 in bucket {
                        let j = j_u32 as usize;
                        if j <= i || degree[j] >= max_deg(atoms[j].element) {
                            continue;
                        }
                        let b = &atoms[j];
                        if a.element == *b"H " && b.element == *b"H " {
                            continue;
                        }
                        let max_d = (ra + element_style(b.element).covalent + 0.42).min(2.75);
                        let d2 = dist_sq(a.pos, b.pos);
                        if (0.16..=max_d * max_d).contains(&d2) && seen.insert((i as u32, j_u32)) {
                            degree[i] = degree[i].saturating_add(1);
                            degree[j] = degree[j].saturating_add(1);
                            if seen.len() >= MAX_RENDER_BONDS {
                                break 'outer;
                            }
                            if degree[i] >= max_i {
                                continue 'outer;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(seen.into_iter().collect())
}

fn compute_backbone_links(atoms: &[RawAtom]) -> Vec<(u32, u32)> {
    let mut links = Vec::new();
    let mut prev: Option<(u32, u32, bool, [f32; 3])> = None;
    for (i, a) in atoms.iter().enumerate() {
        if a.break_before {
            prev = None;
        }
        if !a.is_backbone {
            continue;
        }
        if let Some((pi, p_chain, p_phos, p_pos)) = prev
            && p_chain == a.chain
            && p_phos == a.is_phosphorus
        {
            let max_d: f32 = if a.is_phosphorus { 8.0 } else { 4.6 };
            if dist_sq(p_pos, a.pos) <= max_d * max_d {
                links.push((pi, i as u32));
            }
        }
        prev = Some((i as u32, a.chain, a.is_phosphorus, a.pos));
    }
    links
}

#[derive(Default)]
struct ParsedRaw {
    header: Option<String>,
    title: Option<String>,
    chain_indices: HashMap<String, u32>,
    models: Vec<RawModelBuilder>,
    total_models_seen: usize,
    models_truncated: bool,
    stored_atoms: usize,
    conect: Vec<(u32, u32)>,
}

impl ParsedRaw {
    fn chain_id(&mut self, raw: &str) -> u32 {
        let label = match raw.trim() {
            "" | "." | "?" => "A",
            label => label,
        };
        if let Some(&index) = self.chain_indices.get(label) {
            return index;
        }
        let index = self.chain_indices.len() as u32;
        self.chain_indices.insert(label.to_owned(), index);
        index
    }

    fn at_capacity(&self) -> bool {
        self.models_truncated
            || self.models.len() >= MAX_MODELS
            || self.stored_atoms >= MAX_TOTAL_STORED_ATOMS
    }

    fn push_model(&mut self, current: &mut RawModelBuilder) {
        let model = std::mem::take(current);
        if model.total_atoms == 0 {
            return;
        }
        self.total_models_seen = self.total_models_seen.saturating_add(1);
        let next_total = self.stored_atoms.saturating_add(model.atoms.len());
        if !self.models_truncated
            && self.models.len() < MAX_MODELS
            && (self.models.is_empty() || next_total <= MAX_TOTAL_STORED_ATOMS)
        {
            self.stored_atoms = next_total;
            self.models.push(model);
        } else {
            self.models_truncated = true;
        }
    }
}

fn parse_pdb(text: &str, cancel: &AtomicBool) -> Result<ParsedRaw, String> {
    let mut parsed = ParsedRaw::default();
    let mut title_parts = Vec::new();
    let mut cur = RawModelBuilder::default();
    let mut fallback_serial = 1u32;
    let mut offsets = Vec::with_capacity(81);

    for (line_ix, line) in text.lines().enumerate() {
        if line_ix & 2047 == 0 && cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        // PDB columns count characters. Only non-ASCII records need a byte-offset map.
        offsets.clear();
        if !line.is_ascii() {
            offsets.extend(line.char_indices().take(81).map(|(i, _)| i));
        }
        let offset = |i: usize| {
            if offsets.is_empty() {
                i.min(line.len())
            } else {
                offsets.get(i).copied().unwrap_or(line.len())
            }
        };
        let field = |start, end| &line[offset(start)..offset(end)];
        let col = |start, end| field(start, end).trim();
        if line.starts_with("HEADER") && parsed.header.is_none() {
            let combined = [col(62, 66), col(10, 50)]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if !combined.is_empty() {
                parsed.header = Some(sanitize_single_line(&combined, 120));
            }
        } else if line.starts_with("TITLE ") {
            let part = col(10, 80);
            if !part.is_empty() && title_parts.len() < 8 {
                title_parts.push(part);
            }
        } else if line.starts_with("MODEL") || line.starts_with("ENDMDL") {
            parsed.push_model(&mut cur);
        } else if line.starts_with("TER") {
            cur.pending_break = true;
        } else if line.starts_with("CONECT") && parsed.conect.len() < MAX_RENDER_BONDS * 2 {
            if let Ok(src) = col(6, 11).parse::<u32>() {
                for start in [11, 16, 21, 26] {
                    if let Ok(dst) = col(start, start + 5).parse::<u32>()
                        && dst != src
                    {
                        parsed.conect.push((src, dst));
                    }
                }
            }
        } else if line.starts_with("ATOM  ") || line.starts_with("HETATM") {
            if parsed.at_capacity() {
                cur.total_atoms = cur.total_atoms.saturating_add(1);
                continue;
            }
            let is_het = line.starts_with("HETATM");
            if field(53, 54).is_empty() || !matches!(field(16, 17), " " | "A" | "1") {
                continue;
            }
            let [Ok(x), Ok(y), Ok(z)] =
                [30, 38, 46].map(|start| col(start, start + 8).parse::<f32>())
            else {
                continue;
            };
            let pos = [x, y, z];
            if !pos.into_iter().all(valid_coord) {
                continue;
            }
            let serial = col(6, 11).parse().unwrap_or(fallback_serial);
            fallback_serial = fallback_serial.saturating_add(1);
            let atom_name = col(12, 16).to_ascii_uppercase();
            let res_name = col(17, 20).to_ascii_uppercase();
            let chain = parsed.chain_id(col(21, 22));
            let res_seq = col(22, 26).parse().unwrap_or(0);
            let element = infer_pdb_element(col(76, 78), &atom_name, &res_name, is_het);
            let is_ca = !is_het && atom_name == "CA" && element != *b"Ca";
            let is_p = !is_het && atom_name == "P";
            cur.push(
                AtomInput {
                    serial,
                    pos,
                    b_factor: col(60, 66).parse::<f32>().ok().filter(|v| v.is_finite()),
                    element,
                    chain,
                    res_seq,
                    res_key: res_key_bytes(&res_name),
                    is_backbone: is_ca || is_p,
                    is_phosphorus: is_p,
                },
                parsed.models.is_empty(),
            );
        }
    }
    parsed.push_model(&mut cur);
    if !title_parts.is_empty() {
        parsed.title = Some(sanitize_single_line(
            &title_parts.join(" "),
            MAX_TITLE_CHARS,
        ));
    }
    Ok(parsed)
}

fn parse_xyz(text: &str, cancel: &AtomicBool) -> Result<ParsedRaw, String> {
    let mut lines = text.lines();
    let mut parsed = ParsedRaw::default();
    let chain = parsed.chain_id("A");

    while let Some(count_line) = lines.next() {
        let trimmed = count_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        let n = trimmed.parse::<usize>().map_err(|_| {
            "Invalid XYZ header: expected an integer atom count on line 1.".to_owned()
        })?;
        if n == 0 || n > MAX_XYZ_ATOMS_PER_FRAME {
            return Err(format!(
                "Invalid XYZ atom count ({n}): must be between 1 and {}.",
                format_thousands(MAX_XYZ_ATOMS_PER_FRAME as u64)
            ));
        }
        let comment = lines
            .next()
            .ok_or_else(|| "Invalid XYZ file: missing comment line after atom count.".to_owned())?;
        if parsed.title.is_none() {
            let clean = sanitize_single_line(comment, MAX_TITLE_CHARS);
            if !clean.is_empty() {
                parsed.title = Some(clean);
            }
        }
        let mut cur = RawModelBuilder::default();
        let skip_store = parsed.at_capacity();
        for i in 0..n {
            if i & 2047 == 0 && cancel.load(Ordering::Acquire) {
                return Err("Structure load cancelled.".into());
            }
            let atom_line = lines.next().ok_or_else(|| {
                format!("Truncated XYZ frame: expected {n} atom lines, found {i}.")
            })?;
            if skip_store {
                cur.total_atoms = cur.total_atoms.saturating_add(1);
                continue;
            }
            let mut parts = atom_line.split_whitespace();
            let (Some(el_raw), Some(xs), Some(ys), Some(zs)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return Err(format!(
                    "Malformed XYZ atom line {} (expected elem x y z).",
                    i + 3
                ));
            };
            let (Ok(x), Ok(y), Ok(z)) = (xs.parse::<f32>(), ys.parse::<f32>(), zs.parse::<f32>())
            else {
                return Err(format!("Non-numeric XYZ coordinates on atom {}.", i + 1));
            };
            if !valid_coord(x) || !valid_coord(y) || !valid_coord(z) {
                return Err(format!(
                    "Non-finite or out-of-range XYZ coordinates on atom {}.",
                    i + 1
                ));
            }
            let el = normalize_element(el_raw).unwrap_or(*b"C ");
            cur.push(
                AtomInput {
                    serial: (i + 1) as u32,
                    pos: [x, y, z],
                    b_factor: None,
                    element: el,
                    chain,
                    res_seq: 1,
                    res_key: *b"LIG ",
                    is_backbone: false,
                    is_phosphorus: false,
                },
                parsed.models.is_empty(),
            );
        }
        parsed.push_model(&mut cur);
    }
    Ok(parsed)
}

fn tokenize_cif_line(
    line: &str,
    out: &mut Vec<(String, bool)>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut next_check = 4_096usize;
    let check_cancel = |pos: usize, next: &mut usize| -> Result<(), String> {
        if pos >= *next {
            if cancel.load(Ordering::Relaxed) {
                return Err("Structure load cancelled.".into());
            }
            *next = pos.saturating_add(4_096);
        }
        Ok(())
    };
    while i < len {
        check_cancel(i, &mut next_check)?;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
            check_cancel(i, &mut next_check)?;
        }
        if i >= len || bytes[i] == b'#' {
            break;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            let start = i;
            while i < len {
                if bytes[i] == q && (i + 1 == len || bytes[i + 1].is_ascii_whitespace()) {
                    break;
                }
                i += 1;
                check_cancel(i, &mut next_check)?;
            }
            out.push((line[start..i].to_owned(), true));
            if i < len && bytes[i] == q {
                i += 1;
            }
        } else {
            let start = i;
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
                check_cancel(i, &mut next_check)?;
            }
            out.push((line[start..i].to_owned(), false));
        }
    }
    Ok(())
}

fn is_cif_keyword(tok: &str, quoted: bool) -> bool {
    if quoted {
        return false;
    }
    if tok.starts_with('_') {
        return true;
    }
    let low = tok.to_ascii_lowercase();
    low == "loop_"
        || low == "stop_"
        || low == "global_"
        || low.starts_with("data_")
        || low.starts_with("save_")
}

const CIF_HEADERS: [&str; 17] = [
    "_atom_site.cartn_x",
    "_atom_site.cartn_y",
    "_atom_site.cartn_z",
    "_atom_site.type_symbol",
    "_atom_site.label_atom_id",
    "_atom_site.auth_atom_id",
    "_atom_site.label_asym_id",
    "_atom_site.auth_asym_id",
    "_atom_site.label_seq_id",
    "_atom_site.auth_seq_id",
    "_atom_site.label_comp_id",
    "_atom_site.auth_comp_id",
    "_atom_site.label_alt_id",
    "_atom_site.group_pdb",
    "_atom_site.pdbx_pdb_model_num",
    "_atom_site.id",
    "_atom_site.b_iso_or_equiv",
];
const CIF_X: usize = 0;
const CIF_Y: usize = 1;
const CIF_Z: usize = 2;
const CIF_SYM: usize = 3;
const CIF_LATOM: usize = 4;
const CIF_AATOM: usize = 5;
const CIF_LASYM: usize = 6;
const CIF_AASYM: usize = 7;
const CIF_LSEQ: usize = 8;
const CIF_ASEQ: usize = 9;
const CIF_LCOMP: usize = 10;
const CIF_ACOMP: usize = 11;
const CIF_ALT: usize = 12;
const CIF_GRP: usize = 13;
const CIF_MDL: usize = 14;
const CIF_ID: usize = 15;
const CIF_B_FACTOR: usize = 16;

struct CifAtomCols {
    cols: [Option<usize>; CIF_HEADERS.len()],
    width: usize,
}

impl CifAtomCols {
    fn from_headers(headers: &[String]) -> Option<Self> {
        if headers.is_empty()
            || !headers.iter().all(|h| {
                h.get(..11)
                    .is_some_and(|p| p.eq_ignore_ascii_case("_atom_site."))
            })
        {
            return None;
        }
        let mut cols = [None; CIF_HEADERS.len()];
        for (i, h) in headers.iter().enumerate() {
            if let Some(slot) = CIF_HEADERS.iter().position(|k| h.eq_ignore_ascii_case(k)) {
                cols[slot] = Some(i);
            }
        }
        (cols[CIF_X].is_some() && cols[CIF_Y].is_some() && cols[CIF_Z].is_some()).then_some(Self {
            cols,
            width: headers.len(),
        })
    }

    fn val<'a>(&self, row: &'a [String], ix: usize) -> &'a str {
        self.cols[ix]
            .and_then(|i| row.get(i))
            .map_or("", String::as_str)
    }
}

fn parse_cif_f32(raw: &str) -> Option<f32> {
    if let Ok(v) = raw.parse::<f32>() {
        return Some(v);
    }
    let (num, tail) = raw.split_once('(')?;
    let esd = tail.strip_suffix(')')?;
    if !esd.is_empty() && esd.bytes().all(|b| b.is_ascii_digit()) {
        num.parse::<f32>().ok()
    } else {
        None
    }
}

fn cif_non_null(v: &str) -> bool {
    !v.is_empty() && v != "." && v != "?"
}

fn parse_mmcif(text: &str, cancel: &AtomicBool) -> Result<ParsedRaw, String> {
    enum Mode {
        Top,
        LoopHeaders,
        AtomRows(Box<CifAtomCols>),
        SkipLoop,
    }
    let mut mode = Mode::Top;
    let mut headers: Vec<String> = Vec::new();
    let mut row_buf: Vec<String> = Vec::new();
    let mut line_tokens: Vec<(String, bool)> = Vec::new();
    let mut parsed = ParsedRaw::default();
    let mut pending_tag: Option<String> = None;
    let mut in_semicolon = false;
    let mut semi_buf = String::new();

    let mut cur = RawModelBuilder::default();
    let mut active_model_num: Option<String> = None;
    let mut fallback_serial = 1u32;

    for (line_ix, line) in text.lines().enumerate() {
        if line_ix & 2047 == 0 && cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        line_tokens.clear();
        if in_semicolon {
            if let Some(rest) = line.strip_prefix(';') {
                in_semicolon = false;
                line_tokens.push((std::mem::take(&mut semi_buf), true));
                if !rest.is_empty() {
                    tokenize_cif_line(rest, &mut line_tokens, cancel)?;
                }
            } else if semi_buf.len() < 1024 {
                let rem = 1024 - semi_buf.len();
                let trimmed = line.trim();
                let take = trimmed.floor_char_boundary(rem.min(trimmed.len()));
                if take > 0 {
                    semi_buf.push(' ');
                    semi_buf.push_str(&trimmed[..take]);
                }
                continue;
            } else {
                continue;
            }
        } else if let Some(rest) = line.strip_prefix(';') {
            in_semicolon = true;
            semi_buf.clear();
            let trimmed = rest.trim();
            let take = trimmed.floor_char_boundary(1024.min(trimmed.len()));
            semi_buf.push_str(&trimmed[..take]);
            continue;
        } else {
            tokenize_cif_line(line, &mut line_tokens, cancel)?;
        }

        for (tok_ix, (tok, quoted)) in line_tokens.drain(..).enumerate() {
            if tok_ix & 4095 == 0 && tok_ix > 0 && cancel.load(Ordering::Relaxed) {
                return Err("Structure load cancelled.".into());
            }
            if let Mode::LoopHeaders = mode {
                if !quoted && tok.starts_with('_') {
                    headers.push(tok);
                    continue;
                }
                if let Some(cols) = CifAtomCols::from_headers(&headers) {
                    row_buf.clear();
                    mode = Mode::AtomRows(Box::new(cols));
                } else {
                    mode = Mode::SkipLoop;
                }
                headers.clear();
            }
            if is_cif_keyword(&tok, quoted) {
                row_buf.clear();
                pending_tag = None;
                if tok.eq_ignore_ascii_case("loop_") {
                    headers.clear();
                    mode = Mode::LoopHeaders;
                } else {
                    if tok.eq_ignore_ascii_case("_entry.id")
                        || tok.eq_ignore_ascii_case("_struct.title")
                    {
                        pending_tag = Some(tok.to_ascii_lowercase());
                    }
                    mode = Mode::Top;
                }
                continue;
            }
            match &mut mode {
                Mode::Top => {
                    if let Some(tag) = pending_tag.take()
                        && cif_non_null(&tok)
                    {
                        let clean = sanitize_single_line(&tok, MAX_TITLE_CHARS);
                        if tag == "_entry.id" && parsed.header.is_none() {
                            parsed.header = Some(clean);
                        } else if tag == "_struct.title" && parsed.title.is_none() {
                            parsed.title = Some(clean);
                        }
                    }
                }
                Mode::AtomRows(cols) => {
                    row_buf.push(tok);
                    if row_buf.len() < cols.width {
                        continue;
                    }
                    let mnum = cols.val(&row_buf, CIF_MDL);
                    if cif_non_null(mnum) {
                        if active_model_num.as_deref().is_some_and(|p| p != mnum) {
                            parsed.push_model(&mut cur);
                        }
                        if active_model_num.as_deref() != Some(mnum) {
                            active_model_num = Some(mnum.to_owned());
                        }
                    }
                    if parsed.at_capacity() {
                        cur.total_atoms = cur.total_atoms.saturating_add(1);
                        row_buf.clear();
                        continue;
                    }
                    let alt = cols.val(&row_buf, CIF_ALT);
                    if cif_non_null(alt) && alt != "A" && alt != "1" {
                        row_buf.clear();
                        continue;
                    }
                    let (Some(x), Some(y), Some(z)) = (
                        parse_cif_f32(cols.val(&row_buf, CIF_X)),
                        parse_cif_f32(cols.val(&row_buf, CIF_Y)),
                        parse_cif_f32(cols.val(&row_buf, CIF_Z)),
                    ) else {
                        row_buf.clear();
                        continue;
                    };
                    if !valid_coord(x) || !valid_coord(y) || !valid_coord(z) {
                        row_buf.clear();
                        continue;
                    }
                    let preferred = |primary, fallback| {
                        let value = cols.val(&row_buf, primary);
                        if cif_non_null(value) {
                            value
                        } else {
                            cols.val(&row_buf, fallback)
                        }
                    };
                    let is_het = cols.val(&row_buf, CIF_GRP).eq_ignore_ascii_case("HETATM");
                    let atom_id = preferred(CIF_LATOM, CIF_AATOM).to_ascii_uppercase();
                    let comp = preferred(CIF_LCOMP, CIF_ACOMP);
                    let chain = parsed.chain_id(preferred(CIF_AASYM, CIF_LASYM));
                    let seq = cols
                        .val(&row_buf, CIF_ASEQ)
                        .parse::<i32>()
                        .or_else(|_| cols.val(&row_buf, CIF_LSEQ).parse::<i32>())
                        .unwrap_or(0);
                    let sym = cols.val(&row_buf, CIF_SYM);
                    let element = infer_pdb_element(
                        if cif_non_null(sym) { sym } else { "" },
                        &atom_id,
                        comp,
                        is_het,
                    );
                    let serial = cols
                        .val(&row_buf, CIF_ID)
                        .parse::<u32>()
                        .unwrap_or(fallback_serial);
                    fallback_serial = fallback_serial.saturating_add(1);
                    let is_ca = !is_het && atom_id == "CA" && element != *b"Ca";
                    let is_p = !is_het && atom_id == "P";
                    cur.push(
                        AtomInput {
                            serial,
                            pos: [x, y, z],
                            b_factor: parse_cif_f32(cols.val(&row_buf, CIF_B_FACTOR))
                                .filter(|v| v.is_finite()),
                            element,
                            chain,
                            res_seq: seq,
                            res_key: res_key_bytes(comp),
                            is_backbone: is_ca || is_p,
                            is_phosphorus: is_p,
                        },
                        parsed.models.is_empty(),
                    );
                    row_buf.clear();
                }
                Mode::SkipLoop | Mode::LoopHeaders => {}
            }
        }
    }
    parsed.push_model(&mut cur);
    Ok(parsed)
}

pub(crate) fn parse_structure_text(
    text: &str,
    file_name: &str,
    ext: &str,
    source_path: Option<PathBuf>,
    source: StructureSource,
    cancel: &AtomicBool,
) -> Result<ParsedMolecule, String> {
    let format_label = format_for_ext(ext).ok_or_else(|| {
        format!("Unsupported format for {file_name}. Choose a .pdb, .cif, .mmcif, or .xyz file.")
    })?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let parsed = match ext {
        "pdb" => parse_pdb(text, cancel)?,
        "xyz" => parse_xyz(text, cancel)?,
        "cif" | "mmcif" => parse_mmcif(text, cancel)?,
        _ => return Err("Unsupported structure format.".into()),
    };
    if parsed.models.is_empty() || parsed.models[0].atoms.is_empty() {
        return Err(format!(
            "Could not parse any valid atomic coordinates from {file_name}."
        ));
    }
    finalize_molecule(parsed, file_name, format_label, source_path, source, cancel)
}

fn backbone_points<'a>(
    model: &'a RawModelBuilder,
    points: &'a [[f32; 3]],
) -> impl Iterator<Item = RawAtom> + 'a {
    model
        .atoms
        .iter()
        .zip(points)
        .filter_map(|(&atom, &pos)| atom.is_backbone.then_some(RawAtom { pos, ..atom }))
}

fn backbone_rmsd(reference: &[RawAtom], mut current: impl Iterator<Item = RawAtom>) -> Option<f32> {
    if reference.is_empty() {
        return None;
    }
    let mut sq = 0.0;
    for a in reference {
        let b = current.next()?;
        if a.chain != b.chain || a.residue != b.residue || a.is_phosphorus != b.is_phosphorus {
            return None;
        }
        sq += f64::from(dist_sq(a.pos, b.pos));
    }
    let rmsd = (sq / reference.len() as f64).sqrt() as f32;
    (current.next().is_none() && rmsd.is_finite()).then_some(rmsd)
}

fn finalize_molecule(
    parsed: ParsedRaw,
    file_name: &str,
    format_label: &'static str,
    source_path: Option<PathBuf>,
    source: StructureSource,
    cancel: &AtomicBool,
) -> Result<ParsedMolecule, String> {
    let first = &parsed.models[0];
    let chain_count = first.chains.len().max(1);
    let residue_count = first.residues.len();
    let formula = if first.total_atoms <= 500 {
        format_hill_formula(&first.element_counts)
    } else {
        None
    };

    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for a in &first.atoms {
        for k in 0..3 {
            min_p[k] = min_p[k].min(a.pos[k]);
            max_p[k] = max_p[k].max(a.pos[k]);
        }
    }
    let span_angstrom = std::array::from_fn(|i| (max_p[i] - min_p[i]).max(0.0));

    let mut centered_coords: Vec<Vec<[f32; 3]>> = Vec::with_capacity(parsed.models.len());
    let mut rgs: Vec<f32> = Vec::with_capacity(parsed.models.len());
    let mut max_radius: f32 = 0.5;
    for m in &parsed.models {
        if cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        let n = m.atoms.len().max(1) as f64;
        let mut sum = [0.0f64; 3];
        for atom in &m.atoms {
            for (total, coordinate) in sum.iter_mut().zip(atom.pos) {
                *total += f64::from(coordinate);
            }
        }
        let center = sum.map(|v| (v / n) as f32);
        let mut pts = Vec::with_capacity(m.atoms.len());
        let mut sum_sq = 0.0f64;
        for a in &m.atoms {
            let p: [f32; 3] = std::array::from_fn(|i| a.pos[i] - center[i]);
            let d2 = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
            max_radius = max_radius.max(d2.sqrt());
            sum_sq += f64::from(d2);
            pts.push(p);
        }
        rgs.push((sum_sq / n).sqrt() as f32);
        centered_coords.push(pts);
    }

    let ref_bb: Vec<_> = backbone_points(first, &centered_coords[0]).collect();
    let ref_truncated = first.truncated_atoms;
    let inv_scale = 1.0 / max_radius.max(0.5);
    let mut models = Vec::with_capacity(parsed.models.len());
    for (mi, (raw, pts)) in parsed.models.into_iter().zip(centered_coords).enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err("Structure load cancelled.".into());
        }
        let rmsd = if mi == 0 {
            (!ref_bb.is_empty()).then_some(0.0)
        } else if ref_truncated || raw.truncated_atoms {
            None
        } else {
            backbone_rmsd(&ref_bb, backbone_points(&raw, &pts))
        };
        let bonds = compute_bonds(&raw.atoms, &parsed.conect, raw.backbone_only, cancel)?;
        let backbone_links = compute_backbone_links(&raw.atoms);
        let mut b_factors = raw.atoms.iter().filter_map(|a| a.b_factor);
        let b_factor_range = b_factors
            .next()
            .map(|first| b_factors.fold((first, first), |(lo, hi), b| (lo.min(b), hi.max(b))));
        let atoms: Vec<Atom> = raw
            .atoms
            .into_iter()
            .zip(pts)
            .map(|(a, p)| Atom {
                pos: p.map(|v| v * inv_scale),
                element: a.element,
                chain: a.chain,
                is_backbone: a.is_backbone,
                mobility_t: match (a.b_factor, b_factor_range) {
                    (Some(b), Some((lo, hi))) if hi - lo > 1e-3 => {
                        // Widen before subtracting so even opposite finite extremes normalize.
                        let span = f64::from(hi) - f64::from(lo);
                        ((f64::from(b) - f64::from(lo)) / span) as f32
                    }
                    _ => 0.5,
                },
            })
            .collect();
        models.push(MoleculeModel {
            atoms,
            bonds,
            backbone_links,
            total_atoms_in_file: raw.total_atoms,
            backbone_only: raw.backbone_only,
            truncated_atoms: raw.truncated_atoms,
            rg_angstrom: rgs[mi],
            rmsd_vs_first: rmsd,
            b_factor_range,
        });
    }

    let mut chain_labels = vec![String::new(); parsed.chain_indices.len()];
    for (label, index) in parsed.chain_indices {
        chain_labels[index as usize] = label;
    }
    Ok(ParsedMolecule {
        file_name: sanitize_single_line(file_name, 120),
        source_path,
        source,
        format_label,
        header: parsed.header,
        title: parsed.title,
        models,
        total_models_seen: parsed.total_models_seen,
        models_truncated: parsed.models_truncated,
        chain_count,
        chain_labels,
        residue_count,
        formula,
        span_angstrom,
        bounding_radius_angstrom: max_radius,
    })
}

const CAFFEINE_XYZ: &str = "\
24
Caffeine (1,3,7-trimethylxanthine) — built-in offline sample
N  -1.318   0.871   0.000
C  -1.462  -0.517   0.000
O  -2.596  -1.002   0.000
N  -0.339  -1.309   0.000
C   0.888  -0.692   0.000
C   1.023   0.688   0.000
C  -0.088   1.563   0.000
O  -0.044   2.790   0.000
N   2.357   1.005   0.000
C   2.999  -0.158   0.000
N   2.138  -1.219   0.000
C  -2.529   1.693   0.000
H  -3.402   1.045   0.000
H  -2.541   2.317   0.893
H  -2.541   2.317  -0.893
C  -0.464  -2.765   0.000
H  -1.524  -3.005   0.000
H  -0.005  -3.186   0.893
H  -0.005  -3.186  -0.893
C   2.999   2.318   0.000
H   4.080   2.201   0.000
H   2.707   2.865   0.893
H   2.707   2.865  -0.893
H   4.078  -0.240   0.000
";

pub(crate) fn build_caffeine_sample() -> ParsedMolecule {
    let cancel = AtomicBool::new(false);
    parse_structure_text(
        CAFFEINE_XYZ,
        "caffeine.xyz",
        "xyz",
        None,
        StructureSource::BuiltInSample,
        &cancel,
    )
    .expect("built-in caffeine XYZ is valid")
}

fn build_break_ui_preview(mode: BreakUiMode) -> ParsedMolecule {
    if mode == BreakUiMode::One {
        let mut mol = build_caffeine_sample();
        mol.source = StructureSource::BreakUiPreview;
        return mol;
    }
    let mut pdb = String::from(
        "HEADER    SYNTHETIC HELIX PREVIEW                         0000\n\
         TITLE     BREAKUI DETERMINISTIC TWO-CONFORMATION ALPHA-HELIX PREVIEW\n",
    );
    let residues = if mode == BreakUiMode::Huge { 48 } else { 24 };
    for m in 1..=2 {
        pdb.push_str(&format!("MODEL     {m:>4}\n"));
        let phase = if m == 1 { 0.0f32 } else { 0.45f32 };
        for i in 0..residues {
            let t = i as f32;
            let ang = t * 1.7453 + phase;
            let bend = if m == 1 {
                0.0
            } else {
                (t / residues as f32) * 2.2
            };
            let x = ang.cos() * 2.3 + bend;
            let y = t * 1.5;
            let z = ang.sin() * 2.3;
            let chain = if i < residues / 2 { 'A' } else { 'B' };
            pdb.push_str(&format!(
                "ATOM  {:>5}  CA  ALA {chain}{:>4}    {:>8.3}{:>8.3}{:>8.3}  1.00 20.00           C\n",
                i + 1,
                i + 1,
                x,
                y,
                z
            ));
        }
        pdb.push_str("ENDMDL\n");
    }
    let cancel = AtomicBool::new(false);
    let name = if mode == BreakUiMode::WorstCase {
        "synthetic_alpha_helix_conformation_ensemble_worst_case_long_filename_01.pdb"
    } else {
        "preview-helix.pdb"
    };
    parse_structure_text(
        &pdb,
        name,
        "pdb",
        None,
        StructureSource::BreakUiPreview,
        &cancel,
    )
    .expect("built-in preview PDB is valid")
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

fn mix_rgb(fg: u32, bg: u32, amount: f32) -> u32 {
    let f = amount.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = ((fg >> shift) & 0xFF) as f32;
        let b = ((bg >> shift) & 0xFF) as f32;
        (a * (1.0 - f) + b * f).clamp(0.0, 255.0) as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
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

fn paint_sphere_quads(window: &mut Window, geom: (f32, f32, f32), shade: (u32, u32, f32, bool)) {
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
                        BackboneColorMode::Mobility => mobility_rgb(link_mobility(a, b), is_dark),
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
                        let radius = (style.vdw * r_mult * ang_to_px * p.persp).clamp(r_min, r_max);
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
            prompt: Some("Select a local molecular structure (.pdb, .cif, .mmcif, .xyz)".into()),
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
                match parsed.unwrap_or_else(|| Err("Structure load interrupted. Try again.".into()))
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

        let header_btns = row_wrap()
            .child(v_primary(
                "bio-viewer-browse-btn",
                "Browse Structure (.pdb / .cif / .xyz)…",
                actions_disabled,
                Self::browse_bio_structure,
                cx,
            ))
            .child(v_btn(
                "bio-viewer-sample-caffeine-btn",
                "Load Built-In Sample (Caffeine)",
                Btn::Ghost,
                actions_disabled,
                Self::load_bio_sample_caffeine,
                cx,
            ))
            .when(can_clear, |bar| {
                bar.child(v_btn(
                    "bio-viewer-clear-btn",
                    "Clear",
                    Btn::Ghost,
                    s.locked,
                    Self::clear_bio_structure,
                    cx,
                ))
            });

        let header = wrap_bar()
            .justify_between()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(180.))
                    .gap_0p5()
                    .child(section_heading_sm("3D Molecule Structure Viewer"))
                    .child(quiet_value(
                        "Pure-Rust GPUI canvas · offline parser (.pdb / .cif / .xyz, max 16 MiB) · \
                         zero outbound traffic",
                        cx,
                    )),
            )
            .child(header_btns);

        let mut card = card_box("bio-3d-viewer-card", cx).child(header);
        if let Some(err) = &v.error {
            card = card.child(banner(
                NoticeTone::ErrorRed,
                "Could not load molecular structure",
                err.clone(),
                cx,
            ));
        }

        if let Some(mol) = &v.molecule {
            let model_count = mol.models.len();
            let model_ix = v.model_index.min(model_count.saturating_sub(1));
            let model = &mol.models[model_ix];
            let style = v.style;
            let bb_color = v.backbone_color;
            let is_dark = cx.theme().is_dark();

            let style_strip = choice_set(
                "bio-viewer-style",
                RenderStyle::ITEMS,
                style,
                |this, next, cx| {
                    this.local.bio_viewer.style = next;
                    cx.notify();
                },
                cx,
            );
            let bb_strip = choice_set(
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
                    v_ghost(id, label, update, cx)
                };
            let reset = BioViewerState::reset_camera;
            let zoom_controls = h_flex()
                .gap_1()
                .items_center()
                .child(camera("bio-viewer-zoom-out", "−", |v| v.zoom_by(0.8)))
                .child(camera("bio-viewer-zoom-in", "+", |v| v.zoom_by(1.25)))
                .child(camera("bio-viewer-reset-view", "Reset View", reset));

            let controls = wrap_bar()
                .justify_between()
                .child(
                    row_wrap()
                        .child(style_strip)
                        .when(style == RenderStyle::Backbone, |r| r.child(bb_strip))
                        .when(model_count > 1, |r| {
                            let plus = pick(mol.models_truncated, "+", "");
                            let lbl = format!("Model {}/{model_count}{plus}", model_ix + 1);
                            let step = |id: &'static str, label: &'static str, delta, disabled| {
                                let cb = cx
                                    .listener(move |this, _, _, cx| this.step_bio_model(delta, cx));
                                btn(id, label, Btn::Ghost, disabled, cb)
                            };
                            r.child(step("bio-viewer-model-prev", "Prev", -1, model_ix == 0))
                                .child(quiet_value(lbl, cx))
                                .child(step(
                                    "bio-viewer-model-next",
                                    "Next",
                                    1,
                                    model_ix + 1 >= model_count,
                                ))
                                .child(v_btn(
                                    "bio-viewer-play-btn",
                                    pick(v.playing, "Pause", "Play"),
                                    if v.playing { Btn::Primary } else { Btn::Ghost },
                                    actions_disabled,
                                    Self::toggle_bio_playback,
                                    cx,
                                ))
                        }),
                )
                .child(
                    row_wrap()
                        .child(status_pill(src_lbl, src_tone, cx))
                        .children(
                            [
                                (model.backbone_only, "Cα/P Backbone Fallback"),
                                (model.truncated_atoms, "Capped at 12,000 atoms"),
                            ]
                            .into_iter()
                            .filter(|(show, _)| *show)
                            .map(|(_, label)| status_pill(label, NoticeTone::SecurityOrange, cx)),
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

            let count = |n: usize| format_thousands(n as u64);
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
                human_plural(links, "backbone link", "backbone links")
            } else {
                human_plural(model.bonds.len(), "bond", "bonds")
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
            card = card.child(metrics_rows(tiles, cx));

            let mut meta_lines = vec![format!("File: {} ({})", mol.file_name, mol.format_label)];
            if mol.format_label != "XYZ" {
                let labels = &mol.chain_labels[..mol.chain_count.min(8)];
                let more = pick(mol.chain_count > labels.len(), " …", "");
                meta_lines.push(format!("Chains: {}{more}", labels.join(", ")));
            }
            let path = mol
                .source_path
                .as_ref()
                .map(|p| middle_truncate(&p.display().to_string(), 96));
            for (label, value) in [
                ("Header", &mol.header),
                ("Title", &mol.title),
                ("Path", &path),
            ] {
                if let Some(text) = value {
                    meta_lines.push(format!("{label}: {text}"));
                }
            }
            card = card.child(selectable_mono(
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
                v_flex()
                    .id("bio-3d-viewport-empty")
                    .w_full()
                    .h(px(150.))
                    .px_4()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(quiet_value(empty_msg, cx)),
            );
        }

        card
    }
}

#[cfg(test)]
mod tests {
    use super::{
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
