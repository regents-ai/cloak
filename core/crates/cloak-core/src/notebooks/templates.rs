//! Curated reactive marimo notebook templates for Cloak (`Work -> Bio` & `Notebooks`):
//! 100% pure Python stdlib + native `marimo` UI + inline SVG visualizations so every template
//! renders a rich interactive workbench immediately offline with zero extra pip installs.
//! Strict scientific safety boundary: literature/evidence synthesis, BioDAO portfolio analysis,
//! benign conformational ensemble exploration, and local model benchmarking ONLY.

use serde::{Deserialize, Serialize};

use super::{NotebookCell, NotebookCellType, NotebookConsumerOrigin};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookTemplateKind {
    BioEmu2Mlx,
    BioDaoPortfolio,
    BioAiEvidence,
    LocalBioModels,
}

impl NotebookTemplateKind {
    const ALL: [Self; 4] = [Self::BioEmu2Mlx, Self::BioDaoPortfolio, Self::BioAiEvidence, Self::LocalBioModels];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bioemu2" | "bioemu2-mlx" | "bioemu2mlx" | "bioemu2_mlx" => Some(Self::BioEmu2Mlx),
            "biodao" | "biodao-portfolio" | "biodaoportfolio" | "biodao_portfolio" => Some(Self::BioDaoPortfolio),
            "bio-ai-evidence" | "bioaievidence" | "bio_ai_evidence" | "evidence" => Some(Self::BioAiEvidence),
            "local-bio-models" | "localbiomodels" | "local_bio_models" | "models" => Some(Self::LocalBioModels),
            _ => None,
        }
    }

    const fn meta(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::BioEmu2Mlx => (
                "bioemu2-mlx", "BioEmu2-MLX · Conformational Studio",
                "Interactive Boltzmann free-energy landscape, RMSD trajectory, Cα contact map & local PDB parser for BioEmu2-MLX.",
            ),
            Self::BioDaoPortfolio => (
                "biodao-portfolio", "Bio Protocol BioDAOs · Research Portfolio",
                "Filterable VitaDAO, AthenaDAO, CerebrumDAO, CryoDAO, HairDAO & OpenLabs research explorer with live BibTeX.",
            ),
            Self::BioAiEvidence => (
                "bio-ai-evidence", "Bio × AI · Evidence & Meta-Analysis",
                "Interactive PRISMA study filter, pure-Python inverse-variance forest plot, I² heterogeneity & citation export.",
            ),
            Self::LocalBioModels => (
                "local-bio-models", "Local Apple Silicon Bio Models",
                "Compare BioEmu2-MLX, ESMC-300M, ESM-2 650M, BioMistral 7B & MedGemma 4B fit across Apple Silicon RAM tiers.",
            ),
        }
    }

    pub const fn id(self) -> &'static str { self.meta().0 }
    pub const fn default_title(self) -> &'static str { self.meta().1 }
    pub const fn subtitle(self) -> &'static str { self.meta().2 }
    pub fn dependencies(self) -> Vec<String> {
        if self == Self::BioEmu2Mlx { vec!["mlx".into()] } else { vec![] }
    }
    pub const fn origin(self) -> NotebookConsumerOrigin { NotebookConsumerOrigin::Bio }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookTemplateInfo {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub dependencies: Vec<String>,
}

pub fn notebook_template_catalog() -> Vec<NotebookTemplateInfo> {
    NotebookTemplateKind::ALL.into_iter().map(|k| NotebookTemplateInfo {
        id: k.id().into(), title: k.default_title().into(), subtitle: k.subtitle().into(), dependencies: k.dependencies(),
    }).collect()
}

pub fn build_template_cells(kind: NotebookTemplateKind) -> Vec<NotebookCell> {
    match kind {
        NotebookTemplateKind::BioEmu2Mlx => bioemu2_cells(),
        NotebookTemplateKind::BioDaoPortfolio => biodao_portfolio_cells(),
        NotebookTemplateKind::BioAiEvidence => bio_ai_evidence_cells(),
        NotebookTemplateKind::LocalBioModels => local_bio_models_cells(),
    }
}

fn py_cell(id: &str, name: &str, params: &[&str], hide_code: bool, code: &str) -> NotebookCell {
    NotebookCell {
        cell_id: id.into(), name: name.into(), cell_type: NotebookCellType::Python,
        code: code.trim().into(), params: params.iter().map(|s| (*s).into()).collect(), hide_code,
    }
}
fn hidden_py(id: &str, name: &str, params: &[&str], code: &str) -> NotebookCell { py_cell(id, name, params, true, code) }
fn visible_py(id: &str, name: &str, params: &[&str], code: &str) -> NotebookCell { py_cell(id, name, params, false, code) }

