//! Headless Yukon chart math, timing parsers, phase labels, and `/break-ui` preview payloads
//! for `cloak-pack-work-markets`.

use std::collections::BTreeSet;
use uuid::Uuid;

pub const YUKON_LENSES: &[(u8, &str)] = &[
    (0, "Profiler"),
    (1, "Transfer"),
    (2, "Systems"),
    (3, "Contrarian"),
];
pub const YUKON_LENS_WIRE: [&str; 4] = ["profiler", "transfer", "systems", "contrarian"];
pub const YUKON_DEF_POLICY: &str = "{\"traceCapture\": false, \"telemetry\": false}";
pub const YUKON_INPUT_SPECS: [(&str, &str, usize); 12] = [
    ("Filter Yukon tracks by title, ID, or rule...", "", 256),
    ("Choose a local Yukon checkout directory…", "", 4_096),
    (
        "Optional comma-separated editablePaths (blank = labinius.fast pinned scope)",
        "",
        2_048,
    ),
    (
        "Hypothesis (e.g. Unroll inner GF(2^128) loop with NEON pmull)",
        "",
        1_024,
    ),
    ("Target file (e.g. solution-arm/src/lib.rs)", "", 512),
    ("Baseline ms (unverified local estimate)", "", 64),
    (
        "Optional comma-separated local trial ms (e.g. 1.91, 1.88, 1.85)",
        "",
        512,
    ),
    ("Model attribution (e.g. claude-opus-4-6)", "", 128),
    ("Harness attribution (e.g. cloak-agent-v1)", "", 128),
    (
        "Public submission note (scanned by Privacy Shield before staging)",
        "",
        4_096,
    ),
    ("Yukon CLI version (e.g. yukon 0.4.2)", "yukon 0.4.2", 128),
    (YUKON_DEF_POLICY, YUKON_DEF_POLICY, 16_384),
];

pub fn chart_range(vals: impl Iterator<Item = f64>) -> (f64, f64) {
    vals.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    })
}

pub fn norm_axis(v: f64, (lo, hi): (f64, f64)) -> f64 {
    let s = hi - lo;
    if !s.is_finite() || s.abs() < 1e-12 {
        0.5
    } else {
        let n = (v - lo) / s;
        if n.is_finite() { n.clamp(0., 1.) } else { 0.5 }
    }
}

pub fn parse_pos_ms(s: &str) -> Result<f64, String> {
    let t = s.trim();
    t.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
        .ok_or_else(|| t.into())
}

pub fn parse_opt_ms(s: &str) -> Result<Option<f64>, String> {
    let t = s.trim();
    if t.is_empty() {
        Ok(None)
    } else {
        parse_pos_ms(t).map(Some)
    }
}

pub fn parse_trial_ms(s: &str) -> Result<Vec<f64>, String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(parse_pos_ms)
        .collect()
}

pub fn downsample_indices(
    meta: &[(Uuid, bool, bool)],
    max: usize,
    sel: Option<Uuid>,
) -> Vec<usize> {
    if meta.len() <= max || max == 0 {
        return (0..meta.len()).collect();
    }
    let sel_i = sel.and_then(|rid| meta.iter().position(|(id, _, _)| *id == rid));
    if max == 1 {
        return sel_i
            .or_else(|| meta.iter().rposition(|(_, _, rec)| *rec))
            .or_else(|| meta.len().checked_sub(1))
            .into_iter()
            .collect();
    }
    let (last, mut keep) = (meta.len() - 1, BTreeSet::new());
    let push = |keep: &mut BTreeSet<usize>, i: usize| {
        if keep.len() < max {
            keep.insert(i);
        }
    };
    for i in [
        sel_i,
        Some(last),
        meta.iter().rposition(|(_, _, rec)| *rec),
        Some(0),
    ]
    .into_iter()
    .flatten()
    {
        push(&mut keep, i);
    }
    for i in (0..meta.len()).rev().filter(|&i| meta[i].1 || meta[i].2) {
        push(&mut keep, i);
    }
    if keep.len() < max {
        let slots = max - keep.len();
        for s in 1..=slots {
            push(&mut keep, (s * last) / (slots + 1));
        }
        for i in (0..meta.len()).rev() {
            push(&mut keep, i);
        }
    }
    keep.into_iter().collect()
}

