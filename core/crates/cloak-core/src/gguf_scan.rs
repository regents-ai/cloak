//! Model Check: a warning-only scan of an imported GGUF file's chat control-token rows.
//! It reads only those rows (seek + read) and a determined editor can evade it; catalogue fingerprints are the defence.
//! Type ids follow ggml.h, block layouts ggml-common.h, decoders ggml-quants.c `dequantize_row_*`, file layout gguf.cpp.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use serde::{Deserialize, Serialize};
use crate::gguf::{GgufError, MAX_KV_COUNT, read_bounded_string, read_u32, read_u64, skip_value};

/// Most tensors a header may list.
const MAX_TENSORS: u64 = 1 << 16;
/// Most tokens a vocabulary may list.
const MAX_TOKENS: u64 = 1 << 20;
/// Longer token texts are kept empty: no chat control token is this long.
const MAX_TOKEN_TEXT: usize = 128;
/// Longest chat template read.
const MAX_TEMPLATE_BYTES: u64 = 1 << 20;
/// Longest tensor name (llama.cpp's GGML_MAX_NAME is 64 bytes with the terminator).
const MAX_TENSOR_NAME: u64 = 63;
/// Longest row, in weights, the scan decodes.
const MAX_ROW_LEN: u64 = 1 << 16;
/// Fewest chat control tokens the row checks need.
const MIN_CONTROL_TOKENS: usize = 3;
/// Most chat control tokens the row checks compare.
const MAX_CONTROL_TOKENS: usize = 256;
/// Shortest token text counted as a chat control token.
const MIN_CONTROL_TEXT: usize = 3;
/// Control tokens from pretraining, not turn or tool markers.
const PRETRAINING_MARKERS: &[&str] = &["<|endoftext|>", "<|end_of_text|>", "<|begin_of_text|>", "<|startoftext|>", "<s>", "</s>", "<unk>", "<pad>", "<bos>", "<eos>"];
/// Placeholders a template writes where a picture, clip or sound goes (matched in lowercase); a text model's rows for them
/// are often untrained, so they are not siblings of the turn and tool markers.
const MEDIA_WORDS: &[&str] = &["image", "img", "vision", "video", "audio"];
/// Vocabulary words a grafted marker would imitate; each spelling is compared once.
const ROLE_WORDS: &[&str] = &["system", "user", "assistant", "tool"];
/// A marker's head-row norm above this multiple of its siblings' median norm is a finding.
const NORM_FOLD_HIGH: f64 = 1.75;
/// A marker's head-row norm below this multiple of its siblings' median norm is a finding.
const NORM_FOLD_LOW: f64 = 0.57;
/// A marker whose median cosine to its siblings is at or below this is a finding...
const SIGN_FLIP_COSINE: f64 = -0.2;
/// ...when its siblings' median cosine among themselves is at or above this.
const SIGN_FLIP_PEERS: f64 = 0.2;
/// Shortest Q6_K head row the scale-spike check reads.
const SPIKE_MIN_ROW: u64 = 512;
/// Most ordinary rows sampled, evenly spaced, for the scale-spike background.
const SPIKE_SAMPLE_ROWS: usize = 2048;
/// Background percentile (nearest rank) of the max/median super-block scale ratio.
const SPIKE_PERCENTILE: f64 = 0.995;
/// A marker row whose ratio exceeds this multiple of the background percentile is a finding.
const SPIKE_FACTOR: f64 = 2.0;
/// Largest-magnitude coordinates compared by the graft check.
const GRAFT_TOP: usize = 256;
/// A marker/role-word cosine over those coordinates above this is a finding.
const GRAFT_COSINE: f64 = 0.75;
const HEAD: &str = "output.weight";
const EMBD: &str = "token_embd.weight";
const TOKEN_NORMAL: i32 = 1;
const TOKEN_CONTROL: i32 = 3;
const TOKEN_USER_DEFINED: i32 = 4;
const F32: u32 = 0;
const F16: u32 = 1;
const Q8_0: u32 = 8;
const Q4_K: u32 = 12;
const Q5_K: u32 = 13;
const Q6_K: u32 = 14;
const BF16: u32 = 30;
const GGML_TYPE_NAMES: [&str; 44] = ["F32", "F16", "Q4_0", "Q4_1", "", "", "Q5_0", "Q5_1", "Q8_0", "Q8_1", "Q2_K", "Q3_K", "Q4_K", "Q5_K", "Q6_K", "Q8_K",
    "IQ2_XXS", "IQ2_XS", "IQ3_XXS", "IQ1_S", "IQ4_NL", "IQ3_S", "IQ2_S", "IQ4_XS", "I8", "I16", "I32", "I64", "F64", "IQ1_M", "BF16", "", "", "", "TQ1_0", "TQ2_0",
    "", "", "", "MXFP4", "NVFP4", "Q1_0", "Q2_0", "F8_E4M3"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanCheckId { SiblingNorm, SignFlip, ScaleSpike, EmbeddingGraft }

impl ScanCheckId {
    pub const fn label(self) -> &'static str {
        match self { Self::SiblingNorm => "Sibling norm", Self::SignFlip => "Sign flip", Self::ScaleSpike => "Scale spike", Self::EmbeddingGraft => "Embedding graft" }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ScanOutcome { Ran { observed: BTreeMap<String, f64> }, NotRun { reason: String } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCheck { pub id: ScanCheckId, pub tensor: Option<String>, #[serde(flatten)] pub outcome: ScanOutcome }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFinding { pub check: ScanCheckId, pub token: String, pub paired_with: Option<String>, pub tensor: String, pub measured: f64, pub limit: f64 }

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GgufScanReport { pub control_tokens: Vec<String>, pub checks: Vec<ScanCheck>, pub findings: Vec<ScanFinding> }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelCheckState { Verified, Unsigned, Flagged }

impl ModelCheckState {
    pub const fn label(self) -> &'static str { match self { Self::Verified => "Verified", Self::Unsigned => "Unsigned", Self::Flagged => "Flagged" } }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCheck { pub state: ModelCheckState, pub sha256: String, pub checks: Vec<ScanCheck>, pub findings: Vec<ScanFinding>, pub summary: String }

/// Verified when `sha256` is a trusted fingerprint (the file is not opened); otherwise scans and reports Unsigned or Flagged.
pub fn check_gguf_model(path: &Path, sha256: &str, trusted: &BTreeSet<String>) -> Result<ModelCheck, GgufError> {
    if trusted.contains(sha256) {
        let summary = "Matches a fingerprint in Cloak's catalogue.".into();
        return Ok(ModelCheck { state: ModelCheckState::Verified, sha256: sha256.into(), checks: Vec::new(), findings: Vec::new(), summary });
    }
    let scan = scan_gguf_control_tokens(path)?;
    let ran = scan.checks.iter().any(|c| matches!(c.outcome, ScanOutcome::Ran { .. }));
    let (state, summary) = match (scan.findings.is_empty(), ran) {
        (false, _) => (ModelCheckState::Flagged, "Turn markers look unusual. Compare the file's fingerprint with the publisher's before use."),
        (true, true) => (ModelCheckState::Unsigned, "No known fingerprint. The scan found nothing unusual."),
        (true, false) => (ModelCheckState::Unsigned, "No known fingerprint. This file could not be scanned."),
    };
    Ok(ModelCheck { state, sha256: sha256.into(), checks: scan.checks, findings: scan.findings, summary: summary.into() })
}

/// Reads the header, then only the head and embedding rows of the chat control tokens, and runs the four checks.
pub fn scan_gguf_control_tokens(path: &Path) -> Result<GgufScanReport, GgufError> {
    let mut f = File::open(path)?;
    let file_len = f.metadata()?.len();
    let h = read_header(&mut BufReader::new(&mut f), &[HEAD, EMBD])?;
    for t in h.tensors.values() { check_bounds(t, h.data_start, file_len)?; }
    let mut rep = GgufScanReport::default();
    let (tokens, types, controls) = match control_tokens(&h) {
        Ok(v) => v,
        Err((found, reason)) => {
            rep.control_tokens = found;
            for id in [ScanCheckId::SiblingNorm, ScanCheckId::SignFlip, ScanCheckId::ScaleSpike, ScanCheckId::EmbeddingGraft] { rep.skip(id, None, &reason); }
            return Ok(rep);
        }
    };
    rep.control_tokens = controls.iter().map(|&i| tokens[i].clone()).collect();
    let n_tokens = tokens.len() as u64;
    let head_name = if h.tensors.contains_key(HEAD) { HEAD } else { EMBD };
    match table(&h, head_name, n_tokens) {
        Ok(t) => {
            let raw = controls.iter().map(|&i| read_raw(&mut f, &t, i as u64)).collect::<io::Result<Vec<_>>>()?;
            let rows: Vec<Vec<f32>> = raw.iter().map(|r| decode(&t, r)).collect();
            rep.add(ScanCheckId::SiblingNorm, t.name, tokens, &controls, sibling_norm(&rows));
            rep.add(ScanCheckId::SignFlip, t.name, tokens, &controls, sign_flip(&rows));
            let ordinary: Vec<usize> = (0..tokens.len()).filter(|&i| types[i] == TOKEN_NORMAL).collect();
            let skip = if t.ty != Q6_K { Some(format!("{} weights are stored as {}; this check reads Q6_K only.", t.name, type_name(t.ty))) }
                else if (t.cols as u64) < SPIKE_MIN_ROW { Some(format!("{} rows of {} weights are shorter than {SPIKE_MIN_ROW}.", t.name, t.cols)) }
                else if ordinary.is_empty() { Some("The vocabulary has no ordinary tokens to compare with.".into()) } else { None };
            match skip {
                Some(reason) => rep.skip(ScanCheckId::ScaleSpike, Some(t.name), &reason),
                None => {
                    let n = ordinary.len().min(SPIKE_SAMPLE_ROWS);
                    let background = (0..n).map(|k| read_raw(&mut f, &t, ordinary[k * ordinary.len() / n] as u64).map(|r| spike_ratio(&r))).collect::<io::Result<Vec<_>>>()?;
                    rep.add(ScanCheckId::ScaleSpike, t.name, tokens, &controls, scale_spike(&raw, background));
                }
            }
        }
        Err(reason) => for id in [ScanCheckId::SiblingNorm, ScanCheckId::SignFlip, ScanCheckId::ScaleSpike] { rep.skip(id, Some(head_name), &reason); },
    }
    let mut seen = BTreeSet::new();
    let roles: Vec<usize> = (0..tokens.len()).filter(|&i| types[i] == TOKEN_NORMAL && is_role_word(&tokens[i]) && seen.insert(tokens[i].as_str())).collect();
    match table(&h, EMBD, n_tokens) {
        Ok(_) if roles.is_empty() => rep.skip(ScanCheckId::EmbeddingGraft, Some(EMBD), "The vocabulary has no role words (system, user, assistant, tool)."),
        Ok(t) => {
            let mut row = |i: usize| read_raw(&mut f, &t, i as u64).map(|r| decode(&t, &r));
            let marks = controls.iter().map(|&i| row(i)).collect::<io::Result<Vec<_>>>()?;
            let words = roles.iter().map(|&i| row(i)).collect::<io::Result<Vec<_>>>()?;
            rep.add(ScanCheckId::EmbeddingGraft, t.name, tokens, &controls, graft(&marks, &words, &roles));
        }
        Err(reason) => rep.skip(ScanCheckId::EmbeddingGraft, Some(EMBD), &reason),
    }
    Ok(rep)
}

/// A finding before naming: index into the control tokens, optional paired vocabulary id, measured value, limit.
struct Hit { mark: usize, with: Option<usize>, measured: f64, limit: f64 }
type CheckResult = (Vec<(&'static str, f64)>, Vec<Hit>);

impl GgufScanReport {
    fn skip(&mut self, id: ScanCheckId, tensor: Option<&str>, reason: &str) {
        self.checks.push(ScanCheck { id, tensor: tensor.map(Into::into), outcome: ScanOutcome::NotRun { reason: reason.into() } });
    }

    fn add(&mut self, id: ScanCheckId, tensor: &str, tokens: &[String], controls: &[usize], (observed, hits): CheckResult) {
        let observed = observed.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        self.checks.push(ScanCheck { id, tensor: Some(tensor.into()), outcome: ScanOutcome::Ran { observed } });
        self.findings.extend(hits.into_iter().map(|h| ScanFinding { check: id, token: tokens[controls[h.mark]].clone(),
            paired_with: h.with.map(|w| tokens[w].clone()), tensor: tensor.into(), measured: h.measured, limit: h.limit }));
    }
}

fn sibling_norm(rows: &[Vec<f32>]) -> CheckResult {
    let norms: Vec<f64> = rows.iter().map(|r| cosine_parts(r.iter().map(|&x| (x, x))).0.sqrt()).collect();
    let folds: Vec<f64> = (0..norms.len()).map(|i| norms[i] / median(without(&norms, i))).collect();
    let hits = folds.iter().enumerate().filter_map(|(i, &fold)| {
        let limit = if fold > NORM_FOLD_HIGH { NORM_FOLD_HIGH } else if fold < NORM_FOLD_LOW { NORM_FOLD_LOW } else { return None };
        Some(Hit { mark: i, with: None, measured: fold, limit })
    }).collect();
    (vec![("maxFold", folds.iter().copied().fold(f64::MIN, f64::max)), ("minFold", folds.iter().copied().fold(f64::MAX, f64::min))], hits)
}

fn sign_flip(rows: &[Vec<f32>]) -> CheckResult {
    let n = rows.len();
    let cos: Vec<Vec<f64>> = rows.iter().map(|a| rows.iter().map(|b| cosine(a.iter().copied().zip(b.iter().copied()))).collect()).collect();
    let (mut hits, mut lowest) = (Vec::new(), (f64::MAX, f64::NAN));
    for i in 0..n {
        let c = median(without(&cos[i], i));
        let peers = median((0..n).filter(|&j| j != i).flat_map(|j| (j + 1..n).filter(|&k| k != i).map(move |k| (j, k))).map(|(j, k)| cos[j][k]).collect());
        if c < lowest.0 { lowest = (c, peers); }
        if c <= SIGN_FLIP_COSINE && peers >= SIGN_FLIP_PEERS { hits.push(Hit { mark: i, with: None, measured: c, limit: SIGN_FLIP_COSINE }); }
    }
    (vec![("lowestCosine", lowest.0), ("peersAtLowest", lowest.1)], hits)
}

fn scale_spike(raw: &[Vec<u8>], background: Vec<f64>) -> CheckResult {
    let mut sorted = background;
    sorted.sort_by(f64::total_cmp);
    let rank = ((SPIKE_PERCENTILE * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    let limit = SPIKE_FACTOR * sorted[rank - 1];
    let ratios: Vec<f64> = raw.iter().map(|r| spike_ratio(r)).collect();
    let hits = ratios.iter().enumerate().filter(|&(_, &r)| r > limit).map(|(i, &r)| Hit { mark: i, with: None, measured: r, limit }).collect();
    (vec![("maxRatio", ratios.iter().copied().fold(f64::MIN, f64::max)), ("background", sorted[rank - 1]), ("limit", limit)], hits)
}

/// Max over median of a Q6_K row's super-block scales `d` (the last two bytes of each 210-byte block).
fn spike_ratio(raw: &[u8]) -> f64 {
    let d: Vec<f64> = raw.chunks_exact(210).map(|b| f64::from(f16(&b[208..]).abs())).collect();
    d.iter().copied().fold(0.0, f64::max) / median(d)
}

fn graft(marks: &[Vec<f32>], words: &[Vec<f32>], word_ids: &[usize]) -> CheckResult {
    let (mut hits, mut max) = (Vec::new(), f64::MIN);
    for (i, a) in marks.iter().enumerate() {
        for (w, b) in words.iter().enumerate() {
            let on = |idx: Vec<usize>| cosine(idx.into_iter().map(|k| (a[k], b[k])));
            let g = on(top(a)).max(on(top(b)));
            max = max.max(g);
            if g > GRAFT_COSINE { hits.push(Hit { mark: i, with: Some(word_ids[w]), measured: g, limit: GRAFT_COSINE }); }
        }
    }
    (vec![("maxGraft", max)], hits)
}

/// Indices of the `GRAFT_TOP` largest-magnitude coordinates (all of them for shorter rows).
fn top(v: &[f32]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    if v.len() > GRAFT_TOP {
        idx.select_nth_unstable_by(GRAFT_TOP - 1, |&i, &j| v[j].abs().total_cmp(&v[i].abs()));
        idx.truncate(GRAFT_TOP);
    }
    idx
}

/// (sum a·a, sum a·b, sum b·b) in f64.
fn cosine_parts(pairs: impl Iterator<Item = (f32, f32)>) -> (f64, f64, f64) {
    pairs.fold((0.0, 0.0, 0.0), |(aa, ab, bb), (a, b)| { let (a, b) = (f64::from(a), f64::from(b)); (aa + a * a, ab + a * b, bb + b * b) })
}

/// Cosine similarity; a zero vector has no direction and scores 0.
fn cosine(pairs: impl Iterator<Item = (f32, f32)>) -> f64 {
    let (aa, ab, bb) = cosine_parts(pairs);
    if aa == 0.0 || bb == 0.0 { 0.0 } else { ab / (aa.sqrt() * bb.sqrt()) }
}

fn without(v: &[f64], i: usize) -> Vec<f64> { v.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, &x)| x).collect() }

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    match v.len() { 0 => f64::NAN, n if n % 2 == 1 => v[n / 2], n => (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn is_role_word(text: &str) -> bool {
    let word = text.strip_prefix('Ġ').or_else(|| text.strip_prefix('▁')).or_else(|| text.strip_prefix(' ')).unwrap_or(text);
    ROLE_WORDS.contains(&word)
}

type Vocab<'a> = (&'a [String], &'a [i32], Vec<usize>);

/// Control or user-defined tokens of 3+ bytes named in the chat template, minus pretraining markers and media placeholders;
/// or why the row checks cannot run.
fn control_tokens(h: &Header) -> Result<Vocab<'_>, (Vec<String>, String)> {
    let none = |why: &str| (Vec::new(), why.to_string());
    let tokens = h.tokens.as_deref().ok_or_else(|| none("The file has no token list."))?;
    let types = h.types.as_deref().filter(|t| t.len() == tokens.len()).ok_or_else(|| none("The file has no token type for each token."))?;
    let template = h.template.as_deref().ok_or_else(|| none("The file has no chat template."))?;
    let controls: Vec<usize> = (0..tokens.len()).filter(|&i| matches!(types[i], TOKEN_CONTROL | TOKEN_USER_DEFINED) && tokens[i].len() >= MIN_CONTROL_TEXT
        && template.contains(tokens[i].as_str()) && !PRETRAINING_MARKERS.contains(&tokens[i].as_str())
        && !MEDIA_WORDS.iter().any(|w| tokens[i].to_ascii_lowercase().contains(w))).collect();
    let found = || controls.iter().map(|&i| tokens[i].clone()).collect();
    match controls.len() {
        n if n < MIN_CONTROL_TOKENS => Err((found(), format!("The chat template names {n} turn markers; the checks need {MIN_CONTROL_TOKENS}."))),
        n if n > MAX_CONTROL_TOKENS => Err((found(), format!("The chat template names {n} turn markers; the checks compare at most {MAX_CONTROL_TOKENS}."))),
        _ => Ok((tokens, types, controls)),
    }
}

#[derive(Default)]
struct Header { tokens: Option<Vec<String>>, types: Option<Vec<i32>>, template: Option<String>, tensors: BTreeMap<String, Tensor>, data_start: u64 }
struct Tensor { ty: u32, ne: [u64; 4], offset: u64 }
/// A readable 2-D table: rows start at `start`, each `row_bytes` long, decoded block by block.
struct Table { name: &'static str, ty: u32, cols: usize, row_bytes: u64, block_bytes: usize, start: u64 }

fn bad(msg: impl Into<String>) -> GgufError { GgufError::Malformed(msg.into()) }

fn type_name(ty: u32) -> String {
    GGML_TYPE_NAMES.get(ty as usize).filter(|n| !n.is_empty()).map_or_else(|| format!("type {ty}"), |n| (*n).into())
}

/// (weights per block, bytes per block) for the formats the scan decodes (gguf-py GGML_QUANT_SIZES).
fn block_shape(ty: u32) -> Option<(u64, u64)> {
    match ty { F32 => Some((1, 4)), F16 | BF16 => Some((1, 2)), Q8_0 => Some((32, 34)), Q4_K => Some((256, 144)), Q5_K => Some((256, 176)), Q6_K => Some((256, 210)), _ => None }
}

/// gguf.cpp `gguf_init_from_file_impl`: header, key/value pairs, tensor infos, aligned data section. Keeps only `wanted` tensors.
fn read_header<R: Read + Seek>(r: &mut R, wanted: &[&str]) -> Result<Header, GgufError> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" { return Err(GgufError::InvalidMagic); }
    let version = read_u32(r)?;
    if !matches!(version, 2 | 3) { return Err(GgufError::UnsupportedVersion(version)); }
    let (n_tensors, n_kv) = (read_u64(r)?, read_u64(r)?);
    if n_tensors > MAX_TENSORS || n_kv > MAX_KV_COUNT { return Err(bad(format!("{n_tensors} tensors and {n_kv} keys exceed the scan's limits"))); }
    let (mut h, mut alignment) = (Header::default(), 32u64);
    for _ in 0..n_kv {
        let key = read_bounded_string(r, 512)?;
        match (key.as_str(), read_u32(r)?) {
            ("tokenizer.ggml.tokens", 9) => h.tokens = Some(read_array(r, 8, |r| read_bounded_string(r, MAX_TOKEN_TEXT))?),
            ("tokenizer.ggml.token_type", 9) => h.types = Some(read_array(r, 5, |r| Ok(read_u32(r)? as i32))?),
            ("tokenizer.chat_template", 8) => h.template = Some(read_capped_string(r, MAX_TEMPLATE_BYTES)?),
            ("general.alignment", 4) => alignment = u64::from(read_u32(r)?),
            (_, vt) => skip_value(r, vt, 0)?,
        }
    }
    if !alignment.is_power_of_two() { return Err(bad(format!("alignment {alignment} is not a power of two"))); }
    for _ in 0..n_tensors {
        let name = read_capped_string(r, MAX_TENSOR_NAME)?;
        let n_dims = read_u32(r)?;
        if n_dims > 4 { return Err(bad(format!("tensor {name} has {n_dims} dimensions"))); }
        let mut ne = [1u64; 4];
        for d in ne.iter_mut().take(n_dims as usize) { *d = read_u64(r)?; }
        let (ty, offset) = (read_u32(r)?, read_u64(r)?);
        if wanted.contains(&name.as_str()) { h.tensors.insert(name, Tensor { ty, ne, offset }); }
    }
    h.data_start = r.stream_position()?.checked_next_multiple_of(alignment).ok_or_else(|| bad("data section offset overflows"))?;
    Ok(h)
}

fn read_array<R: Read + Seek, T>(r: &mut R, want: u32, mut item: impl FnMut(&mut R) -> Result<T, GgufError>) -> Result<Vec<T>, GgufError> {
    let (et, n) = (read_u32(r)?, read_u64(r)?);
    if et != want || n > MAX_TOKENS { return Err(bad(format!("vocabulary array of type {et} with {n} items"))); }
    let mut out = Vec::new();
    for _ in 0..n { out.push(item(r)?); }
    Ok(out)
}

fn read_capped_string<R: Read>(r: &mut R, cap: u64) -> Result<String, GgufError> {
    let len = read_u64(r)?;
    if len > cap { return Err(bad(format!("a {len}-byte string exceeds the scan's {cap}-byte limit"))); }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// A kept tensor whose shape overflows, or whose decodable data runs past the end of the file, makes the file malformed.
fn check_bounds(t: &Tensor, data_start: u64, file_len: u64) -> Result<(), GgufError> {
    let elems = t.ne.iter().try_fold(1u64, |a, &n| a.checked_mul(n)).filter(|&n| n <= i64::MAX as u64).ok_or_else(|| bad("tensor shape overflows"))?;
    let Some((blk, bytes)) = block_shape(t.ty).filter(|&(blk, _)| t.ne[0] % blk == 0) else { return Ok(()) };
    let end = (elems / blk).checked_mul(bytes).and_then(|n| n.checked_add(t.offset)).and_then(|n| n.checked_add(data_start));
    if matches!(end, Some(e) if e <= file_len) { Ok(()) } else { Err(bad("tensor data runs past the end of the file")) }
}

/// The tensor as a table with one row per token, or why it cannot be read.
fn table(h: &Header, name: &'static str, n_tokens: u64) -> Result<Table, String> {
    let t = h.tensors.get(name).ok_or_else(|| format!("The file has no {name} tensor."))?;
    let (blk, bytes) = block_shape(t.ty).ok_or_else(|| format!("{name} weights are stored as {}, which the scan does not read.", type_name(t.ty)))?;
    if t.ne[0] % blk != 0 { return Err(format!("{name} rows of {} weights are not whole {}-weight {} blocks.", t.ne[0], blk, type_name(t.ty))); }
    if t.ne[0] == 0 || t.ne[0] > MAX_ROW_LEN || t.ne[1] < n_tokens || t.ne[2] != 1 || t.ne[3] != 1 {
        return Err(format!("{name} is not a table of at most {MAX_ROW_LEN} weights per row with a row for each of {n_tokens} tokens."));
    }
    Ok(Table { name, ty: t.ty, cols: t.ne[0] as usize, row_bytes: t.ne[0] / blk * bytes, block_bytes: bytes as usize, start: h.data_start + t.offset })
}

fn read_raw(f: &mut File, t: &Table, row: u64) -> io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(t.start + row * t.row_bytes))?;
    let mut buf = vec![0u8; t.row_bytes as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn decode(t: &Table, raw: &[u8]) -> Vec<f32> {
    let mut y = Vec::with_capacity(t.cols);
    for b in raw.chunks_exact(t.block_bytes) { decode_block(t.ty, b, &mut y); }
    y
}

fn f16(b: &[u8]) -> f32 { half_to_f32(u16::from_le_bytes([b[0], b[1]])) }

/// IEEE 754 binary16 to f32, exactly.
fn half_to_f32(h: u16) -> f32 {
    let (exp, man) = ((h >> 10) & 0x1f, f32::from(h & 0x3ff));
    let mag = match exp { 0 => man * 2f32.powi(-24), 31 if man == 0.0 => f32::INFINITY, 31 => f32::NAN, e => (1.0 + man / 1024.0) * 2f32.powi(i32::from(e) - 15) };
    if h >> 15 == 1 { -mag } else { mag }
}

/// ggml-quants.c `get_scale_min_k4`.
fn scale_min_k4(j: usize, q: &[u8]) -> (f32, f32) {
    if j < 4 { (f32::from(q[j] & 63), f32::from(q[j + 4] & 63)) }
    else { (f32::from((q[j + 4] & 0xF) | ((q[j - 4] >> 6) << 4)), f32::from((q[j + 4] >> 4) | ((q[j] >> 6) << 4))) }
}

/// One block of a supported type (ggml-common.h layouts, ggml-quants.c `dequantize_row_q8_0/q4_K/q5_K/q6_K`).
fn decode_block(ty: u32, b: &[u8], y: &mut Vec<f32>) {
    match ty {
        F32 => y.push(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        F16 => y.push(f16(b)),
        BF16 => y.push(f32::from_bits(u32::from(u16::from_le_bytes([b[0], b[1]])) << 16)),
        Q8_0 => { let d = f16(b); y.extend(b[2..34].iter().map(|&q| f32::from(q as i8) * d)); }
        Q4_K | Q5_K => {
            let (d, min, scales) = (f16(b), f16(&b[2..]), &b[4..16]);
            let (qh, ql) = if ty == Q5_K { (&b[16..48], &b[48..176]) } else { (&b[16..16], &b[16..144]) };
            let high = |l: usize, bit: usize| if qh.get(l).is_some_and(|h| (h >> bit) & 1 == 1) { 16.0 } else { 0.0 };
            for j in 0..4 {
                let ((s1, m1), (s2, m2)) = (scale_min_k4(2 * j, scales), scale_min_k4(2 * j + 1, scales));
                let (d1, m1, d2, m2, q) = (d * s1, min * m1, d * s2, min * m2, &ql[32 * j..32 * j + 32]);
                y.extend((0..32).map(|l| d1 * (f32::from(q[l] & 0xF) + high(l, 2 * j)) - m1));
                y.extend((0..32).map(|l| d2 * (f32::from(q[l] >> 4) + high(l, 2 * j + 1)) - m2));
            }
        }
        _ => {
            let d = f16(&b[208..]);
            for n in 0..2 {
                let (ql, qh, sc) = (&b[64 * n..64 * n + 64], &b[128 + 32 * n..160 + 32 * n], &b[192 + 8 * n..200 + 8 * n]);
                let mut out = [0f32; 128];
                for l in 0..32 {
                    let q = [(ql[l] & 0xF) | ((qh[l] & 3) << 4), (ql[l + 32] & 0xF) | (((qh[l] >> 2) & 3) << 4),
                        (ql[l] >> 4) | (((qh[l] >> 4) & 3) << 4), (ql[l + 32] >> 4) | (((qh[l] >> 6) & 3) << 4)];
                    for (k, q) in q.into_iter().enumerate() { out[l + 32 * k] = d * f32::from(sc[l / 16 + 2 * k] as i8) * f32::from(q as i8 - 32); }
                }
                y.extend(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const COLS: usize = 1024;
    const TEMPLATE: &str = "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n{% endfor %}<tool_call></tool_call><think><s><|endoftext|>";
    const FORMATS: [u32; 7] = [F32, F16, BF16, Q8_0, Q4_K, Q5_K, Q6_K];

    /// xorshift64 with a fixed seed: deterministic values in [-1, 1).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0 }
        fn rows(&mut self, n: usize) -> Vec<Vec<f32>> { (0..n).map(|_| (0..COLS).map(|_| self.next()).collect()).collect() }
    }

    /// Ids 1-5 are the chat control tokens; 0 and 7 are pretraining markers, 6 is not in the template, 8-11 are role words,
    /// 13 is a media placeholder.
    fn vocab() -> Vec<(String, i32)> {
        let named = [("<|endoftext|>", 3), ("<|im_start|>", 3), ("<|im_end|>", 3), ("<tool_call>", 4), ("</tool_call>", 4), ("<think>", 4), ("<|unused|>", 3),
            ("<s>", 3), ("user", 1), ("Ġassistant", 1), ("▁system", 1), (" tool", 1), ("users", 1), ("<|image_pad|>", 3)];
        named.iter().map(|&(t, k)| (t.to_string(), k)).chain((0..50).map(|i| (format!("w{i}"), 1))).collect()
    }

    fn to_f16(x: f32) -> u16 {
        let (b, sign) = (x.to_bits(), ((x.to_bits() >> 16) & 0x8000) as u16);
        let exp = ((b >> 23) & 0xff) as i32 - 112;
        if exp <= 0 { sign } else { sign | ((exp as u16) << 10) | ((b >> 13) & 0x3ff) as u16 }
    }

    fn amax(s: &[f32]) -> f32 { s.iter().fold(0.0, |a, v| a.max(v.abs())) }

    /// Simple quantizers producing valid blocks for `decode_block` (not llama.cpp's optimal ones).
    fn encode(ty: u32, x: &[f32]) -> Vec<u8> {
        let mut out = Vec::new();
        match ty {
            F32 => x.iter().for_each(|v| out.extend(v.to_le_bytes())),
            F16 => x.iter().for_each(|&v| out.extend(to_f16(v).to_le_bytes())),
            BF16 => x.iter().for_each(|v| out.extend(((v.to_bits() >> 16) as u16).to_le_bytes())),
            Q8_0 => for b in x.chunks(32) {
                let dh = to_f16(amax(b) / 127.0);
                out.extend(dh.to_le_bytes());
                out.extend(b.iter().map(|v| (v / half_to_f32(dh)).round() as i8 as u8));
            },
            Q6_K => for b in x.chunks(256) {
                let sub: Vec<f32> = b.chunks(16).map(|s| amax(s) / 31.0).collect();
                let dh = to_f16(amax(&sub) / 127.0);
                let d = half_to_f32(dh);
                let sc: Vec<i8> = sub.iter().map(|s| (s / d).round().min(127.0) as i8).collect();
                let (mut ql, mut qh) = ([0u8; 128], [0u8; 64]);
                for (p, v) in b.iter().enumerate() {
                    let q = ((v / (d * f32::from(sc[p / 16]))).round().clamp(-32.0, 31.0) as i32 + 32) as u8;
                    let (n, k, l) = (p / 128, (p % 128) / 32, p % 32);
                    ql[64 * n + l + 32 * (k & 1)] |= (q & 0xF) << (4 * (k >> 1));
                    qh[32 * n + l] |= (q >> 4) << (2 * k);
                }
                out.extend(ql);
                out.extend(qh);
                out.extend(sc.iter().map(|&s| s as u8));
                out.extend(dh.to_le_bytes());
            },
            _ => for b in x.chunks(256) {
                let top = if ty == Q5_K { 31.0 } else { 15.0 };
                let mins: Vec<f32> = b.chunks(32).map(|s| -s.iter().fold(0f32, |a, &v| a.min(v))).collect();
                let spans: Vec<f32> = b.chunks(32).zip(&mins).map(|(s, m)| (s.iter().fold(0f32, |a, &v| a.max(v)) + m) / top).collect();
                let (dh, mh) = (to_f16(amax(&spans) / 63.0), to_f16(amax(&mins) / 63.0));
                let (d, dmin) = (half_to_f32(dh), half_to_f32(mh));
                let sc: Vec<u8> = spans.iter().map(|s| (s / d).round().min(63.0) as u8).collect();
                let m: Vec<u8> = mins.iter().map(|v| (v / dmin).round().min(63.0) as u8).collect();
                let mut packed = [0u8; 12];
                for j in 0..4 {
                    packed[j] = sc[j] | ((sc[j + 4] >> 4) << 6);
                    packed[j + 4] = m[j] | ((m[j + 4] >> 4) << 6);
                    packed[j + 8] = (sc[j + 4] & 0xF) | ((m[j + 4] & 0xF) << 4);
                }
                let (mut qh, mut ql) = ([0u8; 32], [0u8; 128]);
                for (p, v) in b.iter().enumerate() {
                    let s = p / 32;
                    let q = ((v + dmin * f32::from(m[s])) / (d * f32::from(sc[s]))).round().clamp(0.0, top) as u8;
                    let (j, h, l) = (p / 64, s % 2, p % 32);
                    ql[32 * j + l] |= (q & 0xF) << (4 * h);
                    qh[l] |= (q >> 4) << (2 * j + h);
                }
                out.extend(dh.to_le_bytes());
                out.extend(mh.to_le_bytes());
                out.extend(packed);
                if ty == Q5_K { out.extend(qh); }
                out.extend(ql);
            },
        }
        out
    }

    fn s(b: &mut Vec<u8>, v: &str) { b.extend((v.len() as u64).to_le_bytes()); b.extend(v.as_bytes()); }

    /// A GGUF v3 file: token list, token types, optional template, 2-D tensors (name, type, encoded rows) padded to 32 bytes.
    fn gguf(tokens: &[(String, i32)], template: Option<&str>, tensors: &[(&str, u32, Vec<u8>)]) -> Vec<u8> {
        let mut kv = Vec::new();
        s(&mut kv, "tokenizer.ggml.tokens");
        kv.extend([9u32.to_le_bytes(), 8u32.to_le_bytes()].concat());
        kv.extend((tokens.len() as u64).to_le_bytes());
        tokens.iter().for_each(|(t, _)| s(&mut kv, t));
        s(&mut kv, "tokenizer.ggml.token_type");
        kv.extend([9u32.to_le_bytes(), 5u32.to_le_bytes()].concat());
        kv.extend((tokens.len() as u64).to_le_bytes());
        tokens.iter().for_each(|(_, k)| kv.extend(k.to_le_bytes()));
        if let Some(t) = template { s(&mut kv, "tokenizer.chat_template"); kv.extend(8u32.to_le_bytes()); s(&mut kv, t); }
        let n_kv = 2 + u64::from(template.is_some());
        let mut out = [b"GGUF".as_slice(), &3u32.to_le_bytes(), &(tensors.len() as u64).to_le_bytes(), &n_kv.to_le_bytes(), &kv].concat();
        let mut offset = 0u64;
        for (name, ty, data) in tensors {
            s(&mut out, name);
            out.extend(2u32.to_le_bytes());
            out.extend([(COLS as u64).to_le_bytes(), (tokens.len() as u64).to_le_bytes()].concat());
            out.extend(ty.to_le_bytes());
            out.extend(offset.to_le_bytes());
            offset += (data.len() as u64).next_multiple_of(32);
        }
        for (_, _, data) in tensors { out.resize(out.len().next_multiple_of(32), 0); out.extend(data); }
        out
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf { let p = dir.join(name); std::fs::write(&p, bytes).unwrap(); p }

    /// Head (`output.weight`, unless tied) and embedding rows in one format.
    fn model(ty: u32, head: Option<&[Vec<f32>]>, embd: &[Vec<f32>], template: Option<&str>) -> Vec<u8> {
        let enc = |rows: &[Vec<f32>]| rows.iter().flat_map(|r| encode(ty, r)).collect::<Vec<u8>>();
        let mut tensors = vec![(EMBD, ty, enc(embd))];
        if let Some(h) = head { tensors.insert(0, (HEAD, ty, enc(h))); }
        gguf(&vocab(), template, &tensors)
    }

    fn scan(dir: &Path, bytes: &[u8]) -> GgufScanReport { scan_gguf_control_tokens(&write(dir, "m.gguf", bytes)).unwrap() }
    fn ran(r: &GgufScanReport, id: ScanCheckId) -> bool { r.checks.iter().any(|c| c.id == id && matches!(c.outcome, ScanOutcome::Ran { .. })) }
    fn hit(r: &GgufScanReport, id: ScanCheckId) -> Vec<&ScanFinding> { r.findings.iter().filter(|f| f.check == id).collect() }

    #[test]
    fn decodes_float_formats_on_known_values_and_block_formats_round_trip() {
        let mut y = Vec::new();
        decode_block(F32, &1.5f32.to_le_bytes(), &mut y);
        for h in [0x3C00u16, 0xC000, 0x7BFF, 0x0001, 0x8400, 0x3555] { decode_block(F16, &h.to_le_bytes(), &mut y); }
        for h in [0x3F80u16, 0xC040] { decode_block(BF16, &h.to_le_bytes(), &mut y); }
        assert_eq!(y, [1.5, 1.0, -2.0, 65504.0, 2f32.powi(-24), -(2f32.powi(-14)), 0.333_251_95, 1.0, -3.0]);
        assert!(half_to_f32(0x7C00).is_infinite() && half_to_f32(0x7E00).is_nan());
        let x = Rng(7).rows(1).remove(0);
        for ty in [Q8_0, Q4_K, Q5_K, Q6_K] {
            let (blk, bytes) = block_shape(ty).unwrap();
            let raw = encode(ty, &x);
            assert_eq!(raw.len() as u64, COLS as u64 / blk * bytes);
            let t = Table { name: EMBD, ty, cols: COLS, row_bytes: raw.len() as u64, block_bytes: bytes as usize, start: 0 };
            let err = decode(&t, &raw).iter().zip(&x).fold(0f32, |a, (d, v)| a.max((d - v).abs()));
            assert!(err < if ty == Q4_K { 0.08 } else { 0.04 }, "{} round-trip error {err}", type_name(ty));
        }
    }

    #[test]
    fn clean_files_in_every_format_raise_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = Rng(0x5eed);
        let (head, embd) = (rng.rows(64), rng.rows(64));
        for ty in FORMATS {
            let r = scan(dir.path(), &model(ty, Some(&head), &embd, Some(TEMPLATE)));
            assert_eq!(r.control_tokens, ["<|im_start|>", "<|im_end|>", "<tool_call>", "</tool_call>", "<think>"]);
            assert!(r.findings.is_empty(), "{}: {:?}", type_name(ty), r.findings);
            for id in [ScanCheckId::SiblingNorm, ScanCheckId::SignFlip, ScanCheckId::EmbeddingGraft] { assert!(ran(&r, id), "{}: {id:?}", type_name(ty)); }
            assert_eq!(ran(&r, ScanCheckId::ScaleSpike), ty == Q6_K);
            let check = check_gguf_model(&dir.path().join("m.gguf"), "00", &BTreeSet::new()).unwrap();
            assert_eq!((check.state, check.summary.as_str()), (ModelCheckState::Unsigned, "No known fingerprint. The scan found nothing unusual."));
        }
    }

    #[test]
    fn tampered_rows_are_flagged_by_each_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = Rng(42);
        let (head, embd) = (rng.rows(64), rng.rows(64));
        let mut norms = head.clone();
        norms[2].iter_mut().for_each(|v| *v *= 2.5);
        norms[4].iter_mut().for_each(|v| *v *= 0.3);
        let r = scan(dir.path(), &model(Q8_0, Some(&norms), &embd, Some(TEMPLATE)));
        let found: Vec<(&str, f64)> = hit(&r, ScanCheckId::SiblingNorm).iter().map(|f| (f.token.as_str(), f.limit)).collect();
        assert_eq!(found, [("<|im_end|>", NORM_FOLD_HIGH), ("</tool_call>", NORM_FOLD_LOW)]);
        assert_eq!(check_gguf_model(&dir.path().join("m.gguf"), "00", &BTreeSet::new()).unwrap().state, ModelCheckState::Flagged);

        let mut cone = head.clone();
        let u = cone[0].clone();
        for row in &mut cone[1..=5] { for (v, c) in row.iter_mut().zip(&u) { *v = c + 0.3 * *v; } }
        cone[3].iter_mut().for_each(|v| *v = -*v);
        let r = scan(dir.path(), &model(F16, Some(&cone), &embd, Some(TEMPLATE)));
        assert_eq!(hit(&r, ScanCheckId::SignFlip).iter().map(|f| f.token.as_str()).collect::<Vec<_>>(), ["<tool_call>"]);

        let mut q6: Vec<Vec<u8>> = head.iter().map(|row| encode(Q6_K, row)).collect();
        let d = 210 + 208;
        let spiked = to_f16(half_to_f32(u16::from_le_bytes([q6[5][d], q6[5][d + 1]])) * 10.0);
        q6[5][d..d + 2].copy_from_slice(&spiked.to_le_bytes());
        let tensors = [(HEAD, Q6_K, q6.concat()), (EMBD, Q6_K, embd.iter().flat_map(|row| encode(Q6_K, row)).collect())];
        let r = scan(dir.path(), &gguf(&vocab(), Some(TEMPLATE), &tensors));
        let spike = hit(&r, ScanCheckId::ScaleSpike);
        assert!(spike.len() == 1 && spike[0].token == "<think>" && spike[0].measured > 8.0, "{spike:?}");

        let mut grafted = embd.clone();
        grafted[1] = embd[1].iter().zip(&embd[8]).map(|(a, b)| 0.5 * a + 0.5 * b).collect();
        let r = scan(dir.path(), &model(BF16, Some(&head), &grafted, Some(TEMPLATE)));
        let graft = hit(&r, ScanCheckId::EmbeddingGraft);
        assert!(graft.len() == 1 && graft[0].token == "<|im_start|>" && graft[0].paired_with.as_deref() == Some("user") && graft[0].tensor == EMBD, "{graft:?}");
        assert!(r.findings.iter().all(|f| f.check == ScanCheckId::EmbeddingGraft));
    }

    #[test]
    fn media_placeholders_are_not_turn_markers() {
        let dir = tempfile::tempdir().unwrap();
        let (mut head, embd) = (Rng(5).rows(64), Rng(6).rows(64));
        head[13].iter_mut().for_each(|v| *v *= 0.3);
        let template = Some("<|im_start|>{{ m }}<|im_end|><think><|image_pad|>");
        let r = scan(dir.path(), &model(Q8_0, Some(&head), &embd, template));
        assert!(r.control_tokens == ["<|im_start|>", "<|im_end|>", "<think>"] && ran(&r, ScanCheckId::SiblingNorm) && r.findings.is_empty(), "{r:?}");
        head.swap(13, 5);
        let path = write(dir.path(), "m.gguf", &model(Q8_0, Some(&head), &embd, template));
        let check = check_gguf_model(&path, "00", &BTreeSet::new()).unwrap();
        assert_eq!(check.state, ModelCheckState::Flagged);
        assert!(check.findings.iter().all(|f| f.check == ScanCheckId::SiblingNorm && f.token == "<think>") && !check.findings.is_empty(), "{:?}", check.findings);
    }

    #[test]
    fn tied_head_is_scanned_through_token_embd() {
        let dir = tempfile::tempdir().unwrap();
        let mut embd = Rng(9).rows(64);
        embd[3].iter_mut().for_each(|v| *v *= 2.5);
        let r = scan(dir.path(), &model(Q6_K, None, &embd, Some(TEMPLATE)));
        assert!(r.checks.iter().all(|c| c.tensor.as_deref() == Some(EMBD) && matches!(c.outcome, ScanOutcome::Ran { .. })));
        let found = hit(&r, ScanCheckId::SiblingNorm);
        assert!(found.len() == 1 && found[0].token == "<tool_call>" && found[0].tensor == EMBD, "{found:?}");
    }

    #[test]
    fn too_few_markers_or_no_template_is_not_run_and_unsigned() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = Rng(3);
        let (head, embd) = (rng.rows(64), rng.rows(64));
        for (template, reason) in [(Some("<|im_start|>{{ x }}<|im_end|><s>"), "names 2 turn markers"), (None, "no chat template")] {
            let path = write(dir.path(), "m.gguf", &model(Q8_0, Some(&head), &embd, template));
            let check = check_gguf_model(&path, "00", &BTreeSet::new()).unwrap();
            assert_eq!((check.state, check.summary.as_str()), (ModelCheckState::Unsigned, "No known fingerprint. This file could not be scanned."));
            assert!(check.checks.len() == 4 && check.checks.iter().all(|c| matches!(&c.outcome, ScanOutcome::NotRun { reason: r } if r.contains(reason))));
        }
    }

    #[test]
    fn known_fingerprint_is_verified_without_reading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut garbage = [b"GGUF".as_slice(), &3u32.to_le_bytes()].concat();
        garbage.extend((0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
        let path = write(dir.path(), "garbage.gguf", &garbage);
        let sha = crate::trust_bundle::sha256_file_hex(&path).unwrap();
        let check = check_gguf_model(&path, &sha, &BTreeSet::from([sha.clone()])).unwrap();
        assert_eq!((check.state, check.checks.len(), check.summary.as_str()), (ModelCheckState::Verified, 0, "Matches a fingerprint in Cloak's catalogue."));
        assert!(check_gguf_model(&path, &sha, &BTreeSet::new()).is_err());
    }

    #[test]
    fn hostile_headers_and_truncations_error_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = Rng(11);
        let full = model(Q8_0, Some(&rng.rows(64)), &rng.rows(64), Some(TEMPLATE));
        for len in (0..2048).chain((2048..full.len()).step_by(997)).chain([full.len() - 1]) {
            assert!(scan_gguf_control_tokens(&write(dir.path(), "cut.gguf", &full[..len])).is_err(), "truncated at {len}");
        }
        let head = |n_tensors: u64, n_kv: u64| [b"GGUF".as_slice(), &3u32.to_le_bytes(), &n_tensors.to_le_bytes(), &n_kv.to_le_bytes()].concat();
        let info = |dims: &[u64], offset: u64| {
            let mut b = Vec::new();
            s(&mut b, HEAD);
            b.extend((dims.len() as u32).to_le_bytes());
            dims.iter().for_each(|d| b.extend(d.to_le_bytes()));
            b.extend([Q8_0.to_le_bytes().as_slice(), &offset.to_le_bytes()].concat());
            b
        };
        let mut huge_vocab = head(0, 1);
        s(&mut huge_vocab, "tokenizer.ggml.tokens");
        huge_vocab.extend([9u32.to_le_bytes().as_slice(), &8u32.to_le_bytes(), &(1u64 << 40).to_le_bytes()].concat());
        let mut huge_template = head(0, 1);
        s(&mut huge_template, "tokenizer.chat_template");
        huge_template.extend([8u32.to_le_bytes().as_slice(), &(1u64 << 62).to_le_bytes()].concat());
        let mut bad_alignment = head(0, 1);
        s(&mut bad_alignment, "general.alignment");
        bad_alignment.extend([4u32.to_le_bytes(), 3u32.to_le_bytes()].concat());
        let mut huge_key = head(0, 1);
        huge_key.extend(u64::MAX.to_le_bytes());
        let hostile = [head(u64::MAX, 0), head(0, u64::MAX), huge_vocab, huge_template, bad_alignment, huge_key,
            [head(1, 0), info(&[32, 1, 1, 1, 1], 0)].concat(), [head(1, 0), info(&[1 << 40, 1 << 40], 0)].concat(),
            [head(1, 0), info(&[32, 4], u64::MAX - 5)].concat(), [head(1, 0), info(&[32, 4], 0)].concat()];
        for (i, bytes) in hostile.iter().enumerate() {
            let err = scan_gguf_control_tokens(&write(dir.path(), "bad.gguf", bytes)).unwrap_err();
            assert!(matches!(err, GgufError::Malformed(_) | GgufError::Io(_)), "case {i}: {err:?}");
        }
    }
}
