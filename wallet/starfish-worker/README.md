# Optional Starfish offline worker for Cloak 0.12

For the native wallet, see [Private → Tacit](../../docs/tacit.md). The following steps are only for a separate offline machine. Do not share a root between active wallets.

This development integration prepares spends offline for the Ethereum Starfish Beta pool. The desktop collects public history and reviews unsigned proposals. A separate Node.js process handles the wallet and its proofs. Neither component submits anything. **Use disposable test material while this code is under review.** No production wallet, hardware-backed key import or live settlement has been qualified.

## Install and test the pinned wallet

Use Node.js 24. From this directory, supply the wallet folder from an existing checkout of [Tacit's pinned source](https://github.com/z0r0z/tacit/tree/7bacc0a480fab812c097dcaa84cba5a650963b77/dapp/starfish/wallet). For a new checkout, these commands fetch just the needed directory.

```sh
git clone --filter=blob:none --sparse https://github.com/z0r0z/tacit.git ../tacit-upstream
git -C ../tacit-upstream sparse-checkout set dapp/starfish/wallet
git -C ../tacit-upstream checkout --detach 7bacc0a480fab812c097dcaa84cba5a650963b77
node cli.mjs install ../tacit-upstream/dapp/starfish/wallet
node --test wallet.test.mjs recovery.test.mjs
```

Keep the separate checkout outside version control. The installer never downloads or executes code from a supplied URL. It checks three SHA-256 pins before writing into `sdk/`. The loader verifies the exact bytes again before loading the bindings, WASM and event replay implementation. The worker has no npm dependencies. The unmodified `tacit-sha3.mjs` comes from the same revision's `dapp/sha3.js` and checks mixed-case Ethereum addresses using Keccak padding. See [LICENSE.tacit](LICENSE.tacit).

The two-wallet test proves a deposit, transfer and exit with synthetic roots. It constructs simulated Published events from the real outputs, checks the receiver and change, and rejects reordered or corrupted data. Recovery tests cover multiple batches, four assets, already-spent notes and delays. These tests say nothing about live RPC availability or proof acceptance by the mainnet contracts.

## Receive and scan

Use an interactive terminal on an isolated machine. All paths below are examples. Store outputs outside the repository in an owner-only directory on an encrypted disk. On Windows use a private NTFS directory with an owner-only ACL. Unix modes do not set Windows ACLs.

1. Run `node cli.mjs receive /private/path/card.json`. At the hidden prompt, use a **test Tacit V2 root** as 64 hex digits. Tacit's [wallet code](https://github.com/z0r0z/tacit/tree/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/wallet) applies `seedFromRoot` and binds keys to chain 1 and the Beta landing contract. An Ethereum key, signature, mnemonic, V1 key or already-derived seed gives the wrong identity. The worker does not create or back up roots. Never put secret material in a command, project, agent message, draft, clipboard or scan file.
2. In **Private → Tacit**, open the card and compare the fingerprint with your independently known Tacit wallet. Only share the full receive address after confirming the match. The card carries no balances. A syntactically valid address alone cannot establish control.
3. Choose **Save history** with Private unlocked and Tor running. Cloak asks two Ethereum RPC providers for the same finalized Ethereum header, contract state and ordered public logs from block 26,645,808. It never includes your address or any note identifier. A mismatch or unavailable provider stops the export. The full export is capped at 128 MiB and ten minutes. A provider's range or rate limits may prevent completion. The displayed SHA-256 authenticates the file transfer only when read directly from this trusted session.
4. Transfer the snapshot to the offline machine. Run `node cli.mjs scan /private/path/history.json /private/path/report.json`. Supply the digest from the desktop, then the root. The worker replays the note and nullifier trees, checks public list commitments and the final state, and uses Tacit's wallet to decrypt owned memos and track spent inputs. It does not independently verify Ethereum consensus or the two block proofs.
5. Open the report under **Private → Tacit**. Check the height and fingerprint. A report contains private aggregate balances and unspent counts. It is unsigned and suitable for display only. Even a perfectly formed report can be stale or fabricated. A quote for exiting all shares does not account for a spend fee, note consolidation or gas.

## Prepare a payment

Choose the asset and amount. For **Send**, copy the full Beta recipient address first. For **Withdraw**, copy the Ethereum payout address. **Deposit** always targets the open wallet. An agent with the per-app `draft_starfish_tx` grant can instead use `cloak_starfish_propose_tx` to save an unsigned Private Inbox draft. Use **Paste proposal** for the entire draft or its JSON. A draft has no spending authority. Compare the recipient fingerprint or payout address out of band.

Save **Copy JSON** in a private proposal file. The compact JSON uses fixed field order. Examples follow.

```json
{"action":"deposit","asset":"ETH","amount":"0.1"}
```

```json
{"action":"withdraw","asset":"DAI","amount":"10","recipient":"0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"}
```

The example is for parsing only. Never pay a sample address. Send uses the same fields as withdraw with a full `tacit2:` recipient. Deposits specify tokens. Send and withdraw specify **pool shares**, to eight decimal places. The terminal displays raw counts in hundred-millionths, including the fee. Review the actual payout, wallet, chain, action, destination, deposit refund and fee before typing the requested approval. Use a newly exported snapshot.

```sh
node cli.mjs prepare /private/path/history.json /private/path/proposal.json /private/path/proof.json
```

The terminal proceeds only after the command-specific confirmation. This is a local confirmation, not hardware authentication or protection against software controlling the terminal. The agent tool cannot request a root or use the worker. Use a separate trusted machine if an agent controls your shell. JavaScript cannot promise erasure of all temporary copies of a secret.

The proof output is **spend authority**. Do not give it to an agent. It includes Tacit's proven queue payload, body and review. A deposit also includes unsigned Ethereum calldata and wei value. Token approvals, leader fee quotes, leader acceptance, transaction signatures, gas, posting, force queue submission and settlement remain outside this build. A deposit uses the upstream default 25 basis points of rate headroom and zero tip. A spend uses the minimum fee and refuses a fee above 5% of the requested shares. An offline quote can go stale. Tacit normally checks leader acceptance before funding. Do not fund a deposit based on the exported proof alone.

An interrupted job never resubmits itself. Keep the proof and local `~/.cloak-starfish` reservations together. The worker reserves deposit nonce ranges and rejects a second export using the same deposit body, spend input or recovery call. A failed export may leave reservations. After interruption, reconcile outstanding activity in Tacit using fresh history before any new proposal. A new machine cannot see pending reservations. Preparations on different machines can conflict.

For a frozen pool use the [emergency recovery procedure](RECOVERY.md). The proposal `{"action":"emergencyExit"}` covers all eligible notes and takes no payout address from the agent. Binding is deliberately external. Recovery calldata can reveal note openings.

## Input contract

A scan snapshot is a JSON object with `chainId` 1, Beta `lander` 0x000000000000001a8f86d612db457d7c0252a282, numeric Starfish `height`, hex `state`, booleans `frozen` and `retired`, `tac` and `switchedTac` addresses, four decimal-string `caps` in ETH, TAC, DAI, wstETH order, `ethereumBlock`, `blockHash`, settled Ethereum `timestamp` in seconds, and `logs` with address, topics and data for every Published event in height order. For preparation the settled block must be at most one hour old. A migration archive lacks memos and cannot reconstruct a wallet.

## Provers and deployment status

The WASM wallet proves individual spends locally. The separate desktop **Ziren** control manages one CPU block proof using the [upstream batch host](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/ziren-block/host/src/bin/prove_input.rs). It accepts the node's public build JSON and checks the deployment, relation and prior state. A trusted Cloak manifest must pin the host named `starfish-ziren-prover` or its Windows executable. There is no host binary or new release pin in this change. The installation action remains unavailable without one. A qualified machine needs 54 GiB of available prover memory. The upstream reproduction target is Linux x86-64. Windows and macOS host availability remains unverified. The output is a local intermediate compressed proof. No SP1 leg, wrapping, network mining, payout or publication occurs.

Compared with Tacit's web wallet, Cloak adds a local agent review queue, an independently reviewable transfer of public history, and offline proof preparation. It requires more manual steps. Desktop signing and settlement remain locked. Source integration is unreleased, activation requires the appropriate pack and SDK, and end-to-end enforcement on release hardware remains unverified.
