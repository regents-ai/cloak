use super::trial::{Setup, Trial, Tuning};
use super::{Issue, Record, plan::PLAN};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Serialize, Debug, Clone)]
pub struct Range {
    pub n: usize,
    pub min: f64,
    pub median: f64,
    pub max: f64,
}

fn range(iter: impl Iterator<Item = f64>) -> Option<Range> {
    let mut data: Vec<_> = iter.filter(|x| x.is_finite()).collect();
    data.sort_unstable_by(f64::total_cmp);
    let n = data.len();
    let min = *data.first()?;
    Some(Range {
        n,
        min,
        median: (data[n / 2] + data[(n - 1) / 2]) / 2.0,
        max: data[n - 1],
    })
}

#[derive(Serialize, Debug)]
pub struct ArmSummary {
    pub group_id: String,
    pub target_total_tokens: u32,
    pub workload: String,
    pub start: String,
    pub arm: String,
    pub model_sha256: Option<String>,
    pub environment_sha256: Option<String>,
    pub profile_sha256: String,
    pub successful: usize,
    pub observed: usize,
    pub scored: usize,
    pub passed: usize,
    pub critical_errors: usize,
    pub tokens_per_second: Option<Range>,
    pub metrics: BTreeMap<String, Range>,
    pub missing_metrics: BTreeMap<String, usize>,
}

#[derive(Serialize, Debug)]
pub struct PairSummary {
    pub arm_indices: [usize; 2],
    pub group_id: String,
    pub target_total_tokens: u32,
    pub workload: String,
    pub start: String,
    pub baseline: String,
    pub baseline_start: String,
    pub matched: usize,
    pub baseline_tree_peak_bytes: Option<Range>,
    pub worker_tree_peak_reduction_pct: Option<Range>,
    pub decode_regression_pct: Option<Range>,
    pub gap_p95_increase_pct: Option<Range>,
    pub restart_speedup: Option<Range>,
    pub baseline_passed: usize,
    pub hkv_passed: usize,
    pub lost: usize,
    pub gained: usize,
    pub critical_errors: usize,
    pub continuation_mismatches: usize,
}

#[derive(Serialize, Debug)]
pub struct Comparison {
    pub schema: &'static str,
    pub source: String,
    pub accepted_rows: usize,
    pub counts: BTreeMap<String, usize>,
    pub eligible_hardware_rows: usize,
    pub eligible_paired_count: usize,
    pub complete_fixture_pairs: usize,
    pub matched_pairs: usize,
    pub exclusions: BTreeMap<String, usize>,
    pub arms: Vec<ArmSummary>,
    pub pairs: Vec<PairSummary>,
    pub unpaired_arm_indices: Vec<usize>,
    pub units: BTreeMap<&'static str, &'static str>,
    pub decision: &'static str,
}

type Cell<'a> = (
    &'a str,
    u32,
    &'a str,
    &'a str,
    &'a str,
    Option<&'a Setup>,
    &'a Tuning,
);
type Pair<'a> = (&'a Trial, &'a Trial);

fn arm_summary(rows: &[&Trial]) -> ArmSummary {
    let first = rows[0];
    let ok: Vec<_> = rows.iter().copied().filter(|r| r.status == "ok").collect();
    let mut metrics = BTreeMap::new();
    let mut missing_metrics = BTreeMap::new();
    for name in first.metrics.keys() {
        let measured = range(ok.iter().filter_map(|r| r.metric(name).map(|n| n as f64)));
        let missing = ok.len() - measured.as_ref().map_or(0, |v| v.n);
        if missing > 0 {
            missing_metrics.insert(name.clone(), missing);
        }
        if let Some(values) = measured {
            metrics.insert(name.clone(), values);
        }
    }
    let scores = ok.iter().filter_map(|r| r.quality.as_ref());
    ArmSummary {
        group_id: first.group_id.clone(),
        target_total_tokens: first.case.target_total_tokens,
        workload: first.case.workload.clone(),
        start: first.case.start.clone(),
        arm: first.arm.clone(),
        model_sha256: rows
            .iter()
            .find_map(|r| r.identity.as_ref().map(|i| i.setup.model_sha256.clone())),
        environment_sha256: first
            .identity
            .as_ref()
            .map(|i| i.setup.environment_sha256.clone()),
        profile_sha256: first.tuning.profile_sha256.clone(),
        successful: ok.len(),
        observed: rows.len(),
        scored: scores.clone().count(),
        passed: scores.clone().map(|q| usize::from(q.passed)).sum(),
        critical_errors: scores.map(|q| usize::from(q.critical_errors)).sum(),
        tokens_per_second: range(ok.iter().filter_map(|r| r.rate())),
        metrics,
        missing_metrics,
    }
}

