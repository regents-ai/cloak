//! First-class app-wide Cloak marimo Notebook document service (Release Cut 2):
//! `.py` / `py:percent` / `.ipynb` / BioEmu2-MLX builders, WASM `MW` checks, crash recovery,
//! self-hosted `marimoHub` connector (disclosure preview, ETag/exclusive-editor conflict engine,
//! owner-only `<= 3600s` token custody), SM-4..SM-7, and all 13 typed `cloak_notebook_*` MCP tools.

pub mod hub;
pub mod runtime;
pub mod templates;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub use hub::{
    HUB_EXCLUDED_PATTERNS, HubConflictChoice, HubDisclosurePreview, HubExclusiveEditorLock,
    HubSyncPrecondition, MAX_HUB_EXTERNAL_JWT_TTL_SECS, MarimoHubConfig, NotebookPublishProposal,
    NotebookPublishStatus, build_hub_disclosure_preview, clear_hub_token, configure_hub,
    ensure_hub_egress_allowed, evaluate_hub_sync_precondition, is_hub_excluded_path,
    load_hub_config, validate_self_hosted_hub_url,
};
pub use runtime::{
    MARIMO_SANDBOX_HONESTY_NOTICE, MarimoServerLaunchSpec, NotebookAgentPolicyPreset,
    NotebookNetworkPolicy, NotebookPermission, NotebookRuntimeKind, NotebookRuntimePackManifest,
    compute_capability_fingerprint, trust_allows_runtime,
};
pub use templates::{
    NotebookTemplateInfo, NotebookTemplateKind, build_template_cells, notebook_template_catalog,
};

use crate::app_platform::OwnerOnlyJournal;
use crate::science::{
    ScienceActionPolicy, ScienceError, action_json_val, action_opt_str, action_private_corpus,
    action_req_str, action_str_vec, build_string_props, extend_unique_terms, mcp_req_str,
    mcp_tool_def, reject_any_symlink_in_path, sanitize_mcp_json,
};
use crate::security_profile::SecurityProfile;
use crate::storage;
use crate::taskmarket::{is_safe_mcp_staging_path, sha256_hex_bytes};

