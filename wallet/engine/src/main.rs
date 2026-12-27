//! `cloak-wallet`: reads one JSON request per line on standard input and answers on standard
//! output, as the contract in the workspace README describes.

use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cloak_wallet::{
    protocol::Line,
    session::{Report, Session},
};
use zeroize::{Zeroize, Zeroizing};

fn main() -> ExitCode {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    else {
        eprintln!("cloak-wallet: the runtime could not start");
        return ExitCode::FAILURE;
    };
    let mut session = Session::default();
    let stdout_closed = Arc::new(AtomicBool::new(false));
    let report_closed = Arc::clone(&stdout_closed);
    let report: Report = Arc::new(move |progress| {
        if !report_closed.load(Ordering::Relaxed) && !emit(&Line::Progress(&progress)) {
            report_closed.store(true, Ordering::Relaxed);
        }
    });
    let mut input = io::stdin().lock();
    // Room for an `open` line without growing, which would leave a copy of the secret behind.
    let mut line = String::with_capacity(4096);
    let mut exit = ExitCode::SUCCESS;
    loop {
        if stdout_closed.load(Ordering::Relaxed) {
            exit = ExitCode::FAILURE;
            break;
        }
        line.zeroize();
        match input.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => {
                eprintln!("cloak-wallet: standard input could not be read");
                exit = ExitCode::FAILURE;
                break;
            }
        }
        let result = runtime.block_on(session.handle(&line, &report));
        let ok = match result {
            Ok(reply) => emit(&Line::Ok(&reply)),
            Err(failure) => {
                eprintln!("cloak-wallet: {:?} at {}", failure.code, failure.place);
                emit(&Line::Error {
                    code: failure.code,
                    message: &failure.message,
                })
            }
        };
        if !ok {
            stdout_closed.store(true, Ordering::Relaxed);
            exit = ExitCode::FAILURE;
            break;
        }
    }
    line.zeroize();
    drop(session);
    exit
}

/// Writes one whole line to standard output, from any thread. Returns `false` if stdout closed
/// so the caller exits cleanly through `Drop` (zeroizing keys and reaping sandboxed workers).
fn emit(line: &Line) -> bool {
    // Room for a phrase reply without growing, which would leave a copy of the phrase behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(4096));
    serde_json::to_writer(&mut *bytes, line).expect("protocol lines always serialize");
    bytes.push(b'\n');
    let mut output = io::stdout().lock();
    if output
        .write_all(&bytes)
        .and_then(|()| output.flush())
        .is_err()
    {
        eprintln!("cloak-wallet: standard output is closed");
        return false;
    }
    true
}
