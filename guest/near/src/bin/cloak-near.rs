//! Stdio JSON-lines helper for NEAR AI Cloud and Phala (`cloak_near::respond`).

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::time::Duration;

use cloak_near::{respond, Kept, PhalaPins, Pins};

const PINS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../reference/near-pins.json"));
const PHALA_PINS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../reference/phala-pins.json"));
const INTEL_AGE: Duration = Duration::from_secs(60 * 60);

fn main() -> ExitCode {
    if std::env::args_os().len() > 1 {
        eprintln!("usage: cloak-near (no arguments: requests come on standard input)");
        return ExitCode::from(2);
    }
    let pins: Pins = match serde_json::from_str(PINS) {
        Ok(p) => p,
        Err(e) => { eprintln!("cloak-near: the pins file: {e}"); return ExitCode::FAILURE; }
    };
    let phala_pins: PhalaPins = match serde_json::from_str(PHALA_PINS) {
        Ok(p) => p,
        Err(e) => { eprintln!("cloak-near: the Phala pins file: {e}"); return ExitCode::FAILURE; }
    };
    let mut kept = Kept::new(INTEL_AGE).expect("an hour is within a day");
    let (mut input, mut output, mut line) = (io::stdin().lock(), io::stdout().lock(), Vec::new());
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => return ExitCode::SUCCESS,
            Ok(_) => {}
            Err(e) => { eprintln!("cloak-near: reading standard input: {e}"); return ExitCode::FAILURE; }
        }
        if let Err(e) = writeln!(output, "{}", respond(&line, &pins, &phala_pins, &mut kept)).and_then(|()| output.flush()) {
            eprintln!("cloak-near: writing standard output: {e}");
            return ExitCode::FAILURE;
        }
    }
}
