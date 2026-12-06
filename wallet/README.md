# Cloak shielded wallet engine

`cloak-wallet` is the helper program behind the Cloak Mac app's Shielded Wallet. It holds the
wallet's keys, keeps its RAILGUN private balances, and deposits, sends and withdraws on
Ethereum, Sepolia and a local test chain. The app owns the screens, the Keychain and the
network gate, and talks to the engine over the contract below.

The engine is built on [Kohaku](https://github.com/ethereum/kohaku-rs), the Ethereum
Foundation's Rust client libraries for privacy protocols. Kohaku's own README says the project
is a work in progress, is not ready for production use, and contains unaudited code. This
engine inherits that: it has not been audited either.

| Folder or file | What it is |
| --- | --- |
| `engine/` | `cloak-wallet`, and its checks in `engine/tests/wallet.rs` |
| `testchain/` | `cloak-wallet-testchain`, a developer tool that runs a local chain with RAILGUN and test USDC |
| `rust-toolchain.toml` | the Rust version every build uses |
| `notices.py` | writes `THIRD-PARTY-NOTICES.txt` |
| `THIRD-PARTY-NOTICES.txt` | the licences of everything linked into `cloak-wallet` |

## Contract

The app talks to one helper program, `cloak-wallet`, over its standard input and output. The
helper holds the wallet's keys; the app owns the screens, the Keychain and the network gate.
This section is the contract between the app and the engine. A change to it is a change to
both sides at once.

### Process

- Program: `cloak-wallet`, no arguments. Secrets never appear in arguments or environment.
- A session: the app starts the program, writes requests to stdin one JSON object per line, and
  reads stdout one JSON object per line. Requests are handled strictly one at a time, in order.
- Each request is answered by zero or more `{"progress": …}` lines, then exactly one final line:
  `{"ok": …}` or `{"error": {"code": "…", "message": "…"}}`.
- End of stdin: the program exits with status 0. Nothing but protocol lines goes to stdout.
  Diagnostics go to stderr and never contain a secret, a note, an amount or an address.
- The app may kill the process at any time (cancel, window closed). Saved state must survive
  that: state is written to a temporary file and renamed, only at the end of an operation.
- `message` is one plain sentence a person can read on screen: no jargon, no codes, no stack
  traces ("That address is not a private address.", "Not enough USDC in the public wallet.").

### Network access

- In the app the helper runs under `sandbox-exec` with all network denied except loopback TCP to
  the ports the app names. HTTPS reaches the outside only through the app's tunnel: the app
  sets `HTTPS_PROXY=http://127.0.0.1:<port>` in the helper's environment and the tunnel accepts
  `CONNECT host:443` only for the hosts of the selected network (below). The helper must use
  HTTP clients that honour `HTTPS_PROXY` (reqwest does by default) and must not disable proxies.
- Plain `http://127.0.0.1:<port>` (the test chain) is reached directly, never through the proxy.
- Run from a terminal with no `HTTPS_PROXY`, the helper simply uses the network directly.

Hosts per network (the app's allow-list):

| Network | chainID | RPC | Other hosts |
| --- | --- | --- | --- |
| Ethereum | 1 | `https://ethereum-rpc.publicnode.com` | `rail-squid.squids.live`, `ppoi.fdi.network`, `raw.githubusercontent.com` |
| Sepolia | 11155111 | `https://ethereum-sepolia-rpc.publicnode.com` | same three |
| Test chain | 31337 | `http://127.0.0.1:<port>` from the test-chain file | `raw.githubusercontent.com` |

### Values

- Amounts are strings of base-unit decimal integers (`"1000000"` is 1 USDC). Never floats.
- A token is its ERC-20 contract address as a `0x` checksummed string; `null` means ETH itself
  (only for public balances and for deposits).
- Addresses: private `0zk…` (RAILGUN), public `0x…` checksummed.

`Network`:

```json
{"chainID": 1, "rpc": "https://ethereum-rpc.publicnode.com"}
{"chainID": 31337, "rpc": "http://127.0.0.1:8545", "testChain": { …the test-chain file, verbatim… }}
```

`Snapshot` (what the wallet holds, as of `block`):

```json
{
  "block": 26559011,
  "private": [
    {"token": "0xA0b8…eB48", "symbol": "USDC", "decimals": 6, "available": "997500", "pending": "0"}
  ],
  "public": [
    {"token": null, "symbol": "ETH", "decimals": 18, "amount": "10000000000000000000"},
    {"token": "0xA0b8…eB48", "symbol": "USDC", "decimals": 6, "amount": "999000000"}
  ]
}
```

- `private` always has a USDC row first (zeros when empty), then every other token held, by symbol.
  `available` can be spent now. `pending` is held but not yet spendable (its innocence proof is
  not valid yet on a network that requires one). On the test chain `pending` is always `"0"`.
- `public` is empty for a viewing-key wallet. Otherwise it is ETH, then USDC.

`Action`:

```json
{"kind": "deposit",  "token": "0x…" , "amount": "1000000"}            // public → private; token null = ETH
{"kind": "send",     "token": "0x…", "amount": "250000", "to": "0zk…"} // private → private
{"kind": "withdraw", "token": "0x…", "amount": "500000", "to": "0x…"}  // private → public
```

`amount` is what leaves the sender's balance for deposit and withdraw, and what the recipient
receives for send.

`Quote`:

```json
{
  "action": { … },
  "protocolFee": "2500",        // taken by the RAILGUN contract, in the action's token
  "arrives": "997500",          // what lands at the destination, in the action's token
  "networkFee": "1234500000000000", // upper bound in wei, summed over every transaction sent
  "transactions": [ {"gasLimit": "…", "maxFeePerGas": "…", "maxPriorityFeePerGas": "…"} ]
}
```

The app shows `action`, `protocolFee`, `arrives` and `networkFee`, and passes the whole object
back untouched. The engine treats a returned quote as untrusted: it recomputes amounts from
`action` and uses the gas figures only as the exact limits of the transactions it signs, so the
network fee shown is a true ceiling.

### Requests

#### `{"op": "phrase"}`

Allowed at any time, needs no network. `{"ok": {"phrase": "twelve english words …"}}`: a new
BIP-39 recovery phrase from the system's secure random source.

#### `{"op": "open", "secret": …, "network": Network, "stateDirectory": "/abs/dir"}`

`secret` is `{"phrase": "…"}` or `{"viewingKey": "<hex>"}` (a RAILGUN shareable viewing key).
Must be the first request other than `phrase`, and may be sent only once per process. Uses no
network. Loads saved state for this wallet and network if there is any.

```json
{"ok": {"walletID": "<64 hex>", "privateAddress": "0zk…", "publicAddress": "0x…", "canSend": true,
        "snapshot": null}}
```

- `walletID`: SHA-256 over the viewing public key then the spending public key; the same for a
  phrase and for the viewing key exported from it.
- `publicAddress` is `null` and `canSend` is `false` for a viewing-key wallet.
- `snapshot` is the last saved `Snapshot`, or `null` when this wallet has never synced here.
- State file: `<stateDirectory>/<walletID>-<chainID>.state` (test chain:
  `<walletID>-31337-<instance>.state`, and opening removes this wallet's files for other
  instances). Encrypted with AES-256-GCM under a key derived from the viewing private key.

#### `{"op": "sync"}`

Brings the wallet up to the chain's current block, submits any innocence proofs that are due,
reads public balances, saves state. Progress: `{"progress": {"block": N, "target": M}}`.
Result: `{"ok": Snapshot}`.

#### `{"op": "quote", "action": Action}`

Checks the action against current balances and returns `{"ok": Quote}`. Signs nothing, sends
nothing.

#### `{"op": "send", "quote": Quote}`

Builds, proves, checks and sends the action, waits until it is in a block, syncs and saves.
Progress: `{"progress": {"step": "proving"}}`, `{"progress": {"step": "sending"}}`,
`{"progress": {"step": "confirming"}}`. Before anything is broadcast the engine has verified
the proof locally and simulated every transaction against the chain; a failure of either sends
nothing. Result: `{"ok": {"transactions": ["0x<hash>", …], "snapshot": Snapshot}}`.

#### `{"op": "faucet"}`

Test chain only: gives the wallet's public address 10 test ETH and 1,000 test USDC.
Result: `{"ok": Snapshot}`.

### Error codes

| code | meaning |
| --- | --- |
| `invalid-request` | malformed request, unknown op, or `open` missing or repeated |
| `invalid-secret` | the phrase or viewing key is not valid |
| `state-unreadable` | saved state exists but cannot be decrypted or read |
| `network` | a service could not be reached or answered wrongly |
| `wrong-chain` | the RPC endpoint is on a different chain than `chainID` |
| `view-only` | quote or send on a viewing-key wallet |
| `invalid-address` | `to` is not a valid address of the kind the action needs |
| `invalid-amount` | zero, not a number, or too small to cover the protocol fee |
| `insufficient-funds` | not enough of the token, or not enough ETH for the network fee |
| `rejected` | the proof check or the simulation failed; nothing was sent |
| `reverted` | a transaction was mined but failed |
| `not-test-chain` | `faucet` on a real network |
| `internal` | anything else |

### Test-chain file

Written by the developer tool `cloak-wallet-testchain --file <path>` once the chain is ready,
removed when it stops. It is written to a temporary file in the same folder and renamed into
place, so a reader never sees it half-written. The tool stops on SIGINT, SIGTERM or end of file
on its standard input:

```json
{"chainID": 31337, "rpc": "http://127.0.0.1:53211", "instance": "<16 hex, new on every start>",
 "pool": "0x…", "relayAdapt": "0x…", "weth": "0x…", "usdc": "0x…", "deploymentBlock": 3}
```

## How the engine meets the contract

**Keys.** Only 12-word English recovery phrases are accepted. The RAILGUN spending and viewing
keys are derived as the official RAILGUN engine derives them (`m/44'/1984'/0'/0'/0'` and
`m/420'/1984'/0'/0'/0'` on RAILGUN's hardened Baby Jubjub variant of BIP-32); a unit test checks
both, and the private address, against vectors generated by the official
`@railgun-community/engine` 9.6.0 that Kohaku publishes in its test fixtures. The public account is the phrase's
standard Ethereum account, `m/44'/60'/0'/0/0`. A shareable viewing key is the hex of a
MessagePack map holding `vpriv` and `spub`, as RAILGUN wallets export it.

**State.** One file per wallet and network, sealed with AES-256-GCM and a random nonce under
SHA-256 of a fixed label and the viewing private key. It holds Kohaku's checkpoint (the trees
and notes), the last Snapshot and the token symbols read so far. The folder is created readable
by this user only; the file is written to a temporary name and renamed, after an operation has
finished. Two processes on the same file: the last to save wins.

**Networks.** On Ethereum and Sepolia the engine uses Kohaku's wallet with Private Proofs of
Innocence. Kohaku reads the RAILGUN history from the RAILGUN Subsquid indexer, reads any range
the indexer cannot serve from the RPC endpoint, checks every tree root it builds against the
contract, and reads and submits innocence proofs through `ppoi.fdi.network`. On the test chain
it uses Kohaku's core wallet, reading events from the chain itself, without innocence proofs.

**Sync and progress.** Kohaku has no progress callback, so the engine syncs in steps of blocks.
After every step Kohaku checks each tree root against the contract, so a step has a fixed cost
and steps are sized to take about eight seconds: 10,000 blocks at first, then each step scaled by
how long the last one took, to between half and four times its size, never under 100 blocks. A
progress line follows each step, and the last line is repeated every two seconds, from its own
task, while a step or the innocence-proof refresh is still running. The sync that ends a `send`
reports no progress.

A sync goes to the chain's current block, refreshes the innocence proofs and submits those that
are due, then syncs the blocks that arrived meanwhile and reads the balances at that block. Public
RPC nodes keep only recent state (about 128 blocks), and a first sync can take far longer than
that, so the balances are read at a block seconds old. On Ethereum and Sepolia, notes received
in those last blocks show as `pending` until the next sync refreshes their proofs.

**Quotes.** The protocol fee is the RAILGUN pool's own current figure, read from the contract
at quote time: `shieldFee()` for a deposit, `unshieldFee()` for a withdraw, in basis points,
taken from the amount and rounded down as the contract does. A private send pays none. Gas for
a deposit comes from simulating its transactions in order (an approval, when the allowance is
too small, then the shield) with `eth_simulateV1` on the latest block. Gas for a send or
withdraw comes from `eth_estimateGas` on the transaction carrying a dummy proof, sent from the
address the RAILGUN contract lets skip the proof check. Each gas limit is the gas used plus a
fifth; `networkFee` is the sum of each limit times the maximum fee per gas. An approval is for
the exact amount.

**Sends.** The engine checks the quote's gas figures and recomputes everything else from its
action. It reads the pool's fee again: when the fee recomputed from the action no longer equals
the quote's `protocolFee` and `arrives`, it answers `rejected`, "This quote is out of date. Get
a new quote." It then builds and proves the transaction (Kohaku verifies every proof locally),
simulates all the transactions together with `eth_simulateV1` from the public account on the
latest block, broadcasts them in nonce order, waits up to ten minutes for each receipt, syncs to
the chain's current block and saves. Nothing about an unconfirmed transaction is saved; if
the process dies after broadcasting, the next sync shows the result.

**Circuit files.** Kohaku downloads them on first use from its pinned commit of
`kohaku-artifacts` on `raw.githubusercontent.com` and keeps them in memory for the life of the
process. Kohaku does not check their hashes; every proof is verified locally and again by the
contract.

**Diagnostics.** A failed request writes one line to stderr naming the error code and the step
that failed, such as `cloak-wallet: Network at eth_chainId`. Kohaku logs through `tracing`; the
engine installs no subscriber, so none of it is printed.

**Secrets.** Phrases, viewing keys, the state key, request lines and reply lines are zeroed when
dropped. Copies the engine cannot reach remain: inside the BIP-39 and HD-key libraries, in
Kohaku's key types (which are `Copy`), in the standard library's stdin buffer, and in the JSON
library's buffer when a string needs unescaping.

## Build

Run every command from this folder (`wallet/`):

```sh
nice -n 10 cargo build --release --locked -j 6
```

The binaries are `target/release/cloak-wallet` and `target/release/cloak-wallet-testchain`.
Build the release profile only: proving without optimisation is unusably slow.

`rust-toolchain.toml` pins Rust 1.97.1. The engine's Ethereum library, alloy 2.4.1, needs Rust
1.94.1 or newer, and this Mac's default toolchain was 1.93.0. Pinning one version gives every
build the same compiler. rustup reads the pin from the folder a command runs in, which is why
builds run from here, as `app/build.sh` does.

`Cargo.lock` is committed and builds use `--locked`. After a dependency change, rebuild once
without `--locked`, then regenerate the notices:

```sh
uv run --no-project python notices.py
```

## Test chain

`cloak-wallet-testchain` needs `anvil` from [Foundry](https://getfoundry.sh), on `PATH` or in
`~/.foundry/bin`.

```sh
target/release/cloak-wallet-testchain --file /tmp/cloak-test-chain.json
```

It starts anvil on a free port, deploys RAILGUN (Kohaku's fork kit, shield and unshield fees of
25 basis points) and a test USDC anyone may mint (`testchain/src/TestUsdc.sol`, compiled with
solc 0.8.36 into `TestUsdc.bin`), writes the test-chain file and prints one line once it is
ready. Ctrl-C, SIGTERM or closing its standard input removes the file and stops anvil.

## Checks

```sh
nice -n 10 cargo test --release --locked -j 6 -- --test-threads=1 --nocapture
```

This runs the key derivation unit tests and two checks that drive the real `cloak-wallet` over
its standard input and output against a test chain each starts with the real
`cloak-wallet-testchain`, asserting exact base-unit balances:

1. New phrase, open, faucet: 10 ETH and 1,000 USDC public, nothing private.
2. Deposit 100 USDC: private USDC 99.75, public USDC 900, ETH down by no more than the quoted
   network fee.
3. Deposit 1 ETH: private WETH 0.9975.
4. Send 40 USDC to a second wallet: sender 59.75; the second wallet, in its own process and
   folder, shows 40 available.
5. Withdraw 20 USDC to a third address: it receives 19.95; sender 39.75.
6. A new process with the chain unreachable: `open` returns the saved balances; `sync` answers
   `network`.
7. The viewing key built from the first wallet's keys: same `walletID`, address and private
   balances; no public address; `quote` answers `view-only`.
8. Refusals that send nothing (the public account's transaction count does not change): more
   than the balance, a malformed private address, a malformed public address, a zero amount,
   an ETH deposit that leaves nothing for the network fee, a quote whose amount was raised past
   the balance, a quote whose fee no longer matches the pool's, and the faucet on Ethereum.
9. A state file with one byte flipped: `state-unreadable`.

A live, read-only check opens the public demo viewing key in
`engine/tests/fixtures/mainnet-demo-wallet.json` on Ethereum mainnet, syncs twice through the
public services, prints the times, progress, balances and state file size, then reopens the
saved state without the network:

```sh
nice -n 10 cargo test --release --locked -j 6 --test wallet -- --ignored --nocapture mainnet
```

On 5 December 2026 on this Mac, the first sync took 31.6 minutes (`1894.0 s`): 3.4 minutes for
the RAILGUN history (`14,693,012` → `26,568,134`) and 28 minutes for copying the innocence-proof
lists from `ppoi.fdi.network`, whose page sizes Kohaku fixes. Progress lines never stopped for
more than 2.0 seconds (956 progress lines). The second sync took 4.5 seconds (`block 26,568,292`),
the saved state was `54,082,852` bytes (~54 MB), and opening it again without the network took
10.0 seconds with an identical snapshot.

## Proven and not proven

Proven on this Mac with the checks above: key derivation against the official engine's vectors;
deposits of USDC and ETH, private sends and withdrawals on the local test chain with exact
balances (both over the Rust test harness and end-to-end inside `Cloak Wallet Dev.app`'s
`sandbox-exec` + `ShieldedWalletTunnel` proxy); the protocol fee read from the pool; restart from
saved state with no network; viewing-key wallets; refusals that send nothing; damaged state
detected and recovered; clean test-chain shutdown on app quit; read-only `eth_simulateV1` RPC
support on `ethereum-rpc.publicnode.com` and `ethereum-sepolia-rpc.publicnode.com`; and a live
read-only viewing-key sync of a real wallet on Ethereum mainnet (`block 26,568,292`) followed by
offline reopen from the saved encrypted state.

Not proven:

- No deposit, send or withdrawal has been made on Ethereum or Sepolia with real funds.
- Submitting innocence proofs has been exercised only by Kohaku's own tests, not by this engine.
  The local test chain has no innocence proofs, and the mainnet check wallet is read-only.

## Upstream

| Source | Revision | Licence | Used for |
| --- | --- | --- | --- |
| [kohaku-rs](https://github.com/ethereum/kohaku-rs) | `a1936eb6dfe7ec505f9c939a2a789da79883ac12` | MIT | RAILGUN wallet, innocence proofs, sync, test-chain deployment |
| [circom-compat](https://github.com/Robert-MacWha/circom-compat) (Kohaku's fork, branch `release/0.6.0`) | `5c6abcdb0e788364e885e4206904288222e8f447` | MIT or Apache-2.0 | proving, patched in as `ark-circom` as Kohaku requires |
| [kohaku-artifacts](https://github.com/kassandraoftroy/kohaku-artifacts) | `98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d` | not checked | circuit files, downloaded at run time, not shipped |
| railgun-rust | `f5b18218b59f040b611ff6fe7bc14fd34423c412` | MIT (`engine/LICENSE-railgun-rust`) | unpacking a packed spending public key, adapted in `engine/src/keys.rs` |

Kohaku's README says the project is a work in progress, is not ready for production use, and
contains unaudited code.

Services the engine reaches on Ethereum and Sepolia: the RPC endpoint the app names
(`publicnode.com`), the RAILGUN Subsquid indexer (`rail-squid.squids.live`), the innocence-proof
service (`ppoi.fdi.network`) and GitHub's raw file host for circuit files.

Every crate linked into `cloak-wallet` and its licence text is in `THIRD-PARTY-NOTICES.txt`.