pub const PINNED_MARIMO_VERSION: &str = "0.26.1";
pub const PINNED_PYTHON_VERSION: &str = "3.12";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookFormat {
    #[default]
    MarimoPy,
    IpynbImport,
    ScriptImport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookTrustLevel {
    #[default]
    SourceOnly,
    Wasm,
    Sealed,
    LocalTrusted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookConsumerOrigin {
    #[default]
    Library,
    Chat,
    Project,
    Work,
    Bio,
    Funds,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookCellType {
    Python,
    Markdown,
    Sql,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookCell {
    pub cell_id: String,
    pub name: String,
    pub cell_type: NotebookCellType,
    pub code: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    #[serde(default)]
    pub hide_code: bool,
}

impl NotebookCell {
    pub fn new(id: &str, name: &str, cell_type: NotebookCellType, code: impl Into<String>) -> Self {
        Self {
            cell_id: id.into(),
            name: name.into(),
            cell_type,
            code: code.into(),
            params: Vec::new(),
            hide_code: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedCellEdit {
    pub proposal_id: String,
    pub cell_id: String,
    pub proposed_code: String,
    pub rationale: String,
    pub proposed_by: String,
    pub committed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookFileGrant {
    pub grant_id: String,
    pub path: String,
    pub label: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookProvenance {
    pub origin: NotebookConsumerOrigin,
    pub marimo_version: String,
    pub python_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookExecutionRecord {
    pub record_id: String,
    pub source_sha256: String,
    pub runtime_mode: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub exit_status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarimoExportFormat {
    Html,
    Pdf,
    Ipynb,
    Script,
    Markdown,
    WasmHtml,
    SessionSnapshot,
}

impl MarimoExportFormat {
    pub fn parse(raw: &str) -> Result<Self, ScienceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "html" => Ok(Self::Html),
            "pdf" => Ok(Self::Pdf),
            "ipynb" | "jupyter" => Ok(Self::Ipynb),
            "script" | "py" => Ok(Self::Script),
            "markdown" | "md" => Ok(Self::Markdown),
            "wasm" | "wasmhtml" | "wasm_html" => Ok(Self::WasmHtml),
            "snapshot" | "sessionsnapshot" | "session_snapshot" => Ok(Self::SessionSnapshot),
            other => Err(ScienceError::InvalidState(format!(
                "unsupported export format '{other}'"
            ))),
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Html | Self::WasmHtml => "html",
            Self::Pdf => "pdf",
            Self::Ipynb => "ipynb",
            Self::Script => "py",
            Self::Markdown => "md",
            Self::SessionSnapshot => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WasmCompatibilityReport {
    pub compatible: bool,
    pub rule_code: String,
    pub incompatible_packages: Vec<String>,
    pub warnings: Vec<String>,
    pub equivalence_notice: String,
}

const WASM_UNSUPPORTED_PACKAGES: &[&str] = &[
    "torch",
    "tensorflow",
    "jax",
    "cuda",
    "cupy",
    "multiprocessing",
    "subprocess",
    "duckdb",
    "psycopg2",
    "ctypes",
    "mlx",
    "vllm",
];

pub fn check_wasm_compatibility(
    dependencies: &[String],
    source_code: &str,
) -> WasmCompatibilityReport {
    let low_src = source_code.to_ascii_lowercase();
    let mut bad = Vec::new();
    for dep in dependencies {
        let base = dep
            .split(['=', '>', '<', '~', '[', ' '])
            .next()
            .unwrap_or(dep)
            .trim()
            .to_ascii_lowercase();
        if WASM_UNSUPPORTED_PACKAGES.contains(&base.as_str()) && !bad.contains(&base) {
            bad.push(base);
        }
    }
    for pkg in WASM_UNSUPPORTED_PACKAGES {
        if (low_src.contains(&format!("import {pkg}"))
            || low_src.contains(&format!("from {pkg} import")))
            && !bad.iter().any(|b| b == pkg)
        {
            bad.push((*pkg).into());
        }
    }
    let mut warnings = Vec::new();
    if low_src.contains("open(") || low_src.contains("pathlib") {
        warnings.push("Host filesystem paths are unavailable inside Pyodide/WASM.".into());
    }
    if !bad.is_empty() {
        warnings.push(format!(
            "MW compatibility refusal: unsupported packages ({}).",
            bad.join(", ")
        ));
    }
    WasmCompatibilityReport {
        compatible: bad.is_empty(),
        rule_code: "MW".into(),
        incompatible_packages: bad,
        warnings,
        equivalence_notice: "WASM/Pyodide has a 2 GiB browser ceiling; results are not labeled equivalent to native Python.".into(),
    }
}

pub fn validate_dependency_spec(spec: &str) -> Result<String, ScienceError> {
    let clean = spec.trim();
    if clean.is_empty() || clean.len() > 200 {
        return Err(ScienceError::InvalidState(
            "dependency spec must be 1..=200 characters".into(),
        ));
    }
    if clean.chars().any(|c| {
        c.is_control()
            || matches!(c, '\r' | '\n' | '\0' | '"' | '\'' | '\\' | '#' | ';')
            || !(c.is_ascii_graphic() || c == ' ')
    }) {
        return Err(ScienceError::InvalidState(format!(
            "dependency spec contains forbidden characters: {clean:?}"
        )));
    }
    Ok(clean.into())
}

fn is_python_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "False"
            | "None"
            | "True"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

pub fn sanitize_python_ident(raw: &str, fallback_idx: usize) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.chars().all(|c| c == '_') {
        return format!("cell_{fallback_idx}");
    }
    if s.as_bytes()[0].is_ascii_digit() {
        s.insert_str(0, "cell_");
    }
    if is_python_keyword(&s) {
        s.push('_');
    }
    s
}

fn py_string_literal(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn build_pep723_header(dependencies: &[String]) -> String {
    let mut deps = vec![format!("marimo=={PINNED_MARIMO_VERSION}")];
    for d in dependencies {
        if let Ok(clean) = validate_dependency_spec(d)
            && !deps.iter().any(|x| x.eq_ignore_ascii_case(&clean))
        {
            deps.push(clean);
        }
    }
    let items = deps
        .iter()
        .map(|d| format!("#   {},", py_string_literal(d)))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "# /// script\n# requires-python = \">={PINNED_PYTHON_VERSION}\"\n# dependencies = [\n{items}\n# ]\n# ///\n"
    )
}

fn is_plain_python_ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 0 {
                b.is_ascii_alphabetic() || b == b'_'
            } else {
                b.is_ascii_alphanumeric() || b == b'_'
            }
        })
}

fn code_uses_mo(code: &str) -> bool {
    if code
        .lines()
        .any(|l| !l.starts_with(' ') && !l.starts_with('\t') && l.trim() == "import marimo as mo")
    {
        return true;
    }
    let bytes = code.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"mo." {
            let boundary_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'.');
            if boundary_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn is_top_level_return(line: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let trimmed = line.trim();
    trimmed == "return" || trimmed.starts_with("return ") || trimmed.starts_with("return(")
}

fn rewrite_top_level_return_strip_mo(line: &str) -> String {
    if !is_top_level_return(line) {
        return line.to_string();
    }
    let trimmed = line.trim();
    if trimmed == "return" {
        return "return".to_string();
    }
    let expr = trimmed.strip_prefix("return").unwrap_or("").trim();
    let inner = if expr.starts_with('(') && expr.ends_with(')') && expr.len() >= 2 {
        expr[1..expr.len() - 1].trim()
    } else {
        expr
    };
    let mut idents: Vec<&str> = Vec::new();
    for part in inner.split(',') {
        let tok = part.trim();
        if tok.is_empty() {
            continue;
        }
        if !is_plain_python_ident(tok) {
            return line.to_string();
        }
        idents.push(tok);
    }
    if !idents.contains(&"mo") {
        return line.to_string();
    }
    let kept: Vec<&str> = idents.into_iter().filter(|&id| id != "mo").collect();
    match kept.as_slice() {
        [] => "return".to_string(),
        [single] => format!("return ({single},)"),
        many => format!("return ({})", many.join(", ")),
    }
}

pub fn render_marimo_source(
    title: &str,
    dependencies: &[String],
    cells: &[NotebookCell],
) -> String {
    let mut out = build_pep723_header(dependencies);
    out.push_str(&format!(
        "\nimport marimo\n\n__generated_with = \"{PINNED_MARIMO_VERSION}\"\napp = marimo.App(width=\"medium\", app_title={})\n\n",
        py_string_literal(title)
    ));
    let needs_shared_mo = cells.iter().any(|c| {
        matches!(
            c.cell_type,
            NotebookCellType::Markdown | NotebookCellType::Sql
        ) || c.params.iter().any(|p| p == "mo")
            || code_uses_mo(&c.code)
    });
    let mut used_names = HashSet::new();
    if needs_shared_mo {
        used_names.insert("_cloak_marimo".to_string());
        out.push_str("@app.cell(hide_code=True)\ndef _cloak_marimo():\n    import marimo as mo\n    return (mo,)\n\n");
    }
    for (idx, cell) in cells.iter().enumerate() {
        let base = sanitize_python_ident(&cell.name, idx + 1);
        let mut fn_name = base.clone();
        let mut n = 2usize;
        while !used_names.insert(fn_name.clone()) {
            fn_name = format!("{base}_{n}");
            n += 1;
        }
        let mut param_list: Vec<String> = Vec::new();
        for p in &cell.params {
            let clean = sanitize_python_ident(p, 1);
            if !param_list.contains(&clean) {
                param_list.push(clean);
            }
        }
        let uses_mo = matches!(
            cell.cell_type,
            NotebookCellType::Markdown | NotebookCellType::Sql
        ) || code_uses_mo(&cell.code);
        if needs_shared_mo && uses_mo && !param_list.iter().any(|p| p == "mo") {
            param_list.insert(0, "mo".into());
        }
        let decorator = if cell.hide_code || cell.cell_type == NotebookCellType::Markdown {
            "@app.cell(hide_code=True)"
        } else {
            "@app.cell"
        };
        out.push_str(&format!(
            "{decorator}\ndef {fn_name}({}):\n",
            param_list.join(", ")
        ));
        match cell.cell_type {
            NotebookCellType::Markdown => out.push_str(&format!(
                "    mo.md({})\n    return\n\n",
                py_string_literal(&cell.code)
            )),
            NotebookCellType::Sql => out.push_str(&format!(
                "    _df = mo.sql({})\n    _df\n    return\n\n",
                py_string_literal(&cell.code)
            )),
            NotebookCellType::Python => {
                let mut wrote_any = false;
                for line in cell.code.lines() {
                    if needs_shared_mo
                        && !line.starts_with(' ')
                        && !line.starts_with('\t')
                        && line.trim() == "import marimo as mo"
                    {
                        continue;
                    }
                    let rewritten = if needs_shared_mo {
                        rewrite_top_level_return_strip_mo(line)
                    } else {
                        line.to_string()
                    };
                    if rewritten.trim().is_empty() {
                        out.push('\n');
                    } else {
                        out.push_str(&format!("    {rewritten}\n"));
                    }
                    wrote_any = true;
                }
                if !wrote_any {
                    out.push_str("    pass\n");
                }
                if !cell.code.lines().any(is_top_level_return) {
                    out.push_str("    return\n");
                }
                out.push('\n');
            }
        }
    }
    out.push_str("if __name__ == \"__main__\":\n    app.run()\n");
    out
}

pub fn import_ipynb_bytes(
    title: &str,
    raw: &[u8],
) -> Result<(Vec<NotebookCell>, Vec<String>), ScienceError> {
    let val: Value = serde_json::from_slice(raw)
        .map_err(|e| ScienceError::InvalidState(format!("invalid .ipynb: {e}")))?;
    let raw_cells = val
        .get("cells")
        .and_then(Value::as_array)
        .ok_or_else(|| ScienceError::InvalidState("ipynb missing 'cells'".into()))?;
    let (mut cells, mut warnings, mut stripped) = (Vec::new(), Vec::new(), 0usize);
    let mut assigned = HashSet::new();
    for (idx, item) in raw_cells.iter().enumerate() {
        let kind = item
            .get("cell_type")
            .and_then(Value::as_str)
            .unwrap_or("code");
        stripped += item
            .get("outputs")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let code = match item.get("source") {
            Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect::<String>(),
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        if kind == "code" {
            for line in code.lines() {
                let t = line.trim();
                if t.starts_with('%') || t.starts_with('!') {
                    warnings.push(format!(
                        "Cell {}: Jupyter magic/shell '{t}' needs manual refactor.",
                        idx + 1
                    ));
                }
                if let Some((lhs, _)) = t.split_once('=') {
                    let var = lhs.trim();
                    if !var.is_empty()
                        && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !assigned.insert(var.to_string())
                    {
                        warnings.push(format!("Cell {}: Variable '{var}' reassigned across cells (forbidden in marimo).", idx + 1));
                    }
                }
            }
        }
        let ct = if kind == "markdown" {
            NotebookCellType::Markdown
        } else {
            NotebookCellType::Python
        };
        cells.push(NotebookCell::new(
            &format!("cell-{}", idx + 1),
            &format!("cell_{}", idx + 1),
            ct,
            code,
        ));
    }
    if stripped > 0 {
        warnings.push(format!(
            "Stripped {stripped} stored output(s); '{title}' defaults to SourceOnly."
        ));
    }
    Ok((cells, warnings))
}

pub type ImportedPythonScript = (Vec<NotebookCell>, Vec<String>, Vec<String>);

/// Imports an existing `.py` marimo script or `py:percent` (`# %%`) Python file without executing it.
/// Extracts validated PEP 723 dependencies and splits cells cleanly while keeping `SourceOnly` trust.
pub fn import_python_script_bytes(
    title: &str,
    raw: &[u8],
) -> Result<ImportedPythonScript, ScienceError> {
    if raw.len() > 4 * 1024 * 1024 {
        return Err(ScienceError::InvalidState(
            "Python import exceeds 4 MiB limit".into(),
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|e| ScienceError::InvalidState(format!("invalid UTF-8 Python file: {e}")))?;
    let mut deps = Vec::new();
    let mut warnings = Vec::new();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut in_pep723 = false;
    for line in text.lines() {
        let t = line.trim();
        if t == "# /// script" {
            in_pep723 = true;
            continue;
        }
        if in_pep723 && t == "# ///" {
            in_pep723 = false;
            continue;
        }
        if in_pep723 {
            if let Some(rest) = t.strip_prefix('#').map(str::trim)
                && rest.starts_with('"')
            {
                let cleaned = rest.trim_end_matches(',').trim_matches('"');
                if !cleaned.is_empty() && !cleaned.to_ascii_lowercase().starts_with("marimo==") {
                    if let Ok(valid) = validate_dependency_spec(cleaned) {
                        if !deps.iter().any(|d: &String| d.eq_ignore_ascii_case(&valid)) {
                            deps.push(valid);
                        }
                    } else {
                        warnings.push(format!(
                            "Skipped unsafe PEP 723 dependency spec '{cleaned}'."
                        ));
                    }
                }
            }
            continue;
        }
        body_lines.push(line);
    }

    let mut cells: Vec<NotebookCell> = Vec::new();
    let has_percent = body_lines
        .iter()
        .any(|l| l.trim_start().starts_with("# %%"));
    if has_percent {
        let mut cur_type = NotebookCellType::Python;
        let mut cur_lines: Vec<String> = Vec::new();
        let flush =
            |cells: &mut Vec<NotebookCell>, ct: NotebookCellType, lines: &mut Vec<String>| {
                let body = lines.join("\n").trim().to_string();
                lines.clear();
                if !body.is_empty() {
                    let idx = cells.len() + 1;
                    cells.push(NotebookCell::new(
                        &format!("cell-{idx}"),
                        &format!("cell_{idx}"),
                        ct,
                        body,
                    ));
                }
            };
        for line in &body_lines {
            let trimmed = line.trim_start();
            if let Some(hdr) = trimmed.strip_prefix("# %%") {
                flush(&mut cells, cur_type, &mut cur_lines);
                cur_type = if hdr.to_ascii_lowercase().contains("[markdown]") {
                    NotebookCellType::Markdown
                } else {
                    NotebookCellType::Python
                };
            } else if cur_type == NotebookCellType::Markdown {
                cur_lines.push(
                    line.strip_prefix("# ")
                        .or_else(|| line.strip_prefix('#'))
                        .unwrap_or(line)
                        .to_string(),
                );
            } else {
                cur_lines.push((*line).to_string());
            }
        }
        flush(&mut cells, cur_type, &mut cur_lines);
    } else {
        let joined = body_lines.join("\n");
        if !joined.trim().is_empty() {
            cells.push(NotebookCell::new(
                "cell-1",
                "imported_script",
                NotebookCellType::Python,
                joined.trim(),
            ));
        }
    }
    if cells.is_empty() {
        cells.push(NotebookCell::new(
            "cell-1",
            "intro",
            NotebookCellType::Markdown,
            format!("# {title}\n\nEmpty Python file imported as SourceOnly."),
        ));
    }
    warnings.push(format!(
        "Imported Python script '{title}' as SourceOnly (zero code executed on import)."
    ));
    Ok((cells, deps, warnings))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookDocument {
    pub document_id: String,
    pub title: String,
    pub format: NotebookFormat,
    pub source_path: PathBuf,
    pub source_sha256: String,
    pub trust_state: NotebookTrustLevel,
    pub runtime_kind: NotebookRuntimeKind,
    pub network_policy: NotebookNetworkPolicy,
    pub dependencies: Vec<String>,
    pub file_grants: Vec<NotebookFileGrant>,
    pub permission: NotebookPermission,
    pub provenance: NotebookProvenance,
    pub local_document_revision: u64,
    pub cells: Vec<NotebookCell>,
    pub proposed_edits: Vec<ProposedCellEdit>,
    pub execution_history: Vec<NotebookExecutionRecord>,
    pub active_run_id: Option<String>,
    pub dirty_transient_outputs_lost: bool,
    pub conversion_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_hub_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_hub_project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_hub_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_etag: Option<String>,
    #[serde(default)]
    pub publish_proposals: Vec<NotebookPublishProposal>,
}

impl NotebookDocument {
    pub fn capability_fingerprint(&self) -> String {
        let files: Vec<String> = self
            .file_grants
            .iter()
            .map(|g| format!("{}:ro={}", g.path, g.read_only))
            .collect();
        compute_capability_fingerprint(&self.dependencies, &files, &self.network_policy)
    }

    /// Structured action-graph summary so MCP agents know what is unlocked vs. what user step unblocks it.
    pub fn action_graph(
        &self,
        profile: SecurityProfile,
        offline_enforced: bool,
        hub_cfg: &MarimoHubConfig,
    ) -> Value {
        let fp_valid = self.permission.is_run_authorized(&self.capability_fingerprint());
        let trust_ok = self.trust_state != NotebookTrustLevel::SourceOnly
            && trust_allows_runtime(self.trust_state, self.runtime_kind);
        let net_ok = self.network_policy.validate_for_profile(profile, offline_enforced).is_ok();
        let hub_egress_ok = ensure_hub_egress_allowed(profile, offline_enforced).is_ok();
        let hub_configured = hub_cfg.configured || self.remote_hub_url.is_some();
        let rules: &[(bool, &str)] = &[
            (
                !self.permission.read_source,
                "readSource disabled: select Inspect/Suggest/Drive in Inspector → Agent.",
            ),
            (
                !self.permission.propose_edits,
                "proposeEdits disabled: select Suggest or Drive in Inspector → Agent.",
            ),
            (
                !self.permission.commit_edits,
                "commitEdits disabled: propose cell diffs for review or select Drive.",
            ),
            (
                self.trust_state == NotebookTrustLevel::SourceOnly,
                "SourceOnly: click Run or pick a Run Mode in Inspector → Runtime.",
            ),
            (
                self.trust_state != NotebookTrustLevel::SourceOnly && !trust_ok,
                "Trust level forbids current runtime: update Inspector → Runtime.",
            ),
            (
                !net_ok,
                "Notebook network blocked by global Security Profile; use Network: Off or Allow all.",
            ),
            (
                !self.permission.run_cells,
                "runCells disabled: select Drive in Inspector → Agent.",
            ),
            (
                self.permission.run_cells && !fp_valid,
                "Run authorization cleared after package/file/runtime change; re-select Drive in Inspector → Agent.",
            ),
            (
                self.active_run_id.is_some(),
                "Active run in progress: call cloak_notebook_interrupt first.",
            ),
            (
                !self.permission.install_packages,
                "installPackages disabled: add packages in Inspector → Runtime.",
            ),
            (
                !self.permission.publish,
                "publish disabled: separate publish permission is required.",
            ),
            (
                self.permission.publish && !hub_egress_ok,
                "marimoHub sync requires Allow all (PrivateCloud) with Offline off.",
            ),
            (
                self.permission.publish && hub_egress_ok && !hub_configured,
                "No marimoHub URL configured: pass hubUrl or set Inspector → Hub.",
            ),
        ];
        let blocked: Vec<&str> = rules.iter().filter(|(cond, _)| *cond).map(|(_, msg)| *msg).collect();
        let pending_edits = self.proposed_edits.iter().filter(|e| !e.committed).count();
        let pending_publishes = self.publish_proposals.iter().filter(|p| p.status == NotebookPublishStatus::Prepared).count();
        json!({
            "canReadSource": self.permission.read_source,
            "canProposeEdits": self.permission.propose_edits,
            "canCommitEdits": self.permission.commit_edits,
            "canRunCells": trust_ok && net_ok && fp_valid && self.active_run_id.is_none(),
            "runCapabilityFingerprintValid": fp_valid,
            "canAddDependency": self.permission.install_packages,
            "canAttachReadOnlyFile": self.permission.read_granted_files || self.permission.propose_edits,
            "canProposePublish": self.permission.publish && self.permission.read_source && hub_egress_ok && hub_configured,
            "hubConfigured": hub_configured,
            "hubEgressAllowed": hub_egress_ok,
            "activeRunInProgress": self.active_run_id.is_some(),
            "pendingEditCount": pending_edits,
            "pendingPublishCount": pending_publishes,
            "blockedReasons": blocked,
        })
    }

    fn require_revision(&self, expected: u64) -> Result<(), ScienceError> {
        if self.local_document_revision != expected {
            return Err(ScienceError::InvalidState(format!(
                "Notebook changed to revision {}. Review the latest version before saving.",
                self.local_document_revision
            )));
        }
        Ok(())
    }

    fn stage_cell(&mut self, cell_id: &str, code: &str, rationale: &str, author: &str) -> Result<&ProposedCellEdit, ScienceError> {
        let id = cell_id.trim();
        if id.is_empty() || id.len() > 120 || id.chars().any(char::is_control) {
            return Err(ScienceError::InvalidState("cellId must be a non-empty single-line identifier".into()));
        }
        self.proposed_edits.insert(0, ProposedCellEdit {
            proposal_id: format!("prop-{}", Uuid::new_v4().simple()),
            cell_id: id.into(),
            proposed_code: code.into(),
            rationale: rationale.into(),
            proposed_by: author.into(),
            committed: false,
        });
        Ok(&self.proposed_edits[0])
    }

    fn resolve_cell_edits(&mut self, id: Option<&str>, commit: bool) -> Result<Self, ScienceError> {
        let selected = |p: &ProposedCellEdit| !p.committed && id.is_none_or(|id| p.proposal_id == id);
        if !self.proposed_edits.iter().any(selected) {
            return Err(ScienceError::InvalidState(match id {
                Some(id) => format!("pending proposal '{id}' not found"),
                None => "no pending cell edit proposals".into(),
            }));
        }
        if commit {
            for edit in self.proposed_edits.iter_mut().filter(|p| selected(p)) {
                if let Some(cell) = self.cells.iter_mut().find(|c| c.cell_id == edit.cell_id) {
                    cell.code.clone_from(&edit.proposed_code);
                } else {
                    let name = sanitize_python_ident(&edit.cell_id, self.cells.len() + 1);
                    self.cells.push(NotebookCell::new(&edit.cell_id, &name, NotebookCellType::Python, &edit.proposed_code));
                }
                edit.committed = true;
            }
            self.rewrite_source(true)?;
        } else {
            self.proposed_edits.retain(|p| !selected(p));
        }
        Ok(self.clone())
    }

    fn rewrite_source(&mut self, bump_rev: bool) -> Result<(), ScienceError> {
        let rendered = render_marimo_source(&self.title, &self.dependencies, &self.cells);
        self.source_sha256 = sha256_hex_bytes(rendered.as_bytes());
        if bump_rev {
            self.local_document_revision += 1;
        }
        storage::write_owner_only_atomically(&self.source_path, rendered.as_bytes())
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))
    }
    fn end_active_run(&mut self, exit_status: &str, now: DateTime<Utc>) -> bool {
        let Some(run_id) = self.active_run_id.take() else {
            return false;
        };
        if let Some(rec) = self.execution_history.iter_mut().find(|r| r.record_id == run_id) {
            rec.ended_at = Some(now);
            rec.exit_status = exit_status.into();
        }
        true
    }

    fn start_run_record(&mut self, now: DateTime<Utc>) -> NotebookExecutionRecord {
        let rec_id = format!("run-{}", Uuid::new_v4().simple());
        let rec = NotebookExecutionRecord {
            record_id: rec_id.clone(),
            source_sha256: self.source_sha256.clone(),
            runtime_mode: format!("{:?}", self.runtime_kind),
            started_at: now,
            ended_at: None,
            exit_status: "running".into(),
        };
        self.active_run_id = Some(rec_id);
        self.dirty_transient_outputs_lost = false;
        self.execution_history.insert(0, rec.clone());
        rec
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookLibrarySnapshot {
    pub notebooks: Vec<NotebookDocument>,
    pub pinned_marimo_version: String,
    pub sandbox_honesty_notice: String,
    #[serde(default)]
    pub hub_config: MarimoHubConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookExportOutcome {
    pub document_id: String,
    pub format: MarimoExportFormat,
    pub output_path: PathBuf,
    pub byte_len: usize,
    pub sha256: String,
    pub wasm_report: Option<WasmCompatibilityReport>,
}

#[derive(Debug, Clone, Default)]
pub struct NotebookMcpContext {
    pub caller_label: Option<String>,
    pub is_remote: bool,
    pub security_profile: Option<SecurityProfile>,
    pub offline_session_enforced: Option<bool>,
    pub private_terms: Vec<String>,
    pub private_corpus: Vec<(String, String)>,
}

pub struct NotebookService {
    data_dir: PathBuf,
    docs: Vec<NotebookDocument>,
}

static NOTEBOOK_BOOT_RECOVERED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

impl NotebookService {
    fn index_path(data_dir: &Path) -> PathBuf {
        data_dir.join("notebooks").join("index.json")
    }

    fn index_journal(data_dir: &Path) -> OwnerOnlyJournal<Vec<NotebookDocument>> {
        OwnerOnlyJournal::new(Self::index_path(data_dir))
    }

    fn recover_interrupted_docs(docs: &mut [NotebookDocument]) -> bool {
        let now = Utc::now();
        let mut changed = false;
        for doc in docs.iter_mut() {
            if doc.end_active_run("interrupted_recovered", now) {
                doc.dirty_transient_outputs_lost = true;
                changed = true;
            }
        }
        changed
    }

    /// Runs file-locked crash recovery at most once per process boot per `data_dir`.
    pub fn recover_once_per_boot(data_dir: &Path) -> Result<(), ScienceError> {
        storage::recover_once_per_boot(&NOTEBOOK_BOOT_RECOVERED, data_dir, || Self::open(data_dir).map(|_| ()))
    }

    /// Explicit restart/boot open: atomically recovers interrupted runs under file lock.
    pub fn open(data_dir: &Path) -> Result<Self, ScienceError> {
        let (docs, _) = Self::index_journal(data_dir)
            .read_or_reconcile(|docs| Self::recover_interrupted_docs(docs))
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        storage::mark_boot_recovered(&NOTEBOOK_BOOT_RECOVERED, data_dir);
        Ok(Self { data_dir: data_dir.to_path_buf(), docs })
    }

    /// Pure read-only live open: never corrupts active runs on snapshot/list/get calls.
    pub fn open_live(data_dir: &Path) -> Result<Self, ScienceError> {
        let docs = Self::index_journal(data_dir)
            .load_read_only()
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        Ok(Self { data_dir: data_dir.to_path_buf(), docs })
    }

    /// Atomically reloads `notebooks/index.json` under file lock, executes `f`, persists `0600`,
    /// and updates `self.docs` so concurrent UI and MCP mutations never silently clobber each other.
    fn mutate_locked<R>(
        &mut self,
        f: impl FnOnce(&mut Vec<NotebookDocument>) -> Result<R, ScienceError>,
    ) -> Result<R, ScienceError> {
        let (merged, out) = Self::index_journal(&self.data_dir).mutate_typed(
            |cur| f(cur).map(|r| (true, r)),
            |e| ScienceError::UnsafePath(e.to_string()),
            |e| ScienceError::JournalPersistence(e.to_string()),
        )?;
        self.docs = merged;
        Ok(out)
    }

    fn find_doc_mut<'a>(
        docs: &'a mut [NotebookDocument],
        doc_id: &str,
    ) -> Result<&'a mut NotebookDocument, ScienceError> {
        docs.iter_mut()
            .find(|d| d.document_id == doc_id)
            .ok_or_else(|| ScienceError::InvalidState(format!("notebook '{doc_id}' not found")))
    }

    fn mutate_doc<R>(
        &mut self,
        doc_id: &str,
        f: impl FnOnce(&mut NotebookDocument) -> Result<R, ScienceError>,
    ) -> Result<R, ScienceError> {
        self.mutate_locked(|docs| f(Self::find_doc_mut(docs, doc_id)?))
    }

    fn import_with_format(
        &mut self,
        title: &str,
        deps: Vec<String>,
        cells: Vec<NotebookCell>,
        format: NotebookFormat,
        warnings: Vec<String>,
    ) -> Result<NotebookDocument, ScienceError> {
        let created = self.create(title, NotebookConsumerOrigin::Import, deps, Some(cells))?;
        self.mutate_doc(&created.document_id, |slot| {
            slot.format = format;
            slot.trust_state = NotebookTrustLevel::SourceOnly;
            slot.conversion_warnings = warnings;
            Ok(slot.clone())
        })
    }

    pub fn snapshot(&self) -> NotebookLibrarySnapshot {
        NotebookLibrarySnapshot {
            notebooks: self.docs.clone(),
            pinned_marimo_version: PINNED_MARIMO_VERSION.into(),
            sandbox_honesty_notice: MARIMO_SANDBOX_HONESTY_NOTICE.into(),
            hub_config: load_hub_config(&self.data_dir),
        }
    }

    pub fn list(&self) -> &[NotebookDocument] {
        &self.docs
    }

    pub fn get(&self, doc_id: &str) -> Result<&NotebookDocument, ScienceError> {
        self.docs
            .iter()
            .find(|d| d.document_id == doc_id)
            .ok_or_else(|| ScienceError::InvalidState(format!("notebook '{doc_id}' not found")))
    }

    pub fn create(
        &mut self,
        title: &str,
        origin: NotebookConsumerOrigin,
        dependencies: Vec<String>,
        cells: Option<Vec<NotebookCell>>,
    ) -> Result<NotebookDocument, ScienceError> {
        let mut clean_deps = Vec::with_capacity(dependencies.len());
        for d in dependencies {
            let valid = validate_dependency_spec(&d)?;
            if !clean_deps
                .iter()
                .any(|x: &String| x.eq_ignore_ascii_case(&valid))
            {
                clean_deps.push(valid);
            }
        }
        let clean_title = if title.trim().is_empty() {
            "Untitled Notebook"
        } else {
            title.trim()
        };
        let doc_id = format!("nb-{}", Uuid::new_v4().simple());
        let ws_dir = self.workspace_dir(&doc_id);
        storage::make_owner_only_dir(&ws_dir)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let cell_list = cells.unwrap_or_else(|| {
            vec![
                NotebookCell::new("cell-1", "intro", NotebookCellType::Markdown, format!("# {clean_title}\n\nLocal-first reactive marimo notebook managed by Regents Cloak.")),
                NotebookCell::new("cell-2", "workspace_check", NotebookCellType::Python, "import marimo as mo\nmo.md(\"Ready for reactive analysis.\")\nreturn (mo,)"),
            ]
        });
        let mut doc = NotebookDocument {
            document_id: doc_id,
            title: clean_title.into(),
            format: NotebookFormat::MarimoPy,
            source_path: ws_dir.join("notebook.py"),
            source_sha256: String::new(),
            trust_state: NotebookTrustLevel::SourceOnly,
            runtime_kind: NotebookRuntimeKind::LocalPython,
            network_policy: NotebookNetworkPolicy::Off,
            dependencies: clean_deps,
            file_grants: Vec::new(),
            permission: NotebookPermission::from_preset(NotebookAgentPolicyPreset::Inspect, None),
            provenance: NotebookProvenance {
                origin,
                marimo_version: PINNED_MARIMO_VERSION.into(),
                python_version: PINNED_PYTHON_VERSION.into(),
            },
            local_document_revision: 1,
            cells: cell_list,
            proposed_edits: Vec::new(),
            execution_history: Vec::new(),
            active_run_id: None,
            dirty_transient_outputs_lost: false,
            conversion_warnings: Vec::new(),
            remote_hub_url: None,
            remote_hub_project: None,
            remote_hub_revision: None,
            remote_etag: None,
            publish_proposals: Vec::new(),
        };
        doc.rewrite_source(false)?;
        self.mutate_locked(|docs| {
            docs.insert(0, doc.clone());
            Ok(doc)
        })
    }

    pub fn create_bio_analysis(
        &mut self,
        title: &str,
        context_summary: &str,
        citations: Vec<String>,
    ) -> Result<NotebookDocument, ScienceError> {
        let cite_md = if citations.is_empty() {
            "- Grant read-only datasets explicitly in Inspector → Access.".into()
        } else {
            citations
                .iter()
                .map(|c| format!("- `{c}`"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let citations_py = serde_json::to_string(&citations).unwrap_or_else(|_| "[]".into());
        let cells = vec![
            NotebookCell::new(
                "cell-1",
                "intro",
                NotebookCellType::Markdown,
                format!(
                    "# {title}\n\n{context_summary}\n\n### Provenance & Sources\n{cite_md}\n\n> Literature & benign analysis only. Network starts **Off**; zero wallet or Cloak secrets exposed."
                ),
            ),
            NotebookCell::new(
                "cell-2",
                "evidence_summary",
                NotebookCellType::Python,
                format!(
                    "import marimo as mo\ncitations = {citations_py}\nmo.md(f\"Loaded **{{len(citations)}}** provenance reference(s).\")\nreturn (citations, mo)"
                ),
            ),
        ];
        self.create(title, NotebookConsumerOrigin::Bio, vec![], Some(cells))
    }

    /// Creates a notebook from one of Cloak's curated reactive Bio/Science templates.
    pub fn create_from_template(
        &mut self,
        kind: NotebookTemplateKind,
        title_override: Option<&str>,
    ) -> Result<NotebookDocument, ScienceError> {
        let nb_title = title_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| kind.default_title());
        self.create(
            nb_title,
            kind.origin(),
            kind.dependencies(),
            Some(build_template_cells(kind)),
        )
    }

    /// Public-release BioEmu2-MLX interactive conformational studio notebook.
    pub fn create_bioemu2_analysis(
        &mut self,
        title: Option<&str>,
    ) -> Result<NotebookDocument, ScienceError> {
        self.create_from_template(NotebookTemplateKind::BioEmu2Mlx, title)
    }

    pub fn import_ipynb(
        &mut self,
        title: &str,
        raw_ipynb: &[u8],
    ) -> Result<NotebookDocument, ScienceError> {
        let (cells, warnings) = import_ipynb_bytes(title, raw_ipynb)?;
        self.import_with_format(title, vec![], cells, NotebookFormat::IpynbImport, warnings)
    }

    pub fn import_python_script(
        &mut self,
        title: &str,
        raw_py: &[u8],
    ) -> Result<NotebookDocument, ScienceError> {
        let (cells, deps, warnings) = import_python_script_bytes(title, raw_py)?;
        self.import_with_format(title, deps, cells, NotebookFormat::ScriptImport, warnings)
    }

    pub fn read_source_for_probe(
        &self,
        doc_id: &str,
        max_bytes: usize,
    ) -> Result<String, ScienceError> {
        let doc = self.get(doc_id)?;
        reject_any_symlink_in_path(&doc.source_path)?;
        let raw = fs::read_to_string(&doc.source_path)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let cap = max_bytes.clamp(256, 65_536);
        if raw.len() <= cap {
            return Ok(raw);
        }
        let mut end = cap;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        Ok(raw[..end].to_string())
    }

    pub fn hub_config(&self) -> MarimoHubConfig {
        load_hub_config(&self.data_dir)
    }

    pub fn configure_hub(
        &self,
        hub_url: &str,
        default_project: &str,
        token_ttl_secs: u32,
        raw_token: Option<&str>,
    ) -> Result<MarimoHubConfig, ScienceError> {
        configure_hub(
            &self.data_dir,
            hub_url,
            default_project,
            token_ttl_secs,
            raw_token,
        )
    }

    pub fn clear_hub_token(&self) -> Result<MarimoHubConfig, ScienceError> {
        clear_hub_token(&self.data_dir)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn preview_hub_publish(
        &self,
        doc_id: &str,
        hub_url_override: Option<&str>,
        remote_project_override: Option<&str>,
        private_terms: &[String],
        private_corpus: &[(String, String)],
        security_profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Result<HubDisclosurePreview, ScienceError> {
        ensure_hub_egress_allowed(security_profile, offline_enforced)?;
        let doc = self.get(doc_id)?;
        let cfg = load_hub_config(&self.data_dir);
        let target_url = hub_url_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(doc.remote_hub_url.as_deref())
            .or((!cfg.hub_url.is_empty()).then_some(cfg.hub_url.as_str()))
            .ok_or_else(|| {
                ScienceError::InvalidState(
                    "Configure an explicit self-hosted marimoHub URL first.".into(),
                )
            })?;
        let target_proj = remote_project_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(doc.remote_hub_project.as_deref())
            .or((!cfg.default_project.is_empty()).then_some(cfg.default_project.as_str()))
            .unwrap_or("default");
        reject_any_symlink_in_path(&doc.source_path)?;
        let src = fs::read_to_string(&doc.source_path)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let supporting: Vec<String> = doc.file_grants.iter().map(|g| g.label.clone()).collect();
        build_hub_disclosure_preview(
            target_url,
            target_proj,
            &src,
            &supporting,
            &doc.dependencies,
            private_terms,
            private_corpus,
        )
    }

    pub fn check_hub_sync_conflict(
        &self,
        doc_id: &str,
        live_remote_etag: Option<&str>,
        local_dirty: bool,
        exclusive_lock: Option<&HubExclusiveEditorLock>,
    ) -> Result<HubSyncPrecondition, ScienceError> {
        let doc = self.get(doc_id)?;
        Ok(evaluate_hub_sync_precondition(
            doc.local_document_revision,
            doc.remote_etag.as_deref(),
            live_remote_etag,
            local_dirty,
            exclusive_lock,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn propose_publish(
        &mut self,
        doc_id: &str,
        hub_url_override: Option<&str>,
        remote_project_override: Option<&str>,
        proposed_by: &str,
        private_terms: &[String],
        private_corpus: &[(String, String)],
        security_profile: SecurityProfile,
        offline_enforced: bool,
        enforce_agent_perm: bool,
    ) -> Result<NotebookPublishProposal, ScienceError> {
        self.propose_publish_with_expected_sha(
            doc_id,
            hub_url_override,
            remote_project_override,
            proposed_by,
            private_terms,
            private_corpus,
            security_profile,
            offline_enforced,
            enforce_agent_perm,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn propose_publish_with_expected_sha(
        &mut self,
        doc_id: &str,
        hub_url_override: Option<&str>,
        remote_project_override: Option<&str>,
        proposed_by: &str,
        private_terms: &[String],
        private_corpus: &[(String, String)],
        security_profile: SecurityProfile,
        offline_enforced: bool,
        enforce_agent_perm: bool,
        expected_preview_sha256: Option<&str>,
    ) -> Result<NotebookPublishProposal, ScienceError> {
        if enforce_agent_perm {
            let perm = &self.get(doc_id)?.permission;
            if !perm.publish || !perm.read_source {
                return Err(ScienceError::ApprovalRequired(
                    "Publishing a notebook requires separate publish and readSource permissions."
                        .into(),
                ));
            }
        }
        let disclosure = self.preview_hub_publish(
            doc_id,
            hub_url_override,
            remote_project_override,
            private_terms,
            private_corpus,
            security_profile,
            offline_enforced,
        )?;
        if !disclosure.ready_for_publish {
            return Err(ScienceError::DisclosureBlocked(
                "Notebook publish blocked by Two-Way Disclosure Firewall (secrets, private terms, or corpus overlap detected).".into(),
            ));
        }
        if let Some(expected_sha) = expected_preview_sha256
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !disclosure.payload_sha256.eq_ignore_ascii_case(expected_sha)
        {
            return Err(ScienceError::ApprovalRequired(
                "Notebook source, files, or destination changed since your last disclosure preview; run Review What Leaves Mac again.".into(),
            ));
        }
        let proposed_by_clean: String = if proposed_by.trim().is_empty() {
            "Cloak User".into()
        } else {
            proposed_by.trim().into()
        };
        self.mutate_doc(doc_id, |doc| {
            let proposal = NotebookPublishProposal {
                proposal_id: format!("pub-{}", &Uuid::new_v4().simple().to_string()[..12]),
                document_id: doc.document_id.clone(),
                hub_url: disclosure.hub_url.clone(),
                remote_project: disclosure.remote_project.clone(),
                payload_sha256: disclosure.payload_sha256.clone(),
                local_document_revision: doc.local_document_revision,
                base_remote_etag: doc.remote_etag.clone(),
                proposed_by: proposed_by_clean,
                status: NotebookPublishStatus::Prepared,
                disclosure,
                transport_note:
                    "Awaiting human review of exact files, exclusions, and SHA-256 before Hub transfer."
                        .into(),
                created_at: Utc::now(),
                resolved_at: None,
            };
            doc.publish_proposals.insert(0, proposal.clone());
            Ok(proposal)
        })
    }

    /// Runs ALL pre-checks (profile, hash match, live source match, disclosure with active
    /// private terms & local corpus, ETag & exclusive-editor conflict) BEFORE persisting `Approved` on disk
    /// so rejected approvals never partially commit.
    #[allow(clippy::too_many_arguments)]
    pub fn approve_publish_proposal(
        &mut self,
        doc_id: &str,
        proposal_id: &str,
        expected_sha256: &str,
        live_remote_etag: Option<&str>,
        exclusive_lock: Option<&HubExclusiveEditorLock>,
        private_terms: &[String],
        private_corpus: &[(String, String)],
        security_profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Result<NotebookPublishProposal, ScienceError> {
        ensure_hub_egress_allowed(security_profile, offline_enforced)?;
        let (proposal_snapshot, base_etag, local_rev) = {
            let doc = self.get(doc_id)?;
            let prop = doc
                .publish_proposals
                .iter()
                .find(|p| p.proposal_id == proposal_id)
                .ok_or_else(|| {
                    ScienceError::InvalidState(format!(
                        "publish proposal '{proposal_id}' not found"
                    ))
                })?;
            if prop.status != NotebookPublishStatus::Prepared {
                return Err(ScienceError::InvalidState(format!(
                    "cannot approve publish proposal in status {:?}",
                    prop.status
                )));
            }
            if !prop.disclosure.ready_for_publish {
                return Err(ScienceError::DisclosureBlocked(
                    "Publish proposal failed disclosure check.".into(),
                ));
            }
            if !prop
                .payload_sha256
                .eq_ignore_ascii_case(expected_sha256.trim())
            {
                return Err(ScienceError::ApprovalRequired(
                    "Publish proposal SHA-256 mismatch; re-review before approving.".into(),
                ));
            }
            (
                prop.clone(),
                doc.remote_etag.clone(),
                doc.local_document_revision,
            )
        };
        let fresh = self.preview_hub_publish(
            doc_id,
            Some(&proposal_snapshot.hub_url),
            Some(&proposal_snapshot.remote_project),
            private_terms,
            private_corpus,
            security_profile,
            offline_enforced,
        )?;
        if !fresh.ready_for_publish {
            return Err(ScienceError::DisclosureBlocked(
                "Notebook failed live Two-Way Disclosure check; resolve findings before approving."
                    .into(),
            ));
        }
        if local_rev != proposal_snapshot.local_document_revision
            || !fresh
                .payload_sha256
                .eq_ignore_ascii_case(&proposal_snapshot.payload_sha256)
        {
            return Err(ScienceError::ApprovalRequired(
                "Notebook source changed since publish proposal was staged; stage a fresh disclosure review.".into(),
            ));
        }
        match evaluate_hub_sync_precondition(
            local_rev,
            base_etag.as_deref(),
            live_remote_etag,
            true,
            exclusive_lock,
        ) {
            HubSyncPrecondition::CleanFastForward { .. } => {}
            HubSyncPrecondition::ConflictDiffRequired { honesty_notice, .. }
            | HubSyncPrecondition::ExclusiveEditorTakeoverRequired { honesty_notice, .. } => {
                return Err(ScienceError::ApprovalRequired(honesty_notice));
            }
        }
        let now = Utc::now();
        self.mutate_doc(doc_id, |doc| {
            if doc.local_document_revision != local_rev {
                return Err(ScienceError::ApprovalRequired(
                    "Notebook source changed during approval; stage a fresh disclosure review.".into(),
                ));
            }
            let prop = doc
                .publish_proposals
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id)
                .ok_or_else(|| {
                    ScienceError::InvalidState(format!("publish proposal '{proposal_id}' not found"))
                })?;
            if prop.status != NotebookPublishStatus::Prepared {
                return Err(ScienceError::InvalidState(format!(
                    "cannot approve publish proposal in status {:?}",
                    prop.status
                )));
            }
            prop.status = NotebookPublishStatus::Approved;
            prop.resolved_at = Some(now);
            prop.transport_note = format!(
                "Human-approved (sha256:{}). Live Hub /api/v1 upload activates once connected to {} /capabilities.",
                &prop.payload_sha256[..12.min(prop.payload_sha256.len())],
                prop.hub_url
            );
            let out = prop.clone();
            doc.remote_hub_url = Some(out.hub_url.clone());
            doc.remote_hub_project = Some(out.remote_project.clone());
            Ok(out)
        })
    }

    pub fn dismiss_publish_proposal(
        &mut self,
        doc_id: &str,
        proposal_id: &str,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            let prop = doc
                .publish_proposals
                .iter_mut()
                .find(|p| {
                    p.proposal_id == proposal_id && p.status == NotebookPublishStatus::Prepared
                })
                .ok_or_else(|| {
                    ScienceError::InvalidState(format!(
                        "pending publish proposal '{proposal_id}' not found"
                    ))
                })?;
            prop.status = NotebookPublishStatus::Dismissed;
            prop.resolved_at = Some(Utc::now());
            Ok(doc.clone())
        })
    }

    pub fn set_trust_and_runtime(
        &mut self,
        doc_id: &str,
        trust: NotebookTrustLevel,
        runtime_kind: NotebookRuntimeKind,
        network_policy: NotebookNetworkPolicy,
        security_profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Result<NotebookDocument, ScienceError> {
        network_policy.validate_for_profile(security_profile, offline_enforced)?;
        if trust != NotebookTrustLevel::SourceOnly && !trust_allows_runtime(trust, runtime_kind) {
            return Err(ScienceError::ApprovalRequired(format!(
                "Trust {trust:?} does not allow {runtime_kind:?}."
            )));
        }
        self.mutate_doc(doc_id, |doc| {
            if doc.trust_state != trust || doc.runtime_kind != runtime_kind {
                doc.end_active_run("interrupted_by_policy_change", Utc::now());
                doc.permission.authorized_capability_fingerprint = None;
            }
            doc.trust_state = trust;
            doc.runtime_kind = runtime_kind;
            if doc.network_policy != network_policy {
                doc.network_policy = network_policy;
                doc.permission.authorized_capability_fingerprint = None;
            }
            Ok(doc.clone())
        })
    }

    pub fn set_agent_permission(
        &mut self,
        doc_id: &str,
        mut perm: NotebookPermission,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            perm.authorized_capability_fingerprint =
                perm.run_cells.then(|| doc.capability_fingerprint());
            doc.permission = perm;
            Ok(doc.clone())
        })
    }

    pub fn prepare_launch_spec(
        &self,
        doc_id: &str,
        security_profile: SecurityProfile,
        offline_enforced: bool,
        port: u16,
        read_only_app: bool,
    ) -> Result<MarimoServerLaunchSpec, ScienceError> {
        let doc = self.get(doc_id)?;
        MarimoServerLaunchSpec::build(
            doc_id,
            &doc.source_path,
            &self.workspace_dir(doc_id),
            doc.trust_state,
            doc.runtime_kind,
            &doc.network_policy,
            security_profile,
            offline_enforced,
            port,
            read_only_app,
        )
    }

    pub fn propose_cell_edit(
        &mut self,
        doc_id: &str,
        cell_id: &str,
        proposed_code: &str,
        rationale: &str,
        proposed_by: &str,
        enforce_agent_perm: bool,
    ) -> Result<ProposedCellEdit, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            if enforce_agent_perm && !doc.permission.propose_edits {
                return Err(ScienceError::ApprovalRequired(
                    "Agent lacks proposeEdits permission. Ask the user to select Suggest or Drive in Inspector → Agent.".into(),
                ));
            }
            doc.stage_cell(cell_id, proposed_code, rationale, proposed_by).cloned()
        })
    }

    /// A direct save stages and commits in one journal write against the editor's revision.
    pub fn edit_cell_at_revision(
        &mut self,
        doc_id: &str,
        expected: u64,
        cell_id: &str,
        code: &str,
        commit: bool,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            doc.require_revision(expected)?;
            let rationale = if commit { "Saved inline edit from Cloak Notebooks" } else { "Staged inline edit from Cloak Notebooks" };
            let edit = doc.stage_cell(cell_id, code, rationale, "user")?;
            if !commit {
                return Ok(doc.clone());
            }
            let id = edit.proposal_id.clone();
            doc.resolve_cell_edits(Some(&id), true)
        })
    }

    pub fn review_cell_edit_at_revision(
        &mut self,
        doc_id: &str,
        expected: u64,
        proposal_id: &str,
        commit: bool,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            doc.require_revision(expected)?;
            doc.resolve_cell_edits(Some(proposal_id), commit)
        })
    }

    pub fn commit_cell_edits(
        &mut self,
        doc_id: &str,
        proposal_id: &str,
        enforce_agent_perm: bool,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            if enforce_agent_perm && !doc.permission.commit_edits {
                return Err(ScienceError::ApprovalRequired(
                    concat!(
                        "Agent lacks commitEdits permission. Leave the proposal queued for ",
                        "human review in the diff gutter, or ask the user to select Drive ",
                        "in Inspector → Agent.",
                    )
                    .into(),
                ));
            }
            doc.resolve_cell_edits(Some(proposal_id), true)
        })
    }

    pub fn dismiss_cell_edit(
        &mut self,
        doc_id: &str,
        proposal_id: &str,
    ) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| doc.resolve_cell_edits(Some(proposal_id), false))
    }

    pub fn commit_all_cell_edits(&mut self, doc_id: &str) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| doc.resolve_cell_edits(None, true))
    }

    pub fn dismiss_all_cell_edits(&mut self, doc_id: &str) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| doc.resolve_cell_edits(None, false))
    }

    pub fn add_dependency(
        &mut self,
        doc_id: &str,
        package_spec: &str,
        enforce_agent_perm: bool,
    ) -> Result<NotebookDocument, ScienceError> {
        let pkg = validate_dependency_spec(package_spec)?;
        self.mutate_doc(doc_id, |doc| {
            if enforce_agent_perm && !doc.permission.install_packages {
                return Err(ScienceError::ApprovalRequired(
                    "Adding dependencies requires separate installPackages permission.".into(),
                ));
            }
            if !doc
                .dependencies
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&pkg))
            {
                doc.dependencies.push(pkg);
            }
            doc.permission.authorized_capability_fingerprint = None;
            doc.rewrite_source(true)?;
            Ok(doc.clone())
        })
    }

    pub fn attach_file(
        &mut self,
        doc_id: &str,
        host_path: &Path,
        label: &str,
        read_only: bool,
        is_remote: bool,
        enforce_agent_perm: bool,
    ) -> Result<NotebookFileGrant, ScienceError> {
        if is_remote {
            return Err(ScienceError::RemoteHostPathForbidden(
                "Remote agents cannot attach host paths.".into(),
            ));
        }
        if enforce_agent_perm && !read_only {
            return Err(ScienceError::ApprovalRequired(
                "MCP agents may only attach read-only file grants; writable grants require human approval in Cloak."
                    .into(),
            ));
        }
        reject_any_symlink_in_path(host_path)?;
        let safe = is_safe_mcp_staging_path(&self.data_dir, host_path).ok_or_else(|| {
            ScienceError::UnsafePath(format!("sensitive path refused: {}", host_path.display()))
        })?;
        let label_clean = label.trim().to_string();
        self.mutate_doc(doc_id, |doc| {
            if enforce_agent_perm
                && !(doc.permission.read_granted_files || doc.permission.propose_edits)
            {
                return Err(ScienceError::ApprovalRequired(
                    "Agent lacks readGrantedFiles or proposeEdits permission to attach files."
                        .into(),
                ));
            }
            let grant = NotebookFileGrant {
                grant_id: format!("grant-{}", Uuid::new_v4().simple()),
                path: safe.to_string_lossy().into_owned(),
                label: if label_clean.is_empty() {
                    safe.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file")
                        .into()
                } else {
                    label_clean
                },
                read_only: if enforce_agent_perm { true } else { read_only },
            };
            doc.file_grants.push(grant.clone());
            doc.permission.authorized_capability_fingerprint = None;
            Ok(grant)
        })
    }

    pub fn run_cells(
        &mut self,
        doc_id: &str,
        _cell_ids: Vec<String>,
        security_profile: SecurityProfile,
        offline_enforced: bool,
        enforce_agent_perm: bool,
    ) -> Result<NotebookExecutionRecord, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            if doc.trust_state == NotebookTrustLevel::SourceOnly {
                return Err(ScienceError::ApprovalRequired(
                    concat!(
                        "Untrusted SourceOnly notebook cannot run. Ask the user to click Run ",
                        "or choose a Run Mode in Inspector → Runtime.",
                    )
                    .into(),
                ));
            }
            if !trust_allows_runtime(doc.trust_state, doc.runtime_kind) {
                return Err(ScienceError::ApprovalRequired(format!(
                    "Trust {:?} forbids {:?}. Ask the user to update Run Mode in Inspector → Runtime.",
                    doc.trust_state, doc.runtime_kind
                )));
            }
            doc.network_policy
                .validate_for_profile(security_profile, offline_enforced)?;
            let fp = doc.capability_fingerprint();
            if enforce_agent_perm && !doc.permission.is_run_authorized(&fp) {
                let msg = if doc.permission.run_cells {
                    concat!(
                        "Agent run authorization was cleared after a package, file-grant, ",
                        "or runtime change. Ask the user to re-select Drive in Inspector → Agent.",
                    )
                } else {
                    "Agent lacks runCells permission. Ask the user to select Drive in Inspector → Agent."
                };
                return Err(ScienceError::ApprovalRequired(msg.into()));
            }
            if let Some(ref existing) = doc.active_run_id {
                return Err(ScienceError::InvalidState(format!(
                    "active run '{existing}' already in progress; interrupt first"
                )));
            }
            if doc.runtime_kind == NotebookRuntimeKind::Wasm {
                let src = fs::read_to_string(&doc.source_path).unwrap_or_default();
                let rep = check_wasm_compatibility(&doc.dependencies, &src);
                if !rep.compatible {
                    return Err(ScienceError::InvalidState(format!(
                        "WASM refused: {}",
                        rep.incompatible_packages.join(", ")
                    )));
                }
            }
            Ok(doc.start_run_record(Utc::now()))
        })
    }

    /// Records the start of a desktop UI-launched local marimo session so `execution_history` and
    /// boot crash recovery stay in sync with the running subprocess.
    pub fn record_local_session_started(
        &mut self,
        doc_id: &str,
        security_profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Result<NotebookExecutionRecord, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            if doc.trust_state == NotebookTrustLevel::SourceOnly {
                return Err(ScienceError::ApprovalRequired(
                    "Untrusted SourceOnly notebook cannot run.".into(),
                ));
            }
            doc.network_policy
                .validate_for_profile(security_profile, offline_enforced)?;
            let now = Utc::now();
            doc.end_active_run("superseded", now);
            Ok(doc.start_run_record(now))
        })
    }

    pub fn interrupt(&mut self, doc_id: &str) -> Result<NotebookDocument, ScienceError> {
        self.mutate_doc(doc_id, |doc| {
            doc.end_active_run("interrupted_by_user", Utc::now());
            let src = fs::read_to_string(&doc.source_path).unwrap_or_default();
            doc.source_sha256 = sha256_hex_bytes(src.as_bytes());
            Ok(doc.clone())
        })
    }

    pub fn export(
        &self,
        doc_id: &str,
        format: MarimoExportFormat,
    ) -> Result<NotebookExportOutcome, ScienceError> {
        let doc = self.get(doc_id)?;
        let src = fs::read_to_string(&doc.source_path)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let wasm_report = if format == MarimoExportFormat::WasmHtml {
            let r = check_wasm_compatibility(&doc.dependencies, &src);
            if !r.compatible {
                return Err(ScienceError::InvalidState(format!(
                    "WASM export refused: {}",
                    r.warnings.join("; ")
                )));
            }
            Some(r)
        } else {
            None
        };
        let bytes = render_export_bytes(doc, &src, format);
        let sha256 = sha256_hex_bytes(&bytes);
        let out_dir = self.data_dir.join("notebooks").join("exports");
        storage::make_owner_only_dir(&out_dir)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let suffix = match format {
            MarimoExportFormat::WasmHtml => "wasm.html",
            MarimoExportFormat::SessionSnapshot => "snapshot.json",
            _ => format.extension(),
        };
        let output_path = out_dir.join(format!("{}.{suffix}", doc.document_id));
        storage::write_owner_only_atomically(&output_path, &bytes)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        Ok(NotebookExportOutcome {
            document_id: doc.document_id.clone(),
            format,
            output_path,
            byte_len: bytes.len(),
            sha256,
            wasm_report,
        })
    }

    fn workspace_dir(&self, doc_id: &str) -> PathBuf {
        self.data_dir
            .join("notebooks")
            .join("workspaces")
            .join(doc_id)
    }
}

