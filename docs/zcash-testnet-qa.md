# Zcash Private Funds — Testnet Beta QA Guide

This guide documents the compiled **`cloak-zcash-wallet`** worker binary, its pinned SHA-256 digest, local staging paths (gitignored), slim Runtime Pack 4 (`anon_funds_zcash`) packaging, and live macOS `sandbox-exec` + Tauri Rust testnet QA procedures.

For the user-facing & architectural overview (custody isolation, Tor-first routing, recovery, and threat model), see [Zcash Private Funds Wallet](zcash-wallet.md).

## Compiled Worker Artifact & SHA-256 Pin

| Field | Value |
| --- | --- |
| Source binary | `$CLOAK_ZCASH_WALLET_REPO/target/release/cloak-zcash-wallet` |
| Architecture | `Mach-O 64-bit executable arm64` (~11 MB, links only `/usr/lib/libiconv.2.dylib` & `/usr/lib/libSystem.B.dylib`) |
| Exact SHA-256 pin | `0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07` |
| Tauri local staging (gitignored) | `windows/src-tauri/target/cloud-binaries/cloak-zcash-wallet` |
| macOS pack staging (gitignored) | `app/build/staging/anon_funds_zcash/cloak-zcash-wallet` |

> **Never commit the compiled `cloak-zcash-wallet` binary into git.** Both `windows/src-tauri/target/` and `app/build/` are gitignored; `git status -s` must stay clean after staging.

## Staging Locally for QA

```sh
export CLOAK_ZCASH_WALLET_REPO="/path/to/cloak-zcash-wallet"
export CLOAK_ZCASH_WALLET_BIN="$CLOAK_ZCASH_WALLET_REPO/target/release/cloak-zcash-wallet"
export CLOAK_ZCASH_WALLET_SHA256="0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07"

# Verify SHA-256 matches pin before staging
shasum -a 256 "$CLOAK_ZCASH_WALLET_BIN"

# Stage into gitignored local Tauri & macOS staging paths
mkdir -p windows/src-tauri/target/cloud-binaries app/build/staging/anon_funds_zcash
install -m 0755 "$CLOAK_ZCASH_WALLET_BIN" windows/src-tauri/target/cloud-binaries/cloak-zcash-wallet
install -m 0755 "$CLOAK_ZCASH_WALLET_BIN" app/build/staging/anon_funds_zcash/cloak-zcash-wallet
```

## macOS Slim Runtime Pack 4 (`anon_funds_zcash`) & Production Exclusion

- `app/build.sh` automatically packages Runtime Pack 4 (`Cloak-Runtime-anon-funds-zcash-<sha8>.tar.gz`) when `CLOAK_ZCASH_WALLET_BIN` points to the compiled binary, signs it, and passes it to `app/manifest.py --runtime-packs`.
- `app/manifest.py` pins `zcash_wallet` (`anon_funds_zcash/cloak-zcash-wallet`) with its exact SHA-256 inside `Contents/Resources/manifest.json` while keeping the binary **outside** the slim `Cloak.app` bundle.
- `python3 scripts/verify_prod_exclusion.py <path/to/Cloak.app>` must report `PROD_EXCLUSION_OK` (zero dev testchain, Node/JS worker, or `.wasm`/`.zkey` artifacts).

### macOS Dev QA Launch (`Cloak Dev <Letter>.app` / `DEBUG`)

In production release builds, `ZcashWallet` only accepts the manifest-pinned Runtime Pack 4 binary (`anon_funds_zcash`). In `DEBUG` or `-DCLOAK_SHIELDED_WALLET_DEV` dev builds (built via `./app/build.sh dev <Letter>`), you can run against a locally staged binary while keeping strict fail-closed SHA-256 verification:

```sh
CLOAK_ZCASH_WALLET_BIN="$CLOAK_ZCASH_WALLET_REPO/target/release/cloak-zcash-wallet" \
CLOAK_ZCASH_WALLET_SHA256="0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07" \
open "/Applications/Cloak Dev A.app"
```

