//! Development probe for NEAR AI Cloud hardware proofs (Intel TDX + ITA GPU)
//! and for the proof of Phala's gateway.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cloak_near::{
    ask, fetch_collateral, fetch_ita_keys, fetch_ita_tokens, fetch_phala_attestation, fetch_phala_collateral,
    fetch_report, verify_gpu, verify_intel, verify_phala, FetchError, Kept, PhalaPins, Pins, Proxy, Route, Routes,
    SocksAddr, Stop,
};
use hex::encode as hex;
use serde_json::json;

const PINS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../reference/near-pins.json"));
const PHALA_PINS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../reference/phala-pins.json"));
const ATTEMPTS: u32 = 3;

fn main() -> ExitCode {
    let (mut socks, mut direct, mut phala, mut model, mut save, mut key_file, mut proof_age, mut repeat) =
        (None, false, false, None, None, None, None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socks" => match args.next().and_then(|a| a.parse::<SocketAddr>().ok()) { Some(a) => socks = Some(a), None => return usage() },
            "--direct" => direct = true,
            "--phala" => phala = true,
            "--model" => model = args.next(),
            "--save" => save = args.next().map(PathBuf::from),
            "--key-file" => key_file = args.next().map(PathBuf::from),
            "--proof-age" => match args.next().and_then(|a| a.parse::<u64>().ok()) { Some(s) => proof_age = Some(s), None => return usage() },
            "--repeat" => match args.next().and_then(|a| a.parse::<u32>().ok()) { Some(n) if n > 0 => repeat = Some(n), _ => return usage() },
            _ => return usage(),
        }
    }
    if socks.is_some() == direct || (phala && (model.is_some() || key_file.is_some() || proof_age.is_some() || repeat.is_some())) {
        return usage();
    }
    if phala {
        return match run_phala(socks, save) {
            Ok(()) => ExitCode::SUCCESS,
            Err(m) => { println!("Stopped: {m}"); ExitCode::FAILURE }
        };
    }
    let Some(model) = model else { return usage(); };
    if socks.is_some() == direct || (key_file.is_some() && save.is_some()) || (key_file.is_none() && (proof_age.is_some() || repeat.is_some())) {
        return usage();
    }
    match socks {
        Some(a) => println!("Route: Tor, through the SOCKS5 proxy at {a}, one circuit for NEAR and one for Intel"),
        None => println!("Route: direct, no Tor: NEAR and Intel see this Mac's internet address"),
    }
    let outcome = match key_file {
        Some(kf) => chat(socks, &model, &kf, proof_age.unwrap_or(0), repeat.unwrap_or(1)),
        None => {
            let t0 = Instant::now();
            let res = run(socks, &model, save);
            println!("In all: {:.1} s", t0.elapsed().as_secs_f64());
            res
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => { println!("Stopped: {m}"); ExitCode::FAILURE }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: cloak-near-probe (--socks HOST:PORT | --direct) (--model NAME [--save DIR | --key-file FILE [--proof-age SECONDS] [--repeat N]] | --phala [--save DIR])");
    ExitCode::from(2)
}

fn load_pins() -> Result<Pins, String> { serde_json::from_str(PINS).map_err(|e| format!("the pins file: {e}")) }

fn chat(socks: Option<SocketAddr>, model: &str, key_file: &Path, proof_age: u64, repeat: u32) -> Result<(), String> {
    let pins = load_pins()?;
    let key = std::fs::read_to_string(key_file).map_err(|e| format!("reading {}: {e}", key_file.display()))?;
    let mut kept = Kept::new(Duration::from_secs(3600)).expect("an hour is within a day");
    println!("Checking NEAR AI Cloud's proof for {model}, then sending \"ping\"\nProof age {proof_age} s; {repeat} ask(s)");
    let ids = [fresh_identity()?, fresh_identity()?];
    let routes = make_routes(socks, &ids);
    let body = json!({"model": model, "messages": [{"role": "user", "content": "ping"}]}).to_string();
    let mut stopped = 0;
    for n in 1..=repeat {
        println!("Ask {n} of {repeat}:");
        if let Err(s) = ask_once(&routes, model, key.trim(), body.as_bytes(), &pins, &mut kept, Duration::from_secs(proof_age)) {
            println!("Stopped: {s}");
            stopped += 1;
        }
    }
    if stopped == 0 { Ok(()) } else { Err(format!("{stopped} of {repeat} ask(s) got no reply")) }
}

fn ask_once(routes: &Routes, model: &str, key: &str, body: &[u8], pins: &Pins, kept: &mut Kept, proof_age: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    let outcome = ask(routes, model, key, body, pins, kept, proof_age);
    let took = t0.elapsed().as_secs_f64();
    match outcome {
        Ok(a) => {
            println!("The proof this went under passed {} s before the reply came", seconds_now()?.saturating_sub(a.proof_passed_at));
            println!("The proof passed for {} model instance(s) and the {} GPUs of one model server, model encryption key {}",
                a.proof.intel.instances, a.proof.gpu.gpus, hex(a.proof.intel.model_key));
            println!("NEAR answered 200 in {took:.1} s; the reply, every encrypted field opened:\n{}",
                serde_json::to_string_pretty(&a.reply).expect("JSON prints"));
            Ok(())
        }
        Err(stop @ (Stop::Connect(_) | Stop::Pin)) => { println!("The proof passed; nothing was sent to the chat endpoint ({took:.1} s)."); Err(stop.to_string()) }
        Err(stop @ (Stop::Send(_) | Stop::Status { .. } | Stop::Reply(_))) => { println!("The proof passed; the encrypted request went after it ({took:.1} s in all)."); Err(stop.to_string()) }
        Err(stop) => { println!("Nothing was sent to the chat endpoint ({took:.1} s)."); Err(stop.to_string()) }
    }
}

fn run(socks: Option<SocketAddr>, model: &str, save: Option<PathBuf>) -> Result<(), String> {
    let pins = load_pins()?;
    println!("Checking NEAR AI Cloud's proof for {model}");
    let ids = [fresh_identity()?, fresh_identity()?];
    let routes = make_routes(socks, &ids);
    let mut busy = 0;
    let fetched = loop {
        let t0 = Instant::now();
        match fetch_report(&routes.service, model) {
            Ok(f) => {
                println!("Report: {} bytes in {:.1} s on one connection; gateway TLS key {}", f.report.len(), t0.elapsed().as_secs_f64(), hex(f.spki_sha256));
                break f;
            }
            Err(FetchError::Busy { retry_after }) if busy + 1 < ATTEMPTS => {
                busy += 1;
                let w = retry_after.unwrap_or(1);
                println!("The gateway was busy (429); asking again in {w} s with a new nonce");
                sleep(Duration::from_secs(w));
            }
            Err(e) => return Err(format!("fetching the report: {e}")),
        }
    };
    if busy > 0 { println!("Busy answers before the report: {busy}"); }

    let t0 = Instant::now();
    let collateral = fetch_collateral(&routes.intel, &fetched.report).map_err(|e| format!("fetching Intel's collateral: {e}"))?;
    let fam_str = collateral.iter().map(|c| format!("{} {}", c.fmspc, c.ca)).collect::<Vec<_>>().join(", ");
    println!("Intel collateral: {} platform famil{} ({fam_str}), {} requests to Intel in {:.1} s",
        collateral.len(), if collateral.len() == 1 { "y" } else { "ies" }, collateral.len() * 4, t0.elapsed().as_secs_f64());

    let write = |name: &str, bytes: &[u8]| match &save {
        Some(dir) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(name), bytes)).map_err(|e| format!("saving {name} in {}: {e}", dir.display())),
        None => Ok(()),
    };
    write("report.json", &fetched.report)?;
    write("nonce.hex", hex(fetched.nonce).as_bytes())?;
    write("spki.hex", hex(fetched.spki_sha256).as_bytes())?;
    write("model.txt", model.as_bytes())?;
    write("collateral.json", &serde_json::to_vec(&collateral).map_err(|e| format!("encoding the collateral: {e}"))?)?;

    let proof = verify_intel(&fetched.report, &fetched.nonce, &fetched.spki_sha256, model, &collateral, &pins, seconds_now()?)
        .map_err(|r| format!("refused: {r}"))?;
    println!("Intel's side passed, for the gateway and each of {} model instance(s):", proof.instances);
    for line in [
        "the gateway's quote is genuine Intel TDX by Intel's chain, revocation lists and collateral, which is in date",
        "the gateway's platform is UpToDate and not in debug mode",
        "the gateway's quote ties its Ed25519 key to the TLS key on this connection and to our nonce",
        "the gateway sent back our nonce and the TLS key we saw",
        "the gateway's event log replays to its RTMR3, and its compose file matches MRCONFIGID",
        "the gateway's MRTD, RTMR0-2, MRCONFIGID, app-id, key-provider, mr-kms and os-image-hash are the pinned ones",
        "every model entry is for this model, and its encryption key is the key its quote binds",
        "every instance holds the same encryption key and has an instance id of its own, bound in RTMR3",
        "every instance's quote passes the same Intel, debug, report data, event log and compose checks",
        "every instance's measurements are a pinned model set, its compose file compared without the digits of its one INSTANCE_LABEL=gpu",
    ] { println!("  passed: {line}"); }
    let tcb_str = proof.model_tcb.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    println!("Gateway key: {}\nModel encryption key: {}\nIntel TCB status: gateway {}; instances {tcb_str}",
        hex(proof.gateway_key), hex(proof.model_key), proof.gateway_tcb);

    let t0 = Instant::now();
    let tokens = fetch_ita_tokens(&routes.service, model, &fetched.nonce)
        .map_err(|e| format!("fetching Intel Trust Authority's tokens from NEAR ({:.1} s): {e}", t0.elapsed().as_secs_f64()))?;
    println!("Intel Trust Authority's tokens, from NEAR under the same nonce: {} bytes in {:.1} s", tokens.len(), t0.elapsed().as_secs_f64());

    let t0 = Instant::now();
    let keys = fetch_ita_keys(&routes.intel)
        .map_err(|e| format!("fetching Intel Trust Authority's keys ({:.1} s): {e}", t0.elapsed().as_secs_f64()))?;
    println!("Intel Trust Authority's signing keys: {} bytes in {:.1} s", keys.len(), t0.elapsed().as_secs_f64());

    let checked_at = seconds_now()?;
    write("ita.json", &tokens)?;
    write("ita-keys.json", &keys)?;
    write("fetched-at.txt", checked_at.to_string().as_bytes())?;
    if let Some(dir) = &save {
        println!("Saved the report, nonce, TLS key hash, collateral, Intel's tokens and keys, and the time in {}", dir.display());
    }

    let gpu = verify_gpu(&tokens, &fetched.nonce, model, &proof, &keys, &pins, checked_at).map_err(|r| format!("refused: {r}"))?;
    println!("Intel Trust Authority's side passed, for the {} GPUs of one model server NEAR's gateway chose:", gpu.gpus);
    for line in [
        "the gateway's token and the GPU token are PS384-signed by a key Intel publishes, from Intel Trust Authority, in date",
        "in each, the gateway quote Intel appraised binds Intel's nonce with the gateway key, the TLS key and our nonce",
        "that quote has a pinned gateway's MRTD, RTMR0-2 and MRCONFIGID, Intel rates it UpToDate and not debuggable",
        "Intel's nonce was issued at most five minutes ago",
        "every GPU's evidence was made under SHA-256 of Intel's nonce, and the overall verdict is true",
        "every GPU has every boolean NVIDIA claim true, measres success, secure boot on, debugging disabled, and valid certificate chains with good OCSP answers",
    ] { println!("  passed: {line}"); }
    println!("Not checked: which of the model's servers those GPUs are in, the other servers' GPUs, that any GPU and quote are in one machine, the model workload, where the images came from, and the replies.");
    Ok(())
}