fn render_export_bytes(
    doc: &NotebookDocument,
    source_py: &str,
    format: MarimoExportFormat,
) -> Vec<u8> {
    match format {
        MarimoExportFormat::Script => source_py.as_bytes().to_vec(),
        MarimoExportFormat::Markdown => {
            let mut md = format!("# {}\n\n<!-- sha256={} -->\n\n", doc.title, doc.source_sha256);
            for c in &doc.cells {
                let block = if c.cell_type == NotebookCellType::Markdown { format!("{}\n\n", c.code) } else { format!("```python\n{}\n```\n\n", c.code) };
                md.push_str(&block);
            }
            md.into_bytes()
        }
        MarimoExportFormat::Html | MarimoExportFormat::WasmHtml => {
            let esc_title = escape_html(&doc.title);
            let esc_src = escape_html(source_py);
            format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>{esc_title}</title></head><body><pre><code>{esc_src}</code></pre></body></html>").into_bytes()
        }
        MarimoExportFormat::Ipynb => {
            let cells: Vec<Value> = doc.cells.iter().map(|c| json!({
                "cell_type": if c.cell_type == NotebookCellType::Markdown { "markdown" } else { "code" },
                "metadata": {},
                "source": c.code.lines().map(|l| format!("{l}\n")).collect::<Vec<_>>(),
                "outputs": []
            })).collect();
            serde_json::to_vec_pretty(&json!({"nbformat": 4, "nbformat_minor": 5, "metadata": {"cloakProvenance": doc.provenance}, "cells": cells})).unwrap_or_default()
        }
        MarimoExportFormat::SessionSnapshot => serde_json::to_vec_pretty(&json!({
            "schema": "cloak.notebook.session-snapshot.v1", "title": doc.title, "provenance": doc.provenance, "cells": doc.cells
        })).unwrap_or_default(),
        MarimoExportFormat::Pdf => {
            let safe_title = doc.title.replace(['\r', '\n'], " ");
            format!("%PDF-1.4\n% Cloak Notebook Export: {safe_title} sha256:{}\n%%EOF\n", doc.source_sha256).into_bytes()
        }
    }
}

