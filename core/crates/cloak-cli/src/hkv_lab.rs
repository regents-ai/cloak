use clap::{Args, Subcommand};
use cloak_core::hkv_lab::{analyze, plan};
use serde::Serialize;
use serde_json::json;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Args)]
pub(super) struct Report {
    /// Local NDJSON trial report.
    #[arg(long)]
    file: PathBuf,
    /// Explicitly selected host and run record. No adjacent files are read.
    #[arg(long)]
    evidence: Option<PathBuf>,
    /// Return 3 unless the record corroborates a matched hardware pair.
    #[arg(long)]
    require_hardware: bool,
}

#[derive(Debug, Subcommand)]
pub(super) enum Action {
    /// Print a preset without running inference.
    Plan {
        #[arg(long)]
        profile: String,
    },
    /// Check the report and return counts.
    Validate(Report),
    /// Compare matching arms and explain omissions.
    Compare(Report),
}

fn output(value: &impl Serialize, compact: bool, code: u8) -> ExitCode {
    let mut out = io::stdout().lock();
    let written = if compact {
        serde_json::to_writer(&mut out, value)
    } else {
        serde_json::to_writer_pretty(&mut out, value)
    };
    if written.is_err() || writeln!(out).is_err() {
        return ExitCode::from(4);
    }
    ExitCode::from(code)
}

pub(super) fn invalid(field: &'static str) -> ExitCode {
    output(
        &json!({"error":{"code":"invalid_arguments","field":field,"row":0}}),
        true,
        2,
    )
}

pub(super) fn run(action: Action, compact: bool) -> ExitCode {
    let summary = matches!(action, Action::Validate(_));
    let args = match action {
        Action::Plan { profile } => {
            return plan(&profile)
                .map_or_else(|| invalid("profile"), |value| output(&value, compact, 0));
        }
        Action::Validate(args) | Action::Compare(args) => args,
    };
    let report = match analyze(
        &args.file,
        args.evidence.as_deref(),
        &AtomicBool::new(false),
    ) {
        Ok(report) => report,
        Err(error) => {
            let code = if error.code == "io_error" { 4 } else { 2 };
            return output(&json!({"error":error}), compact, code);
        }
    };
    let code = if args.require_hardware && report.eligible_paired_count == 0 {
        3
    } else {
        0
    };
    if !summary {
        return output(&report, compact, code);
    }
    output(
        &json!({
            "schema":"cloak-hkv-validation/1",
            "accepted_rows":report.accepted_rows,
            "source":report.source,
            "counts":report.counts,
            "eligible_hardware_rows":report.eligible_hardware_rows,
            "eligible_paired_count":report.eligible_paired_count,
            "decision":report.decision,
        }),
        compact,
        code,
    )
}