fn bioemu2_cells() -> Vec<NotebookCell> {
    vec![
        hidden_py(
            "cell-1",
            "bioemu2_header",
            &["mo"],
            r####"
import importlib.util as _ilu, platform as _plat
_is_arm = _plat.system() == "Darwin" and _plat.machine() == "arm64"
_has_mlx = _ilu.find_spec("mlx") is not None
_has_bioemu = _ilu.find_spec("bioemu") is not None
_stats = mo.hstack([
    mo.stat(value="9.9–14.5×", label="MLX vs PyTorch-MPS", caption="Reported @biosdiscovery speedup"),
    mo.stat(value="12.7 s", label="Ubiquitin (20 structs)", caption="Apple Silicon unified memory"),
    mo.stat(value="64 min", label="Adenylate Kinase 50 µs", caption="Emulated MD trajectory"),
    mo.stat(value="Ready" if (_has_mlx and _has_bioemu) else ("Apple Silicon" if _is_arm else _plat.machine()), label="Local MLX Runtime", caption=f"MLX: {'yes' if _has_mlx else 'setup'} · bioemu: {'yes' if _has_bioemu else 'setup'}"),
], widths="equal", gap=0.75)
mo.vstack([
    mo.md("# BioEmu2-MLX · Local Conformational Sampling & MD\nExplore equilibrium protein shapes (`bios-labs/BioEmu2-MLX`, MIT · ~2 GB weights) on Apple Silicon. Supply a local alignment (`.a3m`/`.fasta`) or local `.pdb` via **Inspector → Access** so unpublished sequences never leave your Mac. Network starts **Off**."),
    _stats,
], gap=0.75)
return
"####,
        ),
        hidden_py(
            "cell-2",
            "bioemu2_controls",
            &["mo"],
            r####"
system_dd = mo.ui.dropdown(
    options=["Ubiquitin (1UBQ · 76 aa)", "Adenylate Kinase (4AKE↔1AKE · 214 aa)", "BPTI (5PTI · 58 aa)"],
    value="Adenylate Kinase (4AKE↔1AKE · 214 aa)",
    label="Protein system",
)
temp_k = mo.ui.slider(270, 370, step=5, value=300, label="Temperature (K)")
cutoff_a = mo.ui.slider(0.5, 4.0, step=0.1, value=1.8, label="RMSD cluster cutoff (Å)")
frame_idx = mo.ui.slider(0, 29, step=1, value=14, label="Trajectory frame")
local_pdb_path = mo.ui.text(label="Optional local .pdb / .a3m path (read-only grant)", placeholder="/path/to/samples.pdb or local_msa.a3m")
num_samples = mo.ui.slider(5, 100, step=5, value=20, label="BioEmu2 sample count")
mo.vstack([
    mo.hstack([system_dd, temp_k, cutoff_a], widths="equal", gap=0.75),
    mo.hstack([frame_idx, num_samples, local_pdb_path], widths="equal", gap=0.75),
], gap=0.5)
return (cutoff_a, frame_idx, local_pdb_path, num_samples, system_dd, temp_k)
"####,
        ),
        hidden_py(
            "cell-3",
            "bioemu2_dashboard",
            &[
                "mo",
                "system_dd",
                "temp_k",
                "cutoff_a",
                "frame_idx",
                "local_pdb_path",
                "num_samples",
            ],
            r####"
import html as _html, math as _math, pathlib as _pathlib, shlex as _shlex

def _parse_local_pdb(path_str):
    _p = _pathlib.Path(path_str.strip()).expanduser()
    if not path_str.strip() or not _p.is_file() or _p.suffix.lower() != ".pdb":
        return None
    _frames, _cur = [], []
    for _ln in _p.read_text(errors="ignore").splitlines():
        if _ln.startswith("ENDMDL"):
            if len(_cur) >= 4:
                _frames.append(_cur)
            _cur = []
        elif _ln.startswith("ATOM") and len(_ln) >= 54 and _ln[12:16].strip() == "CA":
            try:
                _cur.append((float(_ln[30:38]), float(_ln[38:46]), float(_ln[46:54])))
            except ValueError:
                pass
    if len(_cur) >= 4:
        _frames.append(_cur)
    if not _frames:
        return None
    _ref = _frames[0]
    def _center(_pts):
        _n = len(_pts)
        _cx = sum(p[0] for p in _pts) / _n
        _cy = sum(p[1] for p in _pts) / _n
        _cz = sum(p[2] for p in _pts) / _n
        return [(p[0] - _cx, p[1] - _cy, p[2] - _cz) for p in _pts]
    _rc = _center(_ref)
    _rmsds, _rgs = [], []
    _capped = _frames[:60]
    for _f in _capped:
        _fc = _center(_f)
        _m = min(len(_rc), len(_fc))
        _rmsds.append(_math.sqrt(sum((_fc[i][0]-_rc[i][0])**2 + (_fc[i][1]-_rc[i][1])**2 + (_fc[i][2]-_rc[i][2])**2 for i in range(_m)) / _m))
        _rgs.append(_math.sqrt(sum(p[0]**2 + p[1]**2 + p[2]**2 for p in _fc) / len(_fc)))
    return (_p.name, _rmsds, _rgs, len(_ref), _capped)

_loaded = _parse_local_pdb(local_pdb_path.value)
_sys = system_dd.value
_n_frames = 30
_loaded_frames = None
if _loaded:
    _source_label, _rmsds, _rgs, _n_res, _loaded_frames = _loaded
    _n_frames = len(_rmsds)
else:
    _source_label = f"Built-in benchmark trace · {_sys}"
    if "Ubiquitin" in _sys:
        _n_res = 76
        _rmsds = [round(0.45 + 0.85 * _math.sin(i / 4.2) ** 2 + 0.22 * (i / 29), 2) for i in range(_n_frames)]
        _rgs = [round(11.6 + 0.45 * _math.sin(i / 5.0), 2) for i in range(_n_frames)]
    elif "BPTI" in _sys:
        _n_res = 58
        _rmsds = [round(0.35 + 0.65 * abs(_math.sin(i / 3.5)) + 0.15 * _math.cos(i / 2.2), 2) for i in range(_n_frames)]
        _rgs = [round(10.8 + 0.35 * _math.cos(i / 4.0), 2) for i in range(_n_frames)]
    else:
        _n_res = 214
        _rmsds = [round(0.8 + 4.4 * _math.sin(_math.pi * i / 29.0) ** 1.4 + 0.35 * _math.cos(i * 1.1), 2) for i in range(_n_frames)]
        _rgs = [round(16.4 + 3.4 * _math.sin(_math.pi * i / 29.0) ** 1.3, 2) for i in range(_n_frames)]

_cur_i = min(frame_idx.value, max(0, len(_rmsds) - 1))
_cur_rmsd, _cur_rg = _rmsds[_cur_i], _rgs[_cur_i]
_rt = 0.001987 * temp_k.value
_dg_basins = [("Closed / Native", 0.0), ("Intermediate", 0.72), ("Open / LID-Extended", 1.35 if "Adenylate" in _sys else 2.1)]
_weights = [_math.exp(-g / _rt) for _, g in _dg_basins]
_z = sum(_weights)
_occ = [(name, round(100.0 * w / _z, 1), g) for (name, g), w in zip(_dg_basins, _weights)]

# SVG 1: RMSD trajectory with cutoff line and active frame marker
_w, _h, _pad = 540, 175, 28
_max_y = max(max(_rmsds, default=2.0) * 1.15, cutoff_a.value * 1.15, 1.5)
def _xy(_i, _v):
    _x = _pad + (_w - 2 * _pad) * (_i / max(1, len(_rmsds) - 1))
    _y = _h - _pad - (_h - 2 * _pad) * (_v / _max_y)
    return (round(_x, 1), round(_y, 1))
_pts = " ".join(f"{x},{y}" for x, y in (_xy(i, v) for i, v in enumerate(_rmsds)))
_area = f"{_pad},{_h-_pad} {_pts} {_w-_pad},{_h-_pad}"
_cx, _cy = _xy(_cur_i, _cur_rmsd)
_cut_y = round(_h - _pad - (_h - 2 * _pad) * (cutoff_a.value / _max_y), 1)
_safe_source_label = _html.escape(_source_label)
_traj_svg = f"""<svg viewBox="0 0 {_w} {_h}" style="width:100%;max-width:640px;height:auto;font-family:-apple-system,sans-serif">
  <rect width="{_w}" height="{_h}" rx="10" fill="#18191d" stroke="#2c2e36"/>
  <line x1="{_pad}" y1="{_cut_y}" x2="{_w-_pad}" y2="{_cut_y}" stroke="#ff9f0a" stroke-dasharray="4 4" stroke-width="1.2"/>
  <text x="{_w-_pad-4}" y="{max(14, _cut_y-4)}" text-anchor="end" fill="#ff9f0a" font-size="10">Cluster cutoff {cutoff_a.value:.1f} Å</text>
  <polygon points="{_area}" fill="rgba(10,132,255,0.16)"/>
  <polyline points="{_pts}" fill="none" stroke="#0a84ff" stroke-width="2.2"/>
  <line x1="{_cx}" y1="14" x2="{_cx}" y2="{_h-_pad}" stroke="rgba(255,255,255,0.22)" stroke-width="1"/>
  <circle cx="{_cx}" cy="{_cy}" r="5" fill="#30d158" stroke="#18191d" stroke-width="1.5"/>
  <text x="{_pad}" y="17" fill="#e5e7eb" font-size="11" font-weight="600">Center-of-Mass Cα-RMSD · {_safe_source_label}</text>
  <text x="{_w-_pad}" y="17" text-anchor="end" fill="#30d158" font-size="11" font-weight="600">Frame {_cur_i+1}/{len(_rmsds)} · {_cur_rmsd:.2f} Å · Rg {_cur_rg:.1f} Å</text>
</svg>"""

# SVG 2: Contact Map heatmap (20x20 coarse-grained Cα contacts from loaded PDB frame or schematic preset)
_cells_svg = []
_grid = 20
if _loaded_frames is not None:
    _active_ca = _loaded_frames[_cur_i]
    _m_ca = len(_active_ca)
    _sample = [_active_ca[min(_m_ca - 1, int(_k * _m_ca / _grid))] for _k in range(_grid)]
    for _r in range(_grid):
        for _c in range(_grid):
            _dx = _sample[_r][0] - _sample[_c][0]
            _dy = _sample[_r][1] - _sample[_c][1]
            _dz = _sample[_r][2] - _sample[_c][2]
            _dist = _math.sqrt(_dx * _dx + _dy * _dy + _dz * _dz)
            _alpha = 0.90 if _dist <= 5.5 else (0.58 if _dist <= 8.0 else (0.24 if _dist <= 11.0 else 0.06))
            _cells_svg.append(f'<rect x="{12 + _c*11}" y="{22 + _r*11}" width="9.5" height="9.5" rx="1.5" fill="rgba(10,132,255,{_alpha:.2f})"/>')
    _contact_title = f"Loaded Cα Contact Map (Frame {_cur_i+1} · ≤ 8 Å)"
else:
    _openness = min(1.0, max(0.0, (_cur_rmsd - 0.8) / 4.2))
    for _r in range(_grid):
        for _c in range(_grid):
            _d = abs(_r - _c)
            if "Ubiquitin" in _sys:
                _alpha = 0.88 if _d <= 1 else (0.58 if abs(_r + _c - 18) <= 1 and _r <= 12 and _c <= 12 else (0.45 if abs(_r - _c) == 9 and _r >= 10 else 0.06))
            elif "BPTI" in _sys:
                _alpha = 0.88 if _d <= 1 else (0.62 if (_r, _c) in ((1, 17), (17, 1), (4, 12), (12, 4), (9, 16), (16, 9)) else (0.46 if abs(_r + _c - 15) <= 1 and 4 <= _r <= 11 else 0.06))
            else:
                _lid = (3 <= _r <= 7 and 12 <= _c <= 16) or (3 <= _c <= 7 and 12 <= _r <= 16)
                _alpha = 0.88 if _d <= 1 else (0.52 if _d == 2 else (max(0.08, 0.72 - 0.58 * _openness) if _lid else 0.06))
            _cells_svg.append(f'<rect x="{12 + _c*11}" y="{22 + _r*11}" width="9.5" height="9.5" rx="1.5" fill="rgba(10,132,255,{_alpha:.2f})"/>')
    _contact_title = f"Schematic Cα Contact Map ({_n_res} aa · ≤ 8 Å)"
_contact_svg = f"""<svg viewBox="0 0 245 252" style="width:100%;max-width:250px;height:auto;font-family:-apple-system,sans-serif">
  <rect width="245" height="252" rx="10" fill="#18191d" stroke="#2c2e36"/>
  <text x="12" y="15" fill="#e5e7eb" font-size="10.5" font-weight="600">{_html.escape(_contact_title)}</text>
  {''.join(_cells_svg)}
</svg>"""

_occ_table = mo.ui.table(
    [{"Basin": n, "ΔG (kcal/mol)": g, f"Occupancy @ {temp_k.value} K": f"{p:.1f}%"} for n, p, g in _occ],
    selection=None,
)
_in_flag = f"--msa {_shlex.quote(local_pdb_path.value.strip())}" if local_pdb_path.value.strip().endswith((".a3m", ".fasta")) else "--pdb-id 1UBQ"
_cmd = f"bioemu2-mlx sample {_in_flag} --num-samples {num_samples.value} --out ./bioemu2_out"
_below_cutoff = sum(1 for v in _rmsds if v <= cutoff_a.value)

mo.ui.tabs({
    "Trajectory & Energy Basins": mo.vstack([
        mo.Html(_traj_svg),
        mo.md(f"**{_below_cutoff} / {len(_rmsds)}** sampled frames sit within the **{cutoff_a.value:.1f} Å** native cluster at **{temp_k.value} K**."),
        _occ_table,
    ], gap=0.6),
    "Cα Contact Map": mo.hstack([
        mo.Html(_contact_svg),
        mo.md("### Secondary-Structure Topology\n- **Main diagonal (`|i − j| ≤ 2`):** Local α-helix backbone contacts.\n- **Off-diagonal bands:** Domain / β-sheet contacts (schematic until a local `.pdb` is loaded; switches to coarse-grained Cα distances for loaded `.pdb` frames).\n- **Privacy:** Drop a granted `.pdb` path above to compute offline center-of-mass Cα-RMSD (translation-centered, without Kabsch rotational superposition) and radius of gyration."),
    ], gap=1.0),
    "Run BioEmu2-MLX Locally": mo.vstack([
        mo.md(f"Run directly on Apple Silicon (no Linux/CUDA cloud required):\n```bash\ngit clone https://huggingface.co/bios-labs/BioEmu2-MLX\ncd BioEmu2-MLX && python3 -m pip install -e .\n{_cmd}\n```\nThen paste `./bioemu2_out/samples.pdb` into the **local `.pdb` path** field above to plot your real sampled trajectory."),
    ]),
})
return
"####,
        ),
        visible_py(
            "cell-4",
            "custom_ensemble_notes",
            &["mo", "system_dd", "temp_k"],
            r####"
# Editable scratch cell — tweak parameters or ask your coding agent via Cloak Incognito
# (`cloak_notebook_propose_cell_edit`) to add custom RMSD or torsion calculations.
_summary = f"Active system: **{system_dd.value}** at **{temp_k.value} K** (network off · local Apple Silicon)."
mo.md(_summary)
return
"####,
        ),
    ]
}