pub fn notebook_mcp_tool_definitions() -> Vec<Value> {
    let simple: &[(&str, &str, &[&str], &[&str])] = &[
        (
            "cloak_notebook_list",
            "List Cloak marimo notebooks.",
            &[],
            &[],
        ),
        (
            "cloak_notebook_get",
            "Inspect one notebook document.",
            &["documentId"],
            &["documentId"],
        ),
        (
            "cloak_notebook_get_cells",
            "Inspect cells of a notebook.",
            &["documentId"],
            &["documentId"],
        ),
        (
            "cloak_notebook_propose_cell_edit",
            "Propose a cell diff (requires proposeEdits).",
            &["documentId", "cellId", "code", "rationale"],
            &["documentId", "cellId", "code"],
        ),
        (
            "cloak_notebook_commit_cell_edits",
            "Commit proposed cell edit (requires commitEdits).",
            &["documentId", "proposalId"],
            &["documentId", "proposalId"],
        ),
        (
            "cloak_notebook_interrupt",
            "Interrupt active notebook run.",
            &["documentId"],
            &["documentId"],
        ),
        (
            "cloak_notebook_get_outputs",
            "Inspect execution records and outputs.",
            &["documentId"],
            &["documentId"],
        ),
        (
            "cloak_notebook_add_dependency",
            "Add PEP 723 dependency (requires installPackages).",
            &["documentId", "packageSpec"],
            &["documentId", "packageSpec"],
        ),
    ];
    let mut out: Vec<Value> = simple
        .iter()
        .map(|(n, d, p, r)| mcp_tool_def(n, d, build_string_props(p), r))
        .collect();
    out.extend([
        mcp_tool_def("cloak_notebook_create", "Create a new SourceOnly marimo .py notebook.", json!({"title":{"type":"string"},"origin":{"type":"string"},"dependencies":{"type":"array","items":{"type":"string"}}}), &["title"]),
        mcp_tool_def("cloak_notebook_run_cells", "Execute approved cells (requires runCells).", json!({"documentId":{"type":"string"},"cellIds":{"type":"array","items":{"type":"string"}}}), &["documentId"]),
        mcp_tool_def("cloak_notebook_attach_file", "Grant read-only file mount (rejects symlinks & remote paths).", json!({"documentId":{"type":"string"},"sourcePath":{"type":"string"},"label":{"type":"string"},"readOnly":{"type":"boolean"}}), &["documentId", "sourcePath"]),
        mcp_tool_def("cloak_notebook_export", "Export notebook with provenance.", json!({"documentId":{"type":"string"},"format":{"type":"string","enum":["html","pdf","ipynb","script","markdown","wasmHtml","sessionSnapshot"]}}), &["documentId", "format"]),
        mcp_tool_def("cloak_notebook_publish_proposal", "Stage self-hosted marimoHub publish proposal with disclosure preview (requires publish permission; human approval required).", json!({"documentId":{"type":"string"},"hubUrl":{"type":"string"},"remoteProject":{"type":"string"},"privateTerms":{"type":"array","items":{"type":"string"}}}), &["documentId"]),
    ]);
    out
}