fn pair_summary(pairs: &[Pair<'_>], arm_indices: [usize; 2]) -> PairSummary {
    let (base, hkv) = pairs[0];
    let ratios = |metric: &str| {
        range(pairs.iter().filter_map(|(a, b)| {
            let baseline = a.metric(metric)?;
            let candidate = b.metric(metric)?;
            (baseline > 0).then(|| 100.0 * (candidate as f64 - baseline as f64) / baseline as f64)
        }))
    };
    let scores = pairs
        .iter()
        .filter_map(|(a, b)| Some((a.quality.as_ref()?, b.quality.as_ref()?)));
    PairSummary {
        arm_indices,
        group_id: hkv.group_id.clone(),
        target_total_tokens: hkv.case.target_total_tokens,
        workload: hkv.case.workload.clone(),
        start: hkv.case.start.clone(),
        baseline: base.arm.clone(),
        baseline_start: base.case.start.clone(),
        matched: pairs.len(),
        baseline_tree_peak_bytes: range(
            pairs
                .iter()
                .filter_map(|(a, _)| a.metric("worker_tree_peak_bytes").map(|n| n as f64)),
        ),
        worker_tree_peak_reduction_pct: range(pairs.iter().filter_map(|(a, b)| {
            let baseline = a.metric("worker_tree_peak_bytes")?;
            let candidate = b.metric("worker_tree_peak_bytes")?;
            (baseline > 0).then(|| 100.0 * (baseline as f64 - candidate as f64) / baseline as f64)
        })),
        decode_regression_pct: range(pairs.iter().filter_map(|(a, b)| {
            let x =
                (a.metric("generated_tokens")? as i128 - 1) * b.metric("decode_span_us")? as i128;
            let y =
                (b.metric("generated_tokens")? as i128 - 1) * a.metric("decode_span_us")? as i128;
            (x > 0 && y > 0).then(|| 100.0 * (x - y) as f64 / x as f64)
        })),
        gap_p95_increase_pct: ratios("gap_p95_us"),
        restart_speedup: (hkv.case.start == "restart")
            .then(|| {
                range(pairs.iter().filter_map(|(a, b)| {
                    let before = a.metric("end_to_end_visible_us")?;
                    let after = b.metric("end_to_end_visible_us")?;
                    (before > 0 && after > 0).then(|| before as f64 / after as f64)
                }))
            })
            .flatten(),
        baseline_passed: scores.clone().map(|(a, _)| usize::from(a.passed)).sum(),
        hkv_passed: scores.clone().map(|(_, b)| usize::from(b.passed)).sum(),
        lost: scores.clone().filter(|(a, b)| a.passed > b.passed).count(),
        gained: scores.clone().filter(|(a, b)| a.passed < b.passed).count(),
        critical_errors: scores
            .clone()
            .map(|(a, b)| usize::from(a.critical_errors + b.critical_errors))
            .sum(),
        continuation_mismatches: scores
            .filter(|(a, b)| {
                a.continuation_match == Some(false) || b.continuation_match == Some(false)
            })
            .count(),
    }
}

// The index already matched group, size, task, repetition, case number and seed.
// Resume may intentionally compare different start modes. Only the treatment may differ.
fn mismatch(a: &Trial, b: &Trial) -> Option<&'static str> {
    let (Some(i), Some(j)) = (&a.identity, &b.identity) else {
        return Some("missing_identity");
    };
    if a.case.prefix_tokens != b.case.prefix_tokens
        || a.case.suffix_tokens != b.case.suffix_tokens
        || a.case.output_budget != b.case.output_budget
        || a.case.active_decoders != b.case.active_decoders
        || a.case.sessions != b.case.sessions
        || a.case.fixture_sha256 != b.case.fixture_sha256
    {
        return Some("case");
    }
    if i.setup.model_sha256 != j.setup.model_sha256
        || i.setup.weight_format != j.setup.weight_format
        || i.setup.model_limit != j.setup.model_limit
    {
        return Some("model_sha256");
    }
    if i.setup.tokenizer_sha256 != j.setup.tokenizer_sha256 {
        return Some("tokenizer_sha256");
    }
    if i.setup.template_sha256 != j.setup.template_sha256 {
        return Some("template_sha256");
    }
    if i.input_ids_sha256 != j.input_ids_sha256 {
        return Some("input_ids_sha256");
    }
    if i.setup != j.setup || j.hkv_commit.as_deref() != PLAN["hkv_commit"].as_str() {
        return Some("environment");
    }
    if a.tuning.prefill_chunk != b.tuning.prefill_chunk {
        return Some("prefill_chunk");
    }
    if a.tuning.decode != b.tuning.decode
        || a.tuning.speculation != b.tuning.speculation
        || a.tuning.hot_tokens != 0
        || a.tuning.refresh_every != 0
        || a.tuning.profile_sha256 == b.tuning.profile_sha256
    {
        return Some("tuning");
    }
    None
}