pub fn preview_cache_payloads(worst: bool) -> (String, Vec<(Uuid, String, &'static str)>, String) {
    const ARM: &str = "7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6";
    const AEV: &str = "11111111-1111-1111-1111-111111111111";
    const PAR: &str = "22222222-2222-2222-2222-222222222222";
    const PEV: &str = "33333333-3333-3333-3333-333333333333";
    const HA: &str = concat!(
        r#"{"submissions":[{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1","solverUsername":"preview-alice","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","officialScoreExact":"2.45"},"#,
        r#"{"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2","#,
        r#""benchmarkId":"7fad96f1-b6aa-4799-9fa9-39ea77e9ebf6","#,
        r#""evaluationId":"11111111-1111-1111-1111-111111111111","#,
        r#""solverAccountId":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb2","solverUsername":"preview-bob","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","promotionStatus":"promoted","#,
        r#""officialScoreExact":"1.82"}]}"#
    );
    const HP: &str = concat!(
        r#"{"submissions":[{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc1","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd1","solverUsername":"pareto-fast","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:01:00Z","promotionStatus":"promoted","#,
        r#""objectiveScores":[1.4,92.5]},{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc2","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd2","solverUsername":"pareto-accurate","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:02:00Z","objectiveScores":[2.8,97.1]},"#,
        r#"{"id":"cccccccc-cccc-cccc-cccc-ccccccccccc3","#,
        r#""benchmarkId":"22222222-2222-2222-2222-222222222222","#,
        r#""evaluationId":"33333333-3333-3333-3333-333333333333","#,
        r#""solverAccountId":"dddddddd-dddd-dddd-dddd-ddddddddddd3","solverUsername":"pareto-dominated","#,
        r#""status":"accepted","createdAt":"2026-01-01T00:03:00Z","objectiveScores":[3.5,90.0]}]}"#
    );
    let nm = if worst {
        "labinius-fast-arm-preview-with-very-long-unbreakable-benchmark-identifier"
    } else {
        "labinius-fast-arm"
    };
    let cat = format!(
        concat!(
            r#"{{"benchmarks":[{{"id":"{0}","name":"{1}","status":"open","hidden":false,"activeEvaluationId":"{2}","#,
            r#""mode":"scalar","direction":"-","currentBestScoreExact":"1.82","editablePaths":["solution-arm"]}},"#,
            r#"{{"id":"{3}","name":"kv-cache-pareto-preview","status":"open","hidden":false,"activeEvaluationId":"{4}","#,
            r#""mode":"pareto","objectives":[{{"name":"Latency (ms)","direction":"-"}},"#,
            r#"{{"name":"Accuracy (%)","direction":"+"}}],"editablePaths":["solution"]}}]}}"#
        ),
        ARM, nm, AEV, PAR, PEV
    );
    let histories = vec![
        (
            Uuid::parse_str(ARM).expect("uuid"),
            format!("{AEV}:scalar:-"),
            HA,
        ),
        (
            Uuid::parse_str(PAR).expect("uuid"),
            format!("{PEV}:pareto:-+"),
            HP,
        ),
    ];
    (cat, histories, "2026-01-01T00:00:00Z".into())
}

pub fn build_yukon_chat_prompt(tid: &str, title: &str, measure: &str, reqs: &str) -> String {
    format!(
        "Isolated Yukon research brief (personal AI Profile & Memory excluded):\n\
         Track: {title} ({tid})\nMeasure: {measure}\nHardware notes: {reqs}\n\
         Help design a falsifiable optimization hypothesis and local 5-trial test plan."
    )
}