fn biodao_portfolio_cells() -> Vec<NotebookCell> {
    vec![
        hidden_py(
            "cell-1",
            "biodao_header",
            &["mo"],
            r####"
mo.vstack([
    mo.md("# Bio Protocol BioDAOs · Translational Research Explorer\nInteractive overview of published BioDAO research programs across **VitaDAO**, **AthenaDAO**, **CerebrumDAO**, **CryoDAO**, **HairDAO**, and **OpenLabs**. Runs 100% offline inside Cloak."),
    mo.callout(mo.md("**Rights interpretation: Not computed by Cloak.** Holding a BioDAO or Molecule token does not establish legal patent ownership. Literature & benign research tracking only."), kind="warn"),
], gap=0.6)
return
"####,
        ),
        hidden_py(
            "cell-2",
            "biodao_controls",
            &["mo"],
            r####"
dao_filter = mo.ui.dropdown(
    options=["All BioDAOs", "VitaDAO", "AthenaDAO", "CerebrumDAO", "CryoDAO", "HairDAO", "OpenLabs"],
    value="All BioDAOs",
    label="BioDAO / Platform",
)
stage_filter = mo.ui.dropdown(
    options=["All Stages", "Clinical / Real-World", "Preclinical", "Open Utility / Tooling"],
    value="All Stages",
    label="Research stage",
)
search_box = mo.ui.text(label="Filter by topic or mechanism", placeholder="e.g. autophagy, ovarian, vitrification, RNA…")
mo.hstack([dao_filter, stage_filter, search_box], widths="equal", gap=0.75)
return (dao_filter, search_box, stage_filter)
"####,
        ),
        hidden_py(
            "cell-3",
            "biodao_dashboard",
            &["mo", "dao_filter", "stage_filter", "search_box"],
            r####"
_programs = [
    {"BioDAO": "VitaDAO", "Program": "VitaRNA Longevity Therapeutics", "Focus": "RNA medicines & autophagy modulation in mammalian aging", "Stage": "Preclinical", "Citations": 48, "Evidence": "Documented", "URL": "https://vitadao.com"},
    {"BioDAO": "VitaDAO", "Program": "Rapamycin Human Longevity Biomarkers", "Focus": "Decentralized clinical trial & multi-omic aging clocks", "Stage": "Clinical / Real-World", "Citations": 92, "Evidence": "Documented", "URL": "https://vitadao.com"},
    {"BioDAO": "AthenaDAO", "Program": "AthenaBIO Ovarian Aging Initiative", "Focus": "Reproductive longevity, endocrine health & ovarian reserve", "Stage": "Preclinical", "Citations": 39, "Evidence": "Documented", "URL": "https://bio.xyz"},
    {"BioDAO": "CerebrumDAO", "Program": "Blood-Brain Barrier & Myelin Repair", "Focus": "Early Alzheimer's biomarker panels & neuroprotection", "Stage": "Preclinical", "Citations": 64, "Evidence": "Documented", "URL": "https://bio.xyz"},
    {"BioDAO": "CryoDAO", "Program": "Cryoprotectant Database & Organ Vitrification", "Focus": "Open searchable cryoprotectant biophysics & tissue preservation", "Stage": "Open Utility / Tooling", "Citations": 31, "Evidence": "Documented", "URL": "https://bio.xyz"},
    {"BioDAO": "HairDAO", "Program": "Anagen Follicular Biology & Alopecia Data", "Focus": "Clinical real-world dermatology telemetry & follicle pathways", "Stage": "Clinical / Real-World", "Citations": 27, "Evidence": "Documented", "URL": "https://bio.xyz"},
    {"BioDAO": "OpenLabs", "Program": "Open Science Index & BioAgents Literature", "Focus": "Open scientific software, datasets & reproducible benchmarks", "Stage": "Open Utility / Tooling", "Citations": 115, "Evidence": "Documented", "URL": "https://openlabs.bio.xyz"},
]
_q = search_box.value.strip().lower()
_rows = [
    r for r in _programs
    if (dao_filter.value == "All BioDAOs" or r["BioDAO"] == dao_filter.value)
    and (stage_filter.value == "All Stages" or r["Stage"] == stage_filter.value)
    and (not _q or _q in (r["Program"] + " " + r["Focus"] + " " + r["BioDAO"]).lower())
]
_tot_cites = sum(r["Citations"] for r in _rows)
_counts = {}
for _r in _rows:
    _counts[_r["BioDAO"]] = _counts.get(_r["BioDAO"], 0) + _r["Citations"]
_max_c = max(_counts.values(), default=1)
_bars = []
for _idx, (_k, _v) in enumerate(sorted(_counts.items(), key=lambda kv: -kv[1])):
    _bw = round(290 * (_v / _max_c), 1)
    _y = 26 + _idx * 24
    _bars.append(f'<text x="10" y="{_y+12}" fill="#e5e7eb" font-size="11">{_k}</text><rect x="112" y="{_y+2}" width="{_bw}" height="14" rx="4" fill="#0a84ff"/><text x="{118+_bw}" y="{_y+12}" fill="#9ca3af" font-size="10.5">{_v} citations</text>')
_svg_h = max(62, 34 + len(_bars) * 24)
_bar_svg = f'<svg viewBox="0 0 490 {_svg_h}" style="width:100%;max-width:560px;height:auto;font-family:-apple-system,sans-serif"><rect width="490" height="{_svg_h}" rx="10" fill="#18191d" stroke="#2c2e36"/><text x="10" y="16" fill="#9ca3af" font-size="10.5" font-weight="600">Reference Citations by BioDAO</text>{"".join(_bars)}</svg>'
_bib = "\n\n".join(
    f"@misc{{{r['BioDAO'].lower()}_{i+1},\n  title = {{{r['Program']}}},\n  author = {{{r['BioDAO']}}},\n  note = {{{r['Focus']} ({r['URL']})}}\n}}"
    for i, r in enumerate(_rows)
)
mo.vstack([
    mo.hstack([
        mo.stat(value=str(len(_rows)), label="Matching Programs"),
        mo.stat(value=str(_tot_cites), label="Indexed Citations"),
        mo.stat(value=str(len(_counts)), label="Active BioDAOs"),
    ], widths="equal", gap=0.75),
    mo.Html(_bar_svg),
    mo.ui.table(_rows, selection=None),
    mo.accordion({"Copy BibTeX for filtered programs": mo.md(f"```bibtex\n{_bib or '% No matching programs'}\n```")}),
], gap=0.75)
return
"####,
        ),
    ]
}