fn run_phala(socks: Option<SocketAddr>, save: Option<PathBuf>) -> Result<(), String> {
    let pins: PhalaPins = serde_json::from_str(PHALA_PINS).map_err(|e| format!("the Phala pins file: {e}"))?;
    println!("Checking Phala's gateway");
    let ids = [fresh_identity()?, fresh_identity()?];
    let routes = make_routes(socks, &ids);
    let t0 = Instant::now();
    let fetched = fetch_phala_attestation(&routes.service, false).map_err(|e| format!("fetching the attestation: {e}"))?;
    println!("Report: {} bytes in {:.1} s on one connection; gateway TLS key {}; {} {} {}", fetched.report.len(), t0.elapsed().as_secs_f64(),
        hex(fetched.spki_sha256), fetched.tls.protocol, fetched.tls.cipher_suite, fetched.tls.key_exchange);
    let collateral = fetch_phala_collateral(&routes.intel, &fetched.report).map_err(|e| format!("fetching Intel's collateral: {e}"))?;
    let fetched_at = seconds_now()?;
    if let Some(dir) = &save {
        let collateral = serde_json::to_vec(&collateral).map_err(|e| format!("encoding the collateral: {e}"))?;
        for (name, bytes) in [("report.json", fetched.report.clone()), ("nonce.hex", hex(fetched.nonce).into_bytes()),
            ("spki.hex", hex(fetched.spki_sha256).into_bytes()), ("collateral.json", collateral), ("fetched-at.txt", fetched_at.to_string().into_bytes())] {
            std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(name), bytes)).map_err(|e| format!("saving {name} in {}: {e}", dir.display()))?;
        }
        println!("Saved the report, nonce, TLS key hash, Intel's collateral and the time in {}", dir.display());
    }
    let proof = verify_phala(&fetched.report, &fetched.nonce, &fetched.spki_sha256, &collateral, &pins, fetched_at)
        .map_err(|r| format!("refused: {r}"))?;
    println!("Phala's gateway passed: keyset sha256:{}, valid until {}, app id {}, compose SHA-256 {}, declared source {} at {}, receipt keys {}",
        hex(proof.keyset_digest), proof.not_after, hex(&proof.app_id), hex(proof.compose_sha256), proof.repo_url, proof.repo_commit,
        proof.receipt_keys.iter().map(|(id, k)| format!("{id} {}", hex(k))).collect::<Vec<_>>().join(", "));
    Ok(())
}

fn make_routes<'a>(socks: Option<SocketAddr>, ids: &'a [String; 2]) -> Routes<'a> {
    let r = |id: &'a str| match socks {
        Some(addr) => Route::Tor(Proxy { addr: SocksAddr::Tcp(addr), user: id, password: "cloak" }),
        None => Route::Direct,
    };
    Routes { service: r(&ids[0]), intel: r(&ids[1]) }
}

fn fresh_identity() -> Result<String, String> {
    let mut b = [0u8; 8];
    rustls::crypto::aws_lc_rs::default_provider().secure_random.fill(&mut b).map_err(|_| "no randomness".to_string())?;
    Ok(hex(b))
}

fn seconds_now() -> Result<u64, String> {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).map_err(|e| e.to_string())
}
