//! The kit is the single source of presets for both the CLI and the external experiment.
use serde_json::Value;
use std::sync::LazyLock;

pub(super) static PLAN: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../tests/hkv/contracts/hkv-plan-v1.json"
    ))
    .expect("checked-in HKV plan")
});

/// Return just the selected profile. A plan never resolves a model or starts a worker.
pub fn plan(profile: &str) -> Option<Value> {
    let selected = PLAN["profiles"].get(profile)?;
    let mut result = PLAN.clone();
    result["profiles"] = serde_json::json!({profile: selected});
    Some(result)
}

use super::{Record, trial::Trial};

impl Trial {
    pub(super) fn planned(&self, run: Option<&Record>) -> bool {
        let c = &self.case;
        let profile = match (c.workload.as_str(), c.target_total_tokens) {
            ("resume", _) => "resume",
            ("switch" | "concurrent", _) => "capacity",
            (_, 4096) => "smoke",
            (_, 1048576) => "stress",
            _ => "paired",
        };
        let p = &PLAN["profiles"][profile];
        let contains = |values: &Value, choice: &str| {
            values
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v == choice))
        };
        let scored = matches!(
            c.workload.as_str(),
            "retrieval" | "revision" | "tools" | "project"
        );
        let defaults = &PLAN["defaults"];
        let budget = if scored {
            &defaults["quality_output_budget"]
        } else {
            &p["output_budget"]
        };
        let start = if profile == "resume" {
            contains(&p["starts_by_arm"][&self.arm], &c.start)
        } else {
            c.start == "fresh"
        };
        let expected = p["active_decoders_by_workload"]
            .get(&c.workload)
            .unwrap_or(&defaults["active_decoders"]);
        run.is_none_or(|r| r.profile == profile)
            && start
            && contains(&p["arms"], &self.arm)
            && contains(&p["workloads"], &c.workload)
            && p["target_total_tokens"]
                .as_array()
                .is_some_and(|sizes| sizes.iter().any(|v| *v == c.target_total_tokens))
            && *budget == c.output_budget
            && *expected == c.active_decoders
            && *p.get("sessions").unwrap_or(&defaults["sessions"]) == c.sessions
            && (!scored
                || (self.trial_index == 1
                    && ((profile == "paired"
                        && c.case_id < 20
                        && matches!(c.seed, 17 | 29 | 53 | 83 | 101))
                        || (profile != "paired" && c.seed == 17 && c.case_id == 0))))
            && self.trial_index <= p["repetitions"].as_u64().unwrap_or(0) as u32
            && (c.workload != "resume" || self.resume_observed())
    }

    pub(super) fn resume_observed(&self) -> bool {
        let restored = matches!(self.case.start.as_str(), "reopen" | "restart");
        self.metric("generated_tokens").is_some_and(|n| n >= 32)
            && [
                "load_us",
                "prefill_us",
                "first_generated_us",
                "first_visible_us",
                "end_to_end_visible_us",
            ]
            .iter()
            .all(|name| self.metric(name).is_some())
            && self
                .quality
                .as_ref()
                .and_then(|q| q.continuation_match)
                .is_some()
            && if restored {
                self.metric("save_us").is_some() && self.metric("open_us").is_some()
            } else {
                self.metric("evaluated_prefix_tokens") == Some(u64::from(self.case.prefix_tokens))
                    && self.metric("reused_prefix_tokens") == Some(0)
            }
    }
}