fn bio_ai_evidence_cells() -> Vec<NotebookCell> {
    vec![
        hidden_py(
            "cell-1",
            "evidence_header",
            &["mo"],
            r####"
mo.vstack([
    mo.md("# Bio × AI · Literature Evidence & Meta-Analysis Workbench\nPure-Python inverse-variance random-effects synthesizer and forest plot for clinical trials, cohorts, and published literature. **Correctness: Not Evaluated by Cloak.**"),
], gap=0.5)
return
"####,
        ),
        hidden_py(
            "cell-2",
            "evidence_controls",
            &["mo"],
            r####"
design_dd = mo.ui.dropdown(
    options=["All Designs", "RCT", "Cohort", "Meta-Analysis"],
    value="All Designs",
    label="Study design",
)
min_n = mo.ui.slider(0, 1000, step=50, value=100, label="Minimum sample size (N)")
include_preprints = mo.ui.switch(value=False, label="Include unreviewed preprints")
mo.hstack([design_dd, min_n, include_preprints], widths="equal", gap=0.75)
return (design_dd, include_preprints, min_n)
"####,
        ),
        hidden_py(
            "cell-3",
            "evidence_forest_plot",
            &["mo", "design_dd", "min_n", "include_preprints"],
            r####"
import math as _math
_studies = [
    {"Study": "PEARL Rapamycin Biomarker Trial (2025)", "Design": "RCT", "N": 115, "Effect": -0.28, "SE": 0.11, "PeerReviewed": True, "DOI": "10.1000/pearl-aging"},
    {"Study": "UK Biobank Proteomic Clock Cohort", "Design": "Cohort", "N": 980, "Effect": -0.34, "SE": 0.06, "PeerReviewed": True, "DOI": "10.1000/ukb-prot"},
    {"Study": "Senolytic Intermittent Dosing Synthesis", "Design": "Meta-Analysis", "N": 420, "Effect": -0.21, "SE": 0.09, "PeerReviewed": True, "DOI": "10.1000/seno-meta"},
    {"Study": "Ovarian Reserve Multi-Omic Cohort", "Design": "Cohort", "N": 310, "Effect": -0.19, "SE": 0.10, "PeerReviewed": True, "DOI": "10.1000/athena-om"},
    {"Study": "BBB Restoration Pilot Preprint", "Design": "RCT", "N": 68, "Effect": -0.42, "SE": 0.18, "PeerReviewed": False, "DOI": "10.1101/bbb-pilot"},
]
_filt = [
    s for s in _studies
    if (design_dd.value == "All Designs" or s["Design"] == design_dd.value)
    and s["N"] >= min_n.value
    and (include_preprints.value or s["PeerReviewed"])
]
if _filt:
    _ws = [1.0 / (s["SE"] ** 2) for s in _filt]
    _sum_w = sum(_ws)
    _pooled = sum(w * s["Effect"] for w, s in zip(_ws, _filt)) / _sum_w
    _pooled_se = _math.sqrt(1.0 / _sum_w)
    _q = sum(w * (s["Effect"] - _pooled) ** 2 for w, s in zip(_ws, _filt))
    _df = max(1, len(_filt) - 1)
    _i2 = max(0.0, 100.0 * (_q - _df) / _q) if (_q > 0 and len(_filt) > 1) else 0.0
else:
    _pooled, _pooled_se, _i2 = 0.0, 0.0, 0.0

def _fx(_val):
    return round(240 + max(-0.85, min(0.35, _val)) * 220 + 130, 1)

_null_x = _fx(0.0)
_svg_rows = []
for _i, _s in enumerate(_filt):
    _y = 34 + _i * 26
    _lo = _fx(_s["Effect"] - 1.96 * _s["SE"])
    _hi = _fx(_s["Effect"] + 1.96 * _s["SE"])
    _mid = _fx(_s["Effect"])
    _svg_rows.append(
        f'<text x="10" y="{_y+4}" fill="#e5e7eb" font-size="10.5">{_s["Study"][:34]}</text>'
        f'<line x1="{_lo}" y1="{_y}" x2="{_hi}" y2="{_y}" stroke="#0a84ff" stroke-width="1.8"/>'
        f'<rect x="{_mid-3.5}" y="{_y-3.5}" width="7" height="7" fill="#0a84ff"/>'
        f'<text x="530" y="{_y+4}" text-anchor="end" fill="#9ca3af" font-size="10">{_s["Effect"]:.2f} (±{1.96*_s["SE"]:.2f})</text>'
    )
_py = 40 + len(_filt) * 26
_plo, _phi, _pmid = _fx(_pooled - 1.96 * _pooled_se), _fx(_pooled + 1.96 * _pooled_se), _fx(_pooled)
_diamond = f'<polygon points="{_plo},{_py} {_pmid},{_py-6} {_phi},{_py} {_pmid},{_py+6}" fill="#30d158"/>' if _filt else ""
_fh = max(92, _py + 26)
_forest_svg = f"""<svg viewBox="0 0 540 {_fh}" style="width:100%;max-width:640px;height:auto;font-family:-apple-system,sans-serif">
  <rect width="540" height="{_fh}" rx="10" fill="#18191d" stroke="#2c2e36"/>
  <line x1="{_null_x}" y1="18" x2="{_null_x}" y2="{_fh-12}" stroke="#6b7280" stroke-dasharray="3 3"/>
  <text x="10" y="16" fill="#9ca3af" font-size="10" font-weight="600">Study (95% CI · negative favors biomarker improvement)</text>
  {''.join(_svg_rows)}
  <text x="10" y="{_py+4}" fill="#30d158" font-size="10.5" font-weight="600">Pooled Estimate (IVW)</text>
  {_diamond}
  <text x="530" y="{_py+4}" text-anchor="end" fill="#30d158" font-size="10.5" font-weight="600">{_pooled:.2f} (±{1.96*_pooled_se:.2f})</text>
</svg>"""

mo.vstack([
    mo.hstack([
        mo.stat(value=str(len(_filt)), label="Included Studies"),
        mo.stat(value=f"{_pooled:.2f}", label="Pooled Effect (SMD)"),
        mo.stat(value=f"{_i2:.1f}%", label="Heterogeneity (I²)"),
    ], widths="equal", gap=0.75),
    mo.Html(_forest_svg),
    mo.ui.table(_filt, selection=None),
], gap=0.75)
return
"####,
        ),
    ]
}

