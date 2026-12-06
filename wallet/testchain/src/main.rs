//! Developer tool: a local chain with RAILGUN and test USDC for the Cloak wallet engine.
//!
//! `cloak-wallet-testchain --file <path>` starts anvil, deploys RAILGUN and test USDC, writes the
//! test-chain file, prints one ready line and runs until SIGINT, SIGTERM or end of standard
//! input. It then removes the file and stops anvil.

use std::{
    error::Error,
    ffi::OsString,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use alloy::{
    hex,
    network::TransactionBuilder,
    primitives::{Address, Bytes},
    providers::{DynProvider, Provider},
    rpc::types::TransactionRequest,
};
use kohaku_fork_kit::Fork;
use tokio::{
    io::AsyncReadExt,
    signal::unix::{SignalKind, signal},
};

type Failure = Box<dyn Error + Send + Sync>;

/// Creation code of `TestUsdc.sol`, compiled with solc 0.8.36 and `--optimize`.
const TEST_USDC: &str = include_str!("TestUsdc.bin");

fn main() -> ExitCode {
    let Some(file) = file_argument() else {
        eprintln!("usage: cloak-wallet-testchain --file <path>");
        return ExitCode::from(2);
    };
    if let Err(error) = add_foundry_to_path() {
        eprintln!("cloak-wallet-testchain: {error}");
        return ExitCode::FAILURE;
    }
    // Standard output carries only the ready line, so logs go to standard error.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cloak-wallet-testchain: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(&file));
    // A read of standard input cannot be cancelled; do not wait for it.
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cloak-wallet-testchain: {error}");
            ExitCode::FAILURE
        }
    }
}

fn file_argument() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next(), args.next()) {
        (Some(flag), Some(path), None) if flag == "--file" => Some(PathBuf::from(path)),
        _ => None,
    }
}

/// The app starts helpers with an empty environment, so anvil is also looked for where
/// foundryup installs it.
fn add_foundry_to_path() -> Result<(), std::env::JoinPathsError> {
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::home_dir() {
        paths.push(home.join(".foundry").join("bin"));
    }
    let path: OsString = std::env::join_paths(paths)?;
    // SAFETY: runs before the runtime or any other thread exists.
    unsafe { std::env::set_var("PATH", path) };
    Ok(())
}

async fn run(file: &Path) -> Result<(), Failure> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    let fork = Fork::spawn().await?;
    let provider = fork.provider();
    let deployment_block = provider.get_block_number().await? + 1;
    let railgun = fork.railgun().await?;
    let usdc = deploy_test_usdc(&provider).await?;
    let port = fork.rpc_url().port().ok_or("anvil reported no port")?;

    let description = serde_json::json!({
        "chainID": fork.chain_id(),
        "rpc": format!("http://127.0.0.1:{port}"),
        "instance": hex::encode(rand::random::<[u8; 8]>()),
        "pool": railgun.smart_wallet.to_checksum(None),
        "relayAdapt": railgun.relay_adapt.to_checksum(None),
        "weth": railgun.weth.to_checksum(None),
        "usdc": usdc.to_checksum(None),
        "deploymentBlock": deployment_block,
    });
    write_atomically(file, &format!("{description}\n"))?;
    println!("Test chain ready on port {port}.");

    let mut stdin = tokio::io::stdin();
    let mut buffer = [0u8; 256];
    let stdin_closed =
        async { while matches!(stdin.read(&mut buffer).await, Ok(read) if read > 0) {} };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        () = stdin_closed => {}
    }

    std::fs::remove_file(file)?;
    // Dropping the fork stops anvil.
    drop(fork);
    Ok(())
}

/// The app watches the folder for adds, removes and renames, so the file appears complete: it is
/// written to a temporary file in the same folder, flushed to disk and renamed into place.
fn write_atomically(file: &Path, contents: &str) -> std::io::Result<()> {
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let mut out = File::create(&temporary)?;
    out.write_all(contents.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&temporary, file)
}

async fn deploy_test_usdc(provider: &DynProvider) -> Result<Address, Failure> {
    let code: Bytes = TEST_USDC.trim().parse()?;
    let receipt = provider
        .send_transaction(TransactionRequest::default().with_deploy_code(code))
        .await?
        .get_receipt()
        .await?;
    Ok(receipt
        .contract_address
        .ok_or("the test USDC deployment returned no address")?)
}