fn count(map: &mut BTreeMap<String, usize>, key: &str) {
    *map.entry(key.into()).or_default() += 1;
}

pub(super) fn summarize(
    rows: &[Trial],
    record: Option<&Record>,
    stop: &AtomicBool,
) -> Result<Comparison, Issue> {
    let source = rows[0].source.clone();
    let mut counts = ["ok", "skipped", "cancelled", "failed", "truncated"]
        .map(|k| (k.to_owned(), 0))
        .into();
    let mut exclusions = BTreeMap::new();
    let mut cells: BTreeMap<Cell<'_>, Vec<&Trial>> = BTreeMap::new();
    let mut cases = BTreeMap::new();
    for (index, r) in rows.iter().enumerate() {
        let c = &r.case;
        let key = (
            r.group_id.as_str(),
            c.target_total_tokens,
            c.workload.as_str(),
            c.case_id,
            c.seed,
            r.trial_index,
        );
        let modes = cases.entry(key).or_insert_with(BTreeMap::new);
        if modes
            .insert((r.arm.as_str(), c.start.as_str()), r)
            .is_some()
        {
            return Err(Issue::new("duplicate_trial", "trial_index", index + 1));
        }
        cells
            .entry((
                key.0,
                key.1,
                key.2,
                &r.arm,
                &c.start,
                r.identity.as_ref().map(|i| &i.setup),
                &r.tuning,
            ))
            .or_default()
            .push(r);
        count(&mut counts, &r.status);
        if let Some(reason) = &r.reason {
            count(&mut exclusions, reason);
        }
        if r.status == "ok" && !r.planned(record) {
            count(&mut exclusions, "outside_plan");
        }
    }
    let mut pairs: BTreeMap<(Cell<'_>, &Tuning), Vec<Pair<'_>>> = BTreeMap::new();
    for ((group, size, task, ..), modes) in cases {
        if stop.load(Ordering::Relaxed) {
            return Err(Issue::new("cancelled", "file", 0));
        }
        for (&(arm, start), &candidate) in &modes {
            if candidate.status != "ok" || !candidate.planned(record) {
                continue;
            }
            if arm.starts_with("stock") && !modes.keys().any(|(a, _)| *a == "hkv_disk") {
                count(&mut exclusions, "missing_hkv");
            }
            if arm != "hkv_disk" {
                continue;
            }
            let mut baseline_found = false;
            for baseline in ["stock", "stock_quantized", "stock_saved"] {
                let from = if task == "resume" && baseline == "stock" {
                    "replay"
                } else {
                    start
                };
                let Some(&other) = modes.get(&(baseline, from)) else {
                    continue;
                };
                baseline_found = true;
                if other.status != "ok" || !other.planned(record) {
                    continue;
                }
                if let Some(reason) = mismatch(other, candidate) {
                    count(&mut exclusions, reason);
                    continue;
                }
                pairs
                    .entry((
                        (
                            group,
                            size,
                            task,
                            baseline,
                            start,
                            other.identity.as_ref().map(|i| &i.setup),
                            &other.tuning,
                        ),
                        &candidate.tuning,
                    ))
                    .or_default()
                    .push((other, candidate));
            }
            if !baseline_found {
                count(&mut exclusions, "missing_baseline");
            }
        }
    }
    let arms = cells.values().map(|v| arm_summary(v)).collect();
    let positions: BTreeMap<_, _> = cells.keys().enumerate().map(|(i, key)| (*key, i)).collect();
    let position = |r: &Trial| {
        positions[&(
            r.group_id.as_str(),
            r.case.target_total_tokens,
            r.case.workload.as_str(),
            r.arm.as_str(),
            r.case.start.as_str(),
            r.identity.as_ref().map(|i| &i.setup),
            &r.tuning,
        )]
    };
    let pairs: Vec<_> = pairs
        .values()
        .map(|v| pair_summary(v, [position(v[0].0), position(v[0].1)]))
        .collect();
    let mut unmatched = vec![true; cells.len()];
    for index in pairs.iter().flat_map(|p| p.arm_indices) {
        unmatched[index] = false;
    }
    let unpaired_arm_indices = unmatched
        .into_iter()
        .enumerate()
        .filter_map(|(i, present)| present.then_some(i))
        .collect();
    let matched_pairs = pairs.iter().map(|p| p.matched).sum();
    let decision = if source == "fixture" {
        "fixture_only"
    } else if let Some(run) = record {
        decision(run, rows, &pairs, &mut exclusions)
    } else {
        count(&mut exclusions, "missing_evidence");
        "inconclusive"
    };
    Ok(Comparison {
        schema: "cloak-hkv-comparison/1",
        source: source.clone(),
        accepted_rows: rows.len(),
        eligible_hardware_rows: if record.is_some() {
            rows.iter()
                .filter(|r| r.status == "ok" && r.planned(record))
                .count()
        } else {
            0
        },
        eligible_paired_count: if record.is_some() { matched_pairs } else { 0 },
        complete_fixture_pairs: if source == "fixture" {
            matched_pairs
        } else {
            0
        },
        matched_pairs,
        counts,
        exclusions,
        arms,
        pairs,
        unpaired_arm_indices,
        units: [
            ("_us", "microseconds"),
            ("_bytes", "bytes"),
            ("_pct", "percent"),
            ("energy_mj", "millijoules"),
            ("tokens_per_second", "tokens/s"),
            ("restart_speedup", "times"),
        ]
        .into(),
        decision,
    })
}

// Evidence is scoped to one comparison group and size. A pilot or pooled partial
// groups cannot accidentally meet the five-repeat or the quality sample minimum.
fn decision(
    run: &Record,
    rows: &[Trial],
    pairs: &[PairSummary],
    reasons: &mut BTreeMap<String, usize>,
) -> &'static str {
    let plan = &PLAN["profiles"][&run.profile];
    let size = rows[0].case.target_total_tokens;
    let mut missing = |reason| {
        count(reasons, reason);
        "inconclusive"
    };
    if plan["decision_eligible"] != true || !matches!(size, 131072 | 262144) {
        return missing("exploratory");
    }
    if run.power_changed
        || run.environment.power == "unknown"
        || run.environment.thermal == "unknown"
    {
        return missing("host_conditions");
    }
    if run.budget_exceeded
        || run.sustained_swap
        || rows.iter().any(|r| {
            r.cleanup == "failed"
                || r.quality
                    .as_ref()
                    .is_some_and(|q| q.critical_errors > 0 || q.continuation_match == Some(false))
                || r.metric("worker_tree_peak_bytes")
                    .is_some_and(|n| n > run.environment.ram_budget_bytes)
                || r.metric("disk_peak_bytes")
                    .is_some_and(|n| n > run.environment.disk_budget_bytes)
        })
    {
        count(reasons, "safety_or_budget");
        return "below_target";
    }
    let mut settings = BTreeMap::new();
    for row in rows {
        if row.case.target_total_tokens != size {
            return missing("mixed_sizes");
        }
        if row.status != "ok" {
            if row.arm == "stock_quantized" && row.reason.as_deref() == Some("unsupported") {
                continue;
            }
            return missing("incomplete_cell");
        }
        if !row.planned(Some(run)) {
            return missing("outside_plan");
        }
        let c = &row.case;
        let t = &row.tuning;
        if t.decode != "greedy"
            || t.speculation != "off"
            || t.prefill_chunk != 1024
            || c.sessions != 1
            || (row.hkv() && (t.hot_tokens != 512 || t.refresh_every != 32))
            || settings
                .insert(row.arm.as_str(), t)
                .is_some_and(|old| old != t)
        {
            return missing("changed_settings");
        }
        if c.workload == "resume"
            && (!row.resume_observed()
                || row.quality.as_ref().and_then(|q| q.continuation_match) != Some(true))
        {
            return missing("resume_evidence");
        }
        if c.workload == "sustained" || c.workload == "resume" {
            if !(1..=5).contains(&row.trial_index)
                || c.case_id != 0
                || c.seed != 17
                || c.output_budget != 1024
                || !matches!(row.metric("sample_interval_us"), Some(1..=50000))
                || row.metric("swap_growth_bytes").is_none()
                || row.metric("disk_peak_bytes").is_none()
                || (row.hkv() && row.metric("logical_write_bytes").unwrap_or(0) == 0)
            {
                return missing("timing_evidence");
            }
        } else if c.case_id >= 20
            || !matches!(c.seed, 17 | 29 | 53 | 83 | 101)
            || row.trial_index != 1
            || c.output_budget != 128
            || c.start != "fresh"
        {
            return missing("quality_grid");
        }
    }
    if run.completed_warmups < settings.len() as u32 {
        return missing("warmup");
    }
    if run.profile == "resume" {
        let Some(pair) = pairs
            .iter()
            .find(|p| p.baseline == "stock_saved" && p.start == "restart" && p.matched == 5)
        else {
            return missing("saved_baseline");
        };
        if ["restart", "reopen", "replay"].iter().any(|start| {
            !pairs
                .iter()
                .any(|p| p.baseline == "stock" && p.start == *start && p.matched == 5)
        }) || !pairs
            .iter()
            .any(|p| p.baseline == "stock_saved" && p.start == "reopen" && p.matched == 5)
        {
            return missing("resume_controls");
        }
        let Some(speedup) = pair.restart_speedup.as_ref().filter(|v| v.n == 5) else {
            return missing("restart_clock");
        };
        if speedup.median < 2.0 || pairs.iter().any(|p| p.hkv_passed < p.matched) {
            return "below_target";
        }
        return "candidate_for_review";
    }
    let mut best = None;
    for arm in ["stock", "stock_quantized"] {
        if arm == "stock_quantized" && !settings.contains_key(arm) {
            if rows.iter().any(|r| {
                r.arm == arm && r.status == "skipped" && r.reason.as_deref() == Some("unsupported")
            }) {
                continue;
            }
            return missing("missing_alternative");
        }
        let cell = |task: &str| {
            pairs
                .iter()
                .find(|p| p.baseline == arm && p.workload == task && p.start == "fresh")
        };
        let Some(timing) = cell("sustained").filter(|p| p.matched == 5) else {
            return missing("timing_repetitions");
        };
        for task in ["retrieval", "revision", "project", "tools"] {
            let Some(task) = cell(task).filter(|p| p.matched == 100) else {
                return missing("quality_grid");
            };
            if task.baseline_passed > task.hkv_passed + 2 {
                return "below_target";
            }
        }
        let (Some(rate), Some(stalls), Some(memory), Some(peak)) = (
            &timing.decode_regression_pct,
            &timing.gap_p95_increase_pct,
            &timing.worker_tree_peak_reduction_pct,
            &timing.baseline_tree_peak_bytes,
        ) else {
            return missing("timing_evidence");
        };
        if stalls.n != 5 || rate.n != 5 || memory.n != 5 {
            return missing("timing_evidence");
        }
        if rate.median > 10.0 || stalls.median > 25.0 {
            return "below_target";
        }
        if best.is_none_or(|(bytes, _)| peak.median < bytes) {
            best = Some((peak.median, memory.median));
        }
    }
    if best.is_some_and(|(_, reduction)| reduction >= 15.0) {
        "candidate_for_review"
    } else {
        "below_target"
    }
}