If `CLOAK_ZCASH_WALLET_SHA256` is omitted or differs from the on-disk binary hash, `SandboxedZcashTransport.verifyBinaryPin` fails closed before spawning `/usr/bin/sandbox-exec`.

## Tauri Rust Local QA (`windows/src-tauri`)

- When `windows/src-tauri/target/cloud-binaries/cloak-zcash-wallet` is staged, `windows/src-tauri/build.rs` computes its real SHA-256 into `OUT_DIR/pins.rs` under `pins::ZCASH_WALLET` (`0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07`). When absent, `pins.rs` omits `ZCASH_WALLET` cleanly and launch fails closed unless a debug/compile-time `CLOAK_ZCASH_WALLET_SHA256` pin is provided.
- `verify_zcash_sidecar_pin` rejects missing pins, hash mismatches (constant-time comparison), directories, and symlinks (`symlink_metadata`).

## Live Real-Binary Testnet QA Commands

### 1. macOS Swift `sandbox-exec (deny network*)` Live QA

```sh
cd app && \
CLOAK_FFI_PROFILE=release \
CLOAK_ZCASH_WALLET_BIN="$CLOAK_ZCASH_WALLET_REPO/target/release/cloak-zcash-wallet" \
CLOAK_ZCASH_WALLET_SHA256="0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07" \
swift test --filter ZcashWalletTests
```

Verifies:
- `SandboxedZcashTransport.verifyBinaryPin` accepts `0a83c465...` and rejects tampered pins (`0000...`) and symlinks.
- Real `cloak-zcash-wallet` spawns under `/usr/bin/sandbox-exec` with `(deny network*)` + loopback tunnel port.
- Live JSON-RPC sequence: `WalletCapabilities` (`sqlcipherEnforced == true`, `supportsSaplingSpends == false`, `networks == ["testnet"]`), `CreateWallet` (24-word BIP-39 mnemonic, shielded-only `utest1...` UA, `useQsk == true`), `GetBalances` (0/0), `NewReceiveAddress` (`utest1...`, `shieldedOnly == true`), `ValidatePaymentRequest` (valid UA; transparent address + memo fails closed), `ExportRecovery` (`regents-cloak-zcash-recovery` v1, non-empty `envelopeBase64`), `LockWallet`, `Disconnect`, fresh-process `OpenWallet` (rejects wrong DB key; succeeds with real DB key), and `Disconnect`.
- Raw-byte scan of the resulting SQLCipher `.sqlite` file confirms **0** `SQLite format 3` plaintext headers and **0** plaintext addresses on disk.

### 2. Tauri Rust `ChildZcashTransport` + `ZcashEngineClient` Live QA

```sh
cd windows/src-tauri && \
CLOAK_ZCASH_WALLET_BIN="$CLOAK_ZCASH_WALLET_REPO/target/release/cloak-zcash-wallet" \
CLOAK_ZCASH_WALLET_SHA256="0a83c4651006007f9f94971114389406776bcaebdb5442e2243ac608343fbd07" \
cargo test --lib zcash_wallet
```

Verifies:
- `pins::expected_sha256(pins::PINS, pins::ZCASH_WALLET)` matches `0a83c465...` when staged in `target/cloud-binaries/cloak-zcash-wallet`.
- `verify_zcash_sidecar_pin` accepts the pinned binary and rejects wrong pins and symlinks.
- Live `ChildZcashTransport::spawn` + `ZcashEngineClient` executes `WalletCapabilities`, `CreateWallet`, `GetBalances`, `NewReceiveAddress`, `ExportRecovery`, `LockWallet`, `Disconnect`, and fresh-process `OpenWallet` + `Disconnect` in an ephemeral tempdir, plus raw SQLCipher ciphertext inspection.