pub fn dispatch_notebook_mcp_tool_with_context(
    data_dir: &Path,
    name: &str,
    args: &Value,
    ctx: &NotebookMcpContext,
) -> Result<Value, (u16, &'static str, String)> {
    let err = |e: ScienceError| (e.http_status(), e.code(), e.to_string());
    let opt = |k: &str| args.get(k).and_then(Value::as_str);
    let req = |k: &str| mcp_req_str(args, k);
    let str_vec = |k: &str| -> Vec<String> {
        args.get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    NotebookService::recover_once_per_boot(data_dir).map_err(err)?;
    let mut svc = NotebookService::open_live(data_dir).map_err(err)?;
    let profile = ctx.security_profile.unwrap_or(SecurityProfile::LocalOnly);
    let offline = ctx.offline_session_enforced.unwrap_or(false);
    fn require_readable<'a>(
        svc: &'a NotebookService,
        doc_id: &str,
        msg: &str,
    ) -> Result<&'a NotebookDocument, (u16, &'static str, String)> {
        let doc = svc.get(doc_id).map_err(|e| (e.http_status(), e.code(), e.to_string()))?;
        if !doc.permission.read_source {
            return Err((403, "approval_required", msg.into()));
        }
        Ok(doc)
    }
    let out = match name {
        "cloak_notebook_list" => {
            let hub_cfg = svc.hub_config();
            let summaries: Vec<Value> = svc
                .list()
                .iter()
                .map(|d| {
                    json!({
                        "documentId": d.document_id,
                        "title": d.title,
                        "format": d.format,
                        "trustState": d.trust_state,
                        "runtimeKind": d.runtime_kind,
                        "networkPolicy": d.network_policy,
                        "provenance": d.provenance,
                        "localDocumentRevision": d.local_document_revision,
                        "cellCount": d.cells.len(),
                        "proposedEditCount": d.proposed_edits.len(),
                        "sourceReadable": d.permission.read_source,
                        "permission": d.permission,
                        "actionGraph": d.action_graph(profile, offline, &hub_cfg),
                    })
                })
                .collect();
            json!({"notebooks": summaries})
        }
        "cloak_notebook_get" => {
            let doc = require_readable(
                &svc,
                req("documentId")?,
                "Agent lacks readSource permission. Ask the user to enable Inspect, Suggest, or Drive in Inspector → Agent.",
            )?;
            let hub_cfg = svc.hub_config();
            json!({"notebook": doc, "actionGraph": doc.action_graph(profile, offline, &hub_cfg)})
        }
        "cloak_notebook_create" => {
            // MCP callers cannot forge `origin = "bio"` (reserved for UI-authored templates/workflows).
            let origin = match opt("origin").unwrap_or("library") {
                "chat" => NotebookConsumerOrigin::Chat,
                "project" => NotebookConsumerOrigin::Project,
                "work" | "bio" => NotebookConsumerOrigin::Work,
                "funds" => NotebookConsumerOrigin::Funds,
                _ => NotebookConsumerOrigin::Library,
            };
            json!({"notebook": svc.create(req("title")?, origin, str_vec("dependencies"), None).map_err(err)?})
        }
        "cloak_notebook_get_cells" => {
            let doc = require_readable(&svc, req("documentId")?, "Agent lacks readSource permission.")?;
            json!({"cells": doc.cells})
        }
        "cloak_notebook_propose_cell_edit" => {
            json!({"proposal": svc.propose_cell_edit(req("documentId")?, req("cellId")?, req("code")?, opt("rationale").unwrap_or("Agent edit proposal"), ctx.caller_label.as_deref().unwrap_or("mcp-agent"), true).map_err(err)?})
        }
        "cloak_notebook_commit_cell_edits" => {
            json!({"notebook": svc.commit_cell_edits(req("documentId")?, req("proposalId")?, true).map_err(err)?})
        }
        "cloak_notebook_run_cells" => {
            json!({"execution": svc.run_cells(req("documentId")?, str_vec("cellIds"), profile, offline, true).map_err(err)?})
        }
        "cloak_notebook_interrupt" => {
            json!({"notebook": svc.interrupt(req("documentId")?).map_err(err)?})
        }
        "cloak_notebook_get_outputs" => {
            let doc = require_readable(&svc, req("documentId")?, "Agent lacks readSource permission.")?;
            json!({"documentId": doc.document_id, "dirtyTransientOutputsLost": doc.dirty_transient_outputs_lost, "executions": doc.execution_history, "cells": doc.cells})
        }
        "cloak_notebook_add_dependency" => {
            json!({"notebook": svc.add_dependency(req("documentId")?, req("packageSpec")?, true).map_err(err)?})
        }
        "cloak_notebook_attach_file" => {
            let read_only = args
                .get("readOnly")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            json!({"grant": svc.attach_file(req("documentId")?, Path::new(req("sourcePath")?), opt("label").unwrap_or(""), read_only, ctx.is_remote, true).map_err(err)?})
        }
        "cloak_notebook_export" => {
            let doc_id = req("documentId")?;
            let _ = require_readable(&svc, doc_id, "Agent lacks readSource permission.")?;
            let fmt = MarimoExportFormat::parse(req("format")?).map_err(err)?;
            json!({"export": svc.export(doc_id, fmt).map_err(err)?})
        }
        "cloak_notebook_publish_proposal" => {
            let doc_id = req("documentId")?;
            let mut terms = str_vec("privateTerms");
            extend_unique_terms(&mut terms, &ctx.private_terms);
            let actor = ctx.caller_label.as_deref().unwrap_or("mcp-agent");
            let prop = svc
                .propose_publish(
                    doc_id,
                    opt("hubUrl"),
                    opt("remoteProject"),
                    actor,
                    &terms,
                    &ctx.private_corpus,
                    profile,
                    offline,
                    true,
                )
                .map_err(err)?;
            json!({"proposal": prop})
        }
        _ => {
            return Err((
                400,
                "unknown_tool",
                format!("Unknown notebook MCP tool '{name}'"),
            ));
        }
    };
    Ok(sanitize_mcp_json(out))
}

