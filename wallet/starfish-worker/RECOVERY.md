# Starfish Beta emergency recovery

This offline tool prepares unsigned calls for a **frozen** Starfish Beta deployment on Ethereum, chain 1, at `0x000000000000001a8f86d612db457d7c0252a282`. It covers every positive unspent note across ETH, TAC, DAI and wstETH together. It cannot freeze a chain, bind a wallet, sign, broadcast, recover pending deposits or refund forced queue entries. Mainnet execution remains locked.

**Keep the output private.** An exit contains note openings, positions and paths that can link your activity. Never paste it, a root, or a wallet backup into an agent. The only agent proposal for this flow is `{"action":"emergencyExit"}`. Supply your payout address yourself. The earliest revealed commitment wins, even if you later choose another address.

## Prepare a recovery

1. Obtain the complete scan snapshot described in the [worker guide](README.md). Check the deployment, block history, frozen state, payout address and recovery observations independently against a settled Ethereum block. Use the same block for all reads. A local file digest detects changed bytes. It cannot establish Ethereum finality or prove an RPC's claims. Stop if you cannot verify the source, or if an earlier commitment may name a different payout.
2. Include a `recovery` object in the snapshot. The example below shows the shape before a commitment. Replace the example address and timestamp with your independently verified details. The worker takes `height`, `state` and `frozen` from the top level.

   ```json
   {
     "destination": "0x0707070707070707070707070707070707070707",
     "timestamp": 1800000000,
     "commit": null,
     "binding": null
   }
   ```

3. With the pinned SDK available, run the following command from this directory. Use a new output filename for each review.

   ```sh
   node cli.mjs recover snapshot.json output.json
   ```

4. Confirm the independently obtained digest of the complete snapshot, your original lowercase Ethereum payout address and the review prompt. Use only the hidden local prompt for your V2 root. Keep the first payout address and any transaction records in your own secure records. The worker cannot remember choices across separate snapshots.

## Resume from a fresh checkpoint

Use the settled block's Unix timestamp in seconds throughout. Refresh the snapshot and its independent digest before advancing. A successful preparation never means a payment has settled.

| Stage | What the worker returns and what to verify |
| --- | --- |
| `commit` | One zero-value `commit(bytes32)` call. The last 32 bytes are the commitment, distinct from a transaction hash. For a mined commitment, set `commit` to `{"hash":"0x…","committedAt":1800000000}` using the exact commitment and its `commits(hash)` time. |
| `waitForBind` | No calls. Check a later settled block at or after `bindAt`, one hour after commitment. |
| `bindExternally` | Stop here until binding has been confirmed independently. Binding publicly reveals the deployment's bind and nullifier keys and can link spends. Cloak never constructs or returns this call. If already bound, read `bindings(owner)` and supply `binding` as `{"owner":"0x…","to":"0x…","committedAt":1800000000,"boundAt":1800003600}`. The public owner is the 32 bytes after `tacit2:02` in the full Beta address. Never supply key material. |
| `waitForExit` | No calls. Check a later settled block at or after `exitAt`, one day after binding. |
| `exit` | Up to five notes per call. The worker verifies the owner, commitment, payout and time, rebuilds witnesses locally and checks that the SDK included every unspent note. Each exit credits `owed`. It does not transfer funds to your payout address. |
| `withdraw` | For a separate credit review, add `"owed":["0","100","0","0"]` using actual `owed(asset,destination)` balances in base units as decimal strings, in ETH, TAC, DAI, wstETH order. This selects withdrawals only, one per nonzero credit. Omit `owed` to prepare exits. |
| `noUnspentNotes` or `noCredits` | No matching notes or credits at this checkpoint. Check the other category separately. |

**After interruption**, reconcile any pending transaction hashes and receipts before considering another call. A repeat run can produce the same calls. The frozen tree does not change as exits settle. Check current `exited` records and credits separately. The contract skips notes already paid within a batch and reverts when the entire batch has already exited. Do not infer settlement or retry from an output file alone.

## Verification

Run `node --test recovery.test.mjs` with the pinned SDK available. Tests prove seven local deposits and an ordinary withdrawal with the WASM wallet, rebuild a restored wallet from two synthetic blocks, and check the recovered note and nullifier paths independently. They use simulated settlement observations and do not test a live chain or execute Solidity.

Pinned upstream source at `7bacc0a480fab812c097dcaa84cba5a650963b77`

- [Wallet exodus behavior and ABI](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/wallet/src/exodus.rs)
- [Public owner in the full address](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/wallet/src/keys.rs)
- [Local replay and absence witnesses](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/dapp/starfish/wallet/exodus-local.js)
- [Contract delays, prior commitments and credit withdrawal](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/src/TacitBlocksV2.sol)