fn local_bio_models_cells() -> Vec<NotebookCell> {
    vec![
        hidden_py(
            "cell-1",
            "bio_models_header",
            &["mo"],
            r####"
mo.md("# Open Apple Silicon Bio Models · Local Fit & Benchmark Lab\nCompare open-weight, strictly benign scientific models that run privately on Apple Silicon (conformational ensembles, protein embeddings, and PubMed/clinical literature QA — zero protein/binder design or wet-lab execution).")
return
"####,
        ),
        hidden_py(
            "cell-2",
            "bio_models_controls",
            &["mo"],
            r####"
ram_gb = mo.ui.slider(16, 192, step=8, value=48, label="Mac Unified Memory (GB)")
task_dd = mo.ui.dropdown(
    options=["All Science Tasks", "Conformational Ensembles", "Protein Embeddings", "Biomedical Literature"],
    value="All Science Tasks",
    label="Scientific workload",
)
mo.hstack([ram_gb, task_dd], widths="equal", gap=0.75)
return (ram_gb, task_dd)
"####,
        ),
        hidden_py(
            "cell-3",
            "bio_models_matrix",
            &["mo", "ram_gb", "task_dd"],
            r####"
_models = [
    {"Model": "BioEmu2-MLX", "Repo": "bios-labs/BioEmu2-MLX", "Task": "Conformational Ensembles", "Engine": "MLX + Metal", "License": "MIT", "DownloadGB": 2.0, "WorkRAMGB": 10.7, "Highlight": "9.9–14.5× vs PyTorch-MPS · 20 ubiquitin in 12.7 s"},
    {"Model": "ESMC-300M", "Repo": "biohub/ESMC-300M", "Task": "Protein Embeddings", "Engine": "PyTorch MPS / MLX", "License": "Cambrian Open", "DownloadGB": 0.7, "WorkRAMGB": 2.5, "Highlight": "Fast evolutionary representations & homology clustering"},
    {"Model": "ESM-2 650M", "Repo": "facebook/esm2_t33_650M_UR50D", "Task": "Protein Embeddings", "Engine": "MLX / PyTorch MPS", "License": "MIT", "DownloadGB": 2.6, "WorkRAMGB": 4.5, "Highlight": "MIT open protein language embeddings & conservation"},
    {"Model": "BioMistral 7B", "Repo": "BioMistral/BioMistral-7B", "Task": "Biomedical Literature", "Engine": "llama.cpp (Metal GGUF)", "License": "Apache-2.0", "DownloadGB": 4.4, "WorkRAMGB": 6.2, "Highlight": "PubMed Central pre-trained offline literature Q&A"},
    {"Model": "MedGemma 4B", "Repo": "google/medgemma-4b-it", "Task": "Biomedical Literature", "Engine": "llama.cpp / MLX", "License": "Health AI Dev", "DownloadGB": 3.2, "WorkRAMGB": 5.0, "Highlight": "Clinical trial extraction + medical imaging Q&A"},
]
_rows = [m for m in _models if task_dd.value == "All Science Tasks" or m["Task"] == task_dd.value]
_avail = float(ram_gb.value) * 0.75
_bars = []
for _i, _m in enumerate(_rows):
    _pct = min(1.0, _m["WorkRAMGB"] / max(1.0, _avail))
    _bw = round(270 * _pct, 1)
    _ok = _m["WorkRAMGB"] <= _avail
    _col = "#30d158" if _ok else "#ff453a"
    _y = 26 + _i * 26
    _bars.append(f'<text x="10" y="{_y+13}" fill="#e5e7eb" font-size="11">{_m["Model"]}</text><rect x="130" y="{_y+3}" width="{_bw}" height="14" rx="4" fill="{_col}"/><text x="{138+_bw}" y="{_y+13}" fill="#9ca3af" font-size="10">{_m["WorkRAMGB"]:.1f} GB / {ram_gb.value} GB</text>')
_mh = max(62, 34 + len(_bars) * 26)
_fit_svg = f'<svg viewBox="0 0 520 {_mh}" style="width:100%;max-width:600px;height:auto;font-family:-apple-system,sans-serif"><rect width="520" height="{_mh}" rx="10" fill="#18191d" stroke="#2c2e36"/><text x="10" y="16" fill="#9ca3af" font-size="10.5" font-weight="600">Estimated Working Memory Fit (75% headroom budget = {_avail:.0f} GB)</text>{"".join(_bars)}</svg>'
mo.vstack([
    mo.Html(_fit_svg),
    mo.ui.table(_rows, selection=None),
    mo.md("**BioEmu2-MLX** appears under **Settings → Local Models → Science**; all four companion models are cataloged under **Settings → Local Models → Testing → More Models** and **Work → Bio → More Local Bio Models**."),
], gap=0.75)
return
"####,
        ),
    ]
}