pub fn dispatch_notebooks_action(
    data_dir: &Path,
    op: &str,
    params: &Value,
    policy: &ScienceActionPolicy,
) -> Result<Value, ScienceError> {
    let profile = policy.security_profile;
    let offline = policy.offline_session_enforced;
    let _ = NotebookService::recover_once_per_boot(data_dir);
    let svc = || NotebookService::open_live(data_dir);
    let doc_id = || action_req_str(params, "documentId");
    let bool_param = |k: &str, def: bool| params.get(k).and_then(Value::as_bool).unwrap_or(def);
    let merged_terms = || {
        let mut out = policy.private_terms.clone();
        extend_unique_terms(&mut out, action_str_vec(params, "privateTerms"));
        out
    };
    match op {
        "notebooks.snapshot" => action_json_val(svc()?.snapshot()),
        "notebooks.templates" => Ok(json!({ "templates": notebook_template_catalog() })),
        "notebooks.create_from_template" => {
            let kind = NotebookTemplateKind::parse(action_req_str(params, "templateId")?)
                .ok_or_else(|| {
                    ScienceError::InvalidState("unsupported notebook templateId".into())
                })?;
            action_json_val(svc()?.create_from_template(kind, action_opt_str(params, "title"))?)
        }
        "notebooks.create" => action_json_val(
            svc()?.create(
                action_req_str(params, "title")?,
                params
                    .get("origin")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                action_str_vec(params, "dependencies"),
                None,
            )?,
        ),
        "notebooks.create_bio_analysis" => action_json_val(svc()?.create_bio_analysis(
            action_req_str(params, "title")?,
            action_opt_str(params, "contextSummary").unwrap_or("Bio/Molecule synthesis."),
            action_str_vec(params, "citations"),
        )?),
        "notebooks.create_bioemu2_analysis" => {
            let mut s = svc()?;
            let pdb_opt = action_opt_str(params, "pdbPath").map(PathBuf::from);
            if let Some(ref pdb) = pdb_opt {
                reject_any_symlink_in_path(pdb)?;
                if is_safe_mcp_staging_path(data_dir, pdb).is_none() {
                    return Err(ScienceError::UnsafePath(format!(
                        "sensitive path refused: {}",
                        pdb.display()
                    )));
                }
            }
            let doc = s.create_bioemu2_analysis(action_opt_str(params, "title"))?;
            if let Some(ref pdb) = pdb_opt {
                s.attach_file(
                    &doc.document_id,
                    pdb,
                    action_opt_str(params, "pdbLabel").unwrap_or("BioEmu2 PDB"),
                    true,
                    false,
                    false,
                )?;
                action_json_val(s.get(&doc.document_id)?.clone())
            } else {
                action_json_val(doc)
            }
        }
        "notebooks.import_ipynb" => action_json_val(svc()?.import_ipynb(
            action_req_str(params, "title")?,
            action_req_str(params, "ipynbJson")?.as_bytes(),
        )?),
        "notebooks.import_py" => action_json_val(svc()?.import_python_script(
            action_req_str(params, "title")?,
            action_req_str(params, "pythonSource")?.as_bytes(),
        )?),
        "notebooks.safe_source_probe" => {
            let cap = params
                .get("maxBytes")
                .and_then(Value::as_u64)
                .unwrap_or(16_384) as usize;
            Ok(json!({ "text": svc()?.read_source_for_probe(doc_id()?, cap)? }))
        }
        "notebooks.hub_configure" => {
            let ttl = params
                .get("tokenTtlSecs")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(MAX_HUB_EXTERNAL_JWT_TTL_SECS);
            action_json_val(svc()?.configure_hub(
                action_req_str(params, "hubUrl")?,
                action_opt_str(params, "defaultProject").unwrap_or("default"),
                ttl,
                action_opt_str(params, "token"),
            )?)
        }
        "notebooks.hub_clear_token" => action_json_val(svc()?.clear_hub_token()?),
        "notebooks.hub_preview_publish" => {
            let terms = merged_terms();
            let corpus = action_private_corpus(params, policy);
            action_json_val(svc()?.preview_hub_publish(
                doc_id()?,
                action_opt_str(params, "hubUrl"),
                action_opt_str(params, "remoteProject"),
                &terms,
                &corpus,
                profile,
                offline,
            )?)
        }
        "notebooks.hub_check_conflict" => {
            let lock: Option<HubExclusiveEditorLock> = params
                .get("exclusiveLock")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            action_json_val(svc()?.check_hub_sync_conflict(
                doc_id()?,
                action_opt_str(params, "liveRemoteEtag"),
                bool_param("localDirty", true),
                lock.as_ref(),
            )?)
        }
        "notebooks.hub_propose_publish" => {
            let terms = merged_terms();
            let corpus = action_private_corpus(params, policy);
            action_json_val(svc()?.propose_publish_with_expected_sha(
                doc_id()?,
                action_opt_str(params, "hubUrl"),
                action_opt_str(params, "remoteProject"),
                action_opt_str(params, "proposedBy").unwrap_or("Cloak User"),
                &terms,
                &corpus,
                profile,
                offline,
                false,
                action_opt_str(params, "expectedPayloadSha256"),
            )?)
        }
        "notebooks.hub_approve_publish" => {
            let lock: Option<HubExclusiveEditorLock> = params
                .get("exclusiveLock")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let terms = merged_terms();
            let corpus = action_private_corpus(params, policy);
            action_json_val(svc()?.approve_publish_proposal(
                doc_id()?,
                action_req_str(params, "proposalId")?,
                action_req_str(params, "expectedPayloadSha256")?,
                action_opt_str(params, "liveRemoteEtag"),
                lock.as_ref(),
                &terms,
                &corpus,
                profile,
                offline,
            )?)
        }
        "notebooks.hub_dismiss_publish" => action_json_val(
            svc()?.dismiss_publish_proposal(doc_id()?, action_req_str(params, "proposalId")?)?,
        ),
        "notebooks.set_trust_and_runtime" => action_json_val(
            svc()?.set_trust_and_runtime(
                doc_id()?,
                params
                    .get("trustState")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                params
                    .get("runtimeKind")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                params
                    .get("networkPolicy")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                profile,
                offline,
            )?,
        ),
        "notebooks.set_agent_permission" => {
            let perm: NotebookPermission = params
                .get("permission")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .ok_or_else(|| ScienceError::InvalidState("permission is required".into()))?;
            action_json_val(svc()?.set_agent_permission(doc_id()?, perm)?)
        }
        "notebooks.prepare_launch" => {
            let port = params.get("port").and_then(Value::as_u64).unwrap_or(27180) as u16;
            action_json_val(svc()?.prepare_launch_spec(
                doc_id()?,
                profile,
                offline,
                port,
                bool_param("readOnlyApp", false),
            )?)
        }
        "notebooks.record_session_start" => {
            action_json_val(svc()?.record_local_session_started(doc_id()?, profile, offline)?)
        }
        "notebooks.add_dependency" => action_json_val(svc()?.add_dependency(
            doc_id()?,
            action_req_str(params, "packageSpec")?,
            false,
        )?),
        "notebooks.propose_edit" => action_json_val(svc()?.propose_cell_edit(
            doc_id()?,
            action_req_str(params, "cellId")?,
            action_req_str(params, "code")?,
            action_opt_str(params, "rationale").unwrap_or("Proposed cell update"),
            action_opt_str(params, "proposedBy").unwrap_or("claude-code"),
            false,
        )?),
        "notebooks.commit_edit" => action_json_val(svc()?.commit_cell_edits(
            doc_id()?,
            action_req_str(params, "proposalId")?,
            false,
        )?),
        "notebooks.commit_all_edits" => action_json_val(svc()?.commit_all_cell_edits(doc_id()?)?),
        "notebooks.dismiss_edit" => action_json_val(
            svc()?.dismiss_cell_edit(doc_id()?, action_req_str(params, "proposalId")?)?,
        ),
        "notebooks.dismiss_all_edits" => action_json_val(svc()?.dismiss_all_cell_edits(doc_id()?)?),
        "notebooks.attach_file" => action_json_val(svc()?.attach_file(
            doc_id()?,
            Path::new(action_req_str(params, "sourcePath")?),
            action_opt_str(params, "label").unwrap_or(""),
            bool_param("readOnly", true),
            false,
            false,
        )?),
        "notebooks.interrupt" => action_json_val(svc()?.interrupt(doc_id()?)?),
        "notebooks.export" => {
            let fmt = MarimoExportFormat::parse(action_req_str(params, "format")?)?;
            action_json_val(svc()?.export(doc_id()?, fmt)?)
        }
        "notebooks.check_wasm" => {
            let s = svc()?;
            let doc = s.get(doc_id()?)?;
            let src = fs::read_to_string(&doc.source_path).unwrap_or_default();
            action_json_val(check_wasm_compatibility(&doc.dependencies, &src))
        }
        "notebooks.mcp_tools" => Ok(json!({ "tools": notebook_mcp_tool_definitions() })),
        _ => Err(ScienceError::InvalidState(format!(
            "unsupported notebooks op: {op}"
        ))),
    }
}
