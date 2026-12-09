import assert from "node:assert/strict";
import test from "node:test";
import {
  EMPTY_ADDRESS, EvmContextHashService, EvmPayoutRoutingCodec, MerkleService,
  NoteComputationService, CryptoService, PoseidonHashService, bigintToHex,
} from "@0xbow/privacy-pools-v2-sdk";
import { encodeAbiParameters, encodeEventTopics } from "viem";
import { privateKeyToAccount } from "viem/accounts";
import {
  buildReferenceSecretDerivationPayload, checkNullifiersSpent, decryptNoteData,
  deriveAccountFromSignature, fetchLiveRelayerQuote, proveAndEncodeDeposit,
  proveAndEncodeTransact, recoverRecipientNoteFromNoteData, resolveCanonicalTransactParams,
  restructureTransactPubSignals, scanNotesForAccount, syncBulkAspAndVerifyOnChain,
  syncMerkleTrees, validateAndBuild1x2CompatibilityWitness,
} from "../src/adapter.mjs";

const PROCESSOR = "0x38941e779407748844c546e4b84c714346c4b8f1";
const TOKEN = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
const RECIPIENT = "0x1111111111111111111111111111111111111111";
const OTHER_RECIPIENT = "0x2222222222222222222222222222222222222222";
const FEE_RECIPIENT = "0x3333333333333333333333333333333333333333";
const b64Json = (v) => ({ bodyBase64: Buffer.from(JSON.stringify(v)).toString("base64") });

function makeSignedFeeCommitment({ recipient = RECIPIENT, feeRecipient = FEE_RECIPIENT, feeAmount = 1500n, nativeGas = 0n, asset = TOKEN, expiration = Date.now() + 120_000 } = {}) {
  return {
    asset, feeAmount: feeAmount.toString(), expiration,
    data: new EvmPayoutRoutingCodec().encode({ recipient, feeRecipient, feeAmount, nativeGas }),
    signedRelayerCommitment: `0x${"ab".repeat(65)}`,
  };
}

test("canonical transact context binds processor, routing data, and encrypted noteData", () => {
  const ctxSvc = new EvmContextHashService();
  const noteData = [{ hint: `0x${"11".repeat(32)}`, data: "0xdeadbeef" }];
  const baseParams = resolveCanonicalTransactParams({
    processorAddress: PROCESSOR, signedFeeCommitment: makeSignedFeeCommitment(),
    tokenId: TOKEN, payoutRecipient: RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true,
  });
  const baseCtx = ctxSvc.computeTransactContext(baseParams, noteData);
  assert.notEqual(baseCtx, ctxSvc.computeTransactContext({ ...baseParams, processor: OTHER_RECIPIENT }, noteData));
  assert.notEqual(baseCtx, ctxSvc.computeTransactContext({ ...baseParams, data: makeSignedFeeCommitment({ recipient: OTHER_RECIPIENT }).data }, noteData));
  assert.notEqual(baseCtx, ctxSvc.computeTransactContext(baseParams, [{ hint: `0x${"22".repeat(32)}`, data: "0xdeadbeef" }]));
});

test("resolveCanonicalTransactParams rejects mutated recipient, fee, nativeGas, asset, and expired quotes", () => {
  const fc = makeSignedFeeCommitment({ recipient: RECIPIENT, feeAmount: 1500n, nativeGas: 0n });
  const base = { processorAddress: PROCESSOR, signedFeeCommitment: fc, tokenId: TOKEN, payoutRecipient: RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true };
  assert.throws(() => resolveCanonicalTransactParams({ ...base, payoutRecipient: OTHER_RECIPIENT }), /recipient/i);
  assert.throws(() => resolveCanonicalTransactParams({ ...base, feeAmount: "9999" }), /feeAmount/i);
  assert.throws(() => resolveCanonicalTransactParams({ ...base, signedFeeCommitment: makeSignedFeeCommitment({ nativeGas: 10n }) }), /nativeGas/i);
  assert.throws(() => resolveCanonicalTransactParams({ ...base, signedFeeCommitment: makeSignedFeeCommitment({ asset: OTHER_RECIPIENT }) }), /asset/i);
  assert.throws(() => resolveCanonicalTransactParams({ ...base, signedFeeCommitment: makeSignedFeeCommitment({ expiration: 1_000 }), nowMs: 2_000 }), /expired/i);
});

test("restructureTransactPubSignals produces canonical 8-row uint256[][] for 1x1 and 1x2", () => {
  assert.deepEqual(restructureTransactPubSignals({ publicSignals: ["101", "201", "301", "302", "303", "400", "500", "600"] }, 1, 1), [[101n], [201n], [301n], [302n], [303n], [400n], [500n], [600n]]);
  assert.deepEqual(restructureTransactPubSignals({ publicSignals: ["101", "201", "202", "301", "302", "303", "0", BigInt(EMPTY_ADDRESS).toString(), "600"] }, 1, 2), [[101n], [201n, 202n], [301n], [302n], [303n], [0n], [0n], [600n]]);
  assert.throws(() => restructureTransactPubSignals({ publicSignals: ["1", "2"] }, 1, 1), /Expected 8/);
});

test("syncMerkleTrees loads event-snapshot + typed tail logs, verifies isKnownRoot(), and fails closed on ASP error", async () => {
  const hashService = new PoseidonHashService();
  await hashService.initialize();
  const merkle = new MerkleService({ hashService });
  const expectedStateRoot = BigInt(merkle.generateTree([11n, 22n, 33n].map(bigintToHex)).root);
  const expectedKeystoreRoot = BigInt(merkle.generateTree([44n, 55n].map(bigintToHex)).root);
  const leavesAbi = [{ type: "event", name: "LeavesInserted", inputs: [{ name: "_newLeaves", type: "uint256[]", indexed: false }, { name: "_root", type: "uint256", indexed: false }, { name: "_startIndex", type: "uint256", indexed: false }] }];
  const leafAbi = [{ type: "event", name: "LeafInserted", inputs: [{ name: "_newLeaf", type: "uint256", indexed: false }, { name: "_root", type: "uint256", indexed: false }, { name: "_leafIndex", type: "uint256", indexed: false }] }];
  const makeBroker = (knownState, knownKs, failAsp = false) => async ({ role, url, bodyBase64 }) => {
    if (role === "pp_asp" && url.includes("/public/event-snapshot/payload")) {
      if (failAsp) throw new Error("ASP 503 unavailable");
      return b64Json({ chainId: "8453", snapshotBlockNumber: "100", leaves: [{ leaf: "11", leafIndex: "0" }, { leaf: "22", leafIndex: "1" }], keystoreLeaves: [{ leaf: "44", leafIndex: "0" }] });
    }
    const rpc = JSON.parse(Buffer.from(bodyBase64, "base64").toString("utf8"));
    if (rpc.method === "eth_getLogs") {
      if (rpc.params[0].address.toLowerCase() === RECIPIENT.toLowerCase()) {
        return b64Json({ jsonrpc: "2.0", id: rpc.id, result: [{ topics: encodeEventTopics({ abi: leavesAbi, eventName: "LeavesInserted" }), data: encodeAbiParameters([{ type: "uint256[]" }, { type: "uint256" }, { type: "uint256" }], [[33n], expectedStateRoot, 2n]) }] });
      }
      return b64Json({ jsonrpc: "2.0", id: rpc.id, result: [{ topics: encodeEventTopics({ abi: leafAbi, eventName: "LeafInserted" }), data: encodeAbiParameters([{ type: "uint256" }, { type: "uint256" }, { type: "uint256" }], [55n, expectedKeystoreRoot, 1n]) }] });
    }
    assert.equal(rpc.method, "eth_call");
    const known = rpc.params[0].to.toLowerCase() === RECIPIENT.toLowerCase() ? knownState : knownKs;
    return b64Json({ jsonrpc: "2.0", id: rpc.id, result: encodeAbiParameters([{ type: "bool" }], [known]) });
  };
  const common = { aspBaseUrl: "https://asp.example", rpcUrl: "https://rpc.example", chainId: 8453, entrypoint: PROCESSOR, poolVault: RECIPIENT, keystore: OTHER_RECIPIENT, toBlock: 105 };
  const good = await syncMerkleTrees({ ...common, opId: "test-known", brokerHttp: makeBroker(true, true) });
  assert.deepEqual([good.stateRoot, good.keystoreRoot, good.stateRootKnownOnChain, good.keystoreRootKnownOnChain, good.stateLeafCount, good.keystoreLeafCount], [expectedStateRoot.toString(), expectedKeystoreRoot.toString(), true, true, 3, 2]);
  const forged = await syncMerkleTrees({ ...common, opId: "test-forged", brokerHttp: makeBroker(false, true) });
  assert.deepEqual([forged.stateRootKnownOnChain, forged.keystoreRootKnownOnChain], [false, true]);
  await assert.rejects(() => syncMerkleTrees({ ...common, opId: "test-asp-down", brokerHttp: makeBroker(true, true, true) }), /ASP 503 unavailable/);
});

test("syncBulkAspAndVerifyOnChain hashes tracked labels with computeLabelHash (rejects unhashed raw labels)", async () => {
  const hashService = new PoseidonHashService();
  await hashService.initialize();
  const ncs = new NoteComputationService({ hashService, cryptoService: new CryptoService() });
  const merkle = new MerkleService({ hashService });
  const rawLabel = "98765432109876543210";
  const labelHashDec = BigInt(ncs.computeLabelHash(bigintToHex(BigInt(rawLabel)))).toString();
  const mkBroker = (leaves) => {
    const root = encodeAbiParameters([{ type: "uint256" }], [BigInt(merkle.generateTree(leaves.map((l) => bigintToHex(BigInt(l)))).root)]);
    return async ({ role, bodyBase64 }) => role === "pp_asp" ? b64Json({ leaves }) : b64Json({ jsonrpc: "2.0", id: JSON.parse(Buffer.from(bodyBase64, "base64").toString("utf8")).id, result: root });
  };
  const common = { aspBaseUrl: "https://asp.example", rpcUrl: "https://rpc.example", chainId: 8453, entrypoint: PROCESSOR, aspRegistry: OTHER_RECIPIENT, trackedLabels: [rawLabel] };
  const approved = await syncBulkAspAndVerifyOnChain({ ...common, opId: "test-asp-hash", brokerHttp: mkBroker([labelHashDec]) });
  assert.equal(approved.rootMatchesOnChain, true);
  assert.deepEqual(approved.approvedLabels, [rawLabel]);
  const unapproved = await syncBulkAspAndVerifyOnChain({ ...common, opId: "test-asp-raw", brokerHttp: mkBroker([rawLabel]) });
  assert.deepEqual(unapproved.approvedLabels, []);
});

test("proveAndEncodeTransact rejects missing recipient viewing key and rejects block numbers instead of timestamps", async () => {
  const base = {
    circuitFiles: {}, volatileKeys: { privateNullifyingKey: "0x1", privateRevocableKey: "0x2", viewingPublicKey: `0x${"11".repeat(32)}` },
    ownerAddress: RECIPIENT, tokenId: TOKEN, inputValueHex: "0x1000", changeValueHex: "0x500", amountOutHex: "0x100", labelHex: "0x1234",
    inputNoteSecretHex: `0x${"11".repeat(32)}`, changeNoteSecretHex: `0x${"22".repeat(32)}`, processorAddress: PROCESSOR,
    stateLeavesHex: ["0x1"], keystoreLeavesHex: ["0x2"], aspLeavesHex: ["0x3"], requireSyncedTrees: true,
  };
  await assert.rejects(() => proveAndEncodeTransact({ ...base, createdAtTimestampHex: "0x325d000" }), /timestamp in seconds/i);
  await assert.rejects(() => proveAndEncodeTransact({
    ...base, recipientAddress: OTHER_RECIPIENT, recipientNoteSecretHex: `0x${"33".repeat(32)}`, recipientValueHex: "0xa00",
    recipientViewingPublicKey: null, signedFeeCommitment: makeSignedFeeCommitment({ feeAmount: 256n }), feeAmount: "256", createdAtTimestampHex: "0x69386000",
  }), /Recipient viewing public key is missing or unregistered/i);
});

test("fetchLiveRelayerQuote fails closed on missing or non-decimal feeAmount", async () => {
  const base = { relayerBaseUrl: "https://relayer.example", chainId: 8453, kind: "relayed_withdraw", asset: TOKEN, amount: "1000", recipient: RECIPIENT };
  await assert.rejects(() => fetchLiveRelayerQuote({ ...base, opId: "bad-fee", brokerHttp: async () => b64Json({ processor: PROCESSOR, feeCommitment: { signedRelayerCommitment: `0x${"ab".repeat(65)}`, expiration: Date.now() + 60_000 } }) }), /missing feeAmount/i);
  await assert.rejects(() => fetchLiveRelayerQuote({ ...base, opId: "hex-fee", brokerHttp: async () => b64Json({ processor: PROCESSOR, feeAmount: "0x100", feeCommitment: { feeAmount: "0x100", signedRelayerCommitment: `0x${"ab".repeat(65)}`, expiration: Date.now() + 60_000 } }) }), /non-decimal feeAmount/i);
});

test("proveAndEncodeTransact refuses 1-leaf stubs and proveAndEncodeDeposit fails closed when locked", async () => {
  await assert.rejects(() => proveAndEncodeTransact({
    circuitFiles: {}, volatileKeys: { privateNullifyingKey: "0x1", privateRevocableKey: "0x2", viewingPublicKey: "0x02" + "11".repeat(32) },
    ownerAddress: RECIPIENT, tokenId: TOKEN, inputValueHex: "0x1000", changeValueHex: "0x500", amountOutHex: "0xb00",
    labelHex: "0x1234", inputNoteSecretHex: "0x11", changeNoteSecretHex: "0x22", processorAddress: PROCESSOR, requireSyncedTrees: true,
  }), /Synced stateLeavesHex is required/);
  await assert.rejects(() => proveAndEncodeDeposit({
    circuitFiles: {}, volatileKeys: null, ownerAddress: RECIPIENT, tokenId: TOKEN, valueHex: "0x1000", noteSecretHex: "0x11", depositSecretHex: "0x22", entrypointAddress: PROCESSOR, chainId: 8453,
  }), /worker session is locked/i);
});

test("checkNullifiersSpent decodes uint256 spend timestamps (> 1) as spent and 0 as unspent", async () => {
  const [spentTs, unspent] = [encodeAbiParameters([{ type: "uint256" }], [1_796_841_574n]), encodeAbiParameters([{ type: "uint256" }], [0n])];
  let idx = 0;
  const res = await checkNullifiersSpent({
    rpcUrl: "https://rpc.example", poolVault: PROCESSOR, nullifiers: ["111", "222"], opId: "test-nf-ts",
    brokerHttp: async ({ bodyBase64 }) => b64Json({ jsonrpc: "2.0", id: JSON.parse(Buffer.from(bodyBase64, "base64").toString("utf8")).id, result: idx++ === 0 ? spentTs : unspent }),
  });
  assert.deepEqual([res.results["111"], res.results["222"], res.anySpent, res.allSpent], [true, false, true, false]);
});

test("decryptNoteData decrypts with recipient viewing key and rejects sender viewing key", async () => {
  const hashService = new PoseidonHashService();
  await hashService.initialize();
  const cryptoService = new CryptoService();
  const ncs = new NoteComputationService({ hashService, cryptoService });
  const [bobKp, aliceKp] = [cryptoService.generateEphemeralKeyPair(), cryptoService.generateEphemeralKeyPair()];
  const noteData = ncs.generateNoteData({ noteSecret: `0x00${"44".repeat(31)}`, value: "0x11c37937e08000", tokenId: TOKEN, label: bigintToHex(0x123456n) }, bobKp.publicKey);
  const bobDec = await decryptNoteData({ noteData, volatileKeys: { viewingPrivateKey: bobKp.privateKey } });
  const aliceDec = await decryptNoteData({ noteData, volatileKeys: { viewingPrivateKey: aliceKp.privateKey } });
  assert.deepEqual([bobDec.matched, bobDec.value, aliceDec.matched], [true, "5000000000000000", false]);
});

test("scanNotesForAccount discovers verified ASP + on-chain Note logs and skips unmined spoofs", async () => {
  const hashService = new PoseidonHashService(); await hashService.initialize();
  const cryptoService = new CryptoService(), ncs = new NoteComputationService({ hashService, cryptoService });
  const [bobKp, otherKp] = [cryptoService.generateEphemeralKeyPair(), cryptoService.generateEphemeralKeyPair()];
  const [secA, secB, secSpoof] = [`0x00${"11".repeat(31)}`, `0x00${"22".repeat(31)}`, `0x00${"33".repeat(31)}`];
  const ndA = ncs.generateNoteData({ noteSecret: secA, value: "0x11c37937e08000", tokenId: TOKEN, label: bigintToHex(0x101n) }, bobKp.publicKey);
  const ndB = ncs.generateNoteData({ noteSecret: secB, value: "0x2386f26fc10000", tokenId: TOKEN, label: bigintToHex(0x202n) }, bobKp.publicKey);
  const ndSpoof = ncs.generateNoteData({ noteSecret: secSpoof, value: "0xde0b6b3a7640000", tokenId: TOKEN, label: bigintToHex(0x303n) }, bobKp.publicKey);
  const ndOther = ncs.generateNoteData({ noteSecret: secA, value: "0x11c37937e08000", tokenId: TOKEN, label: bigintToHex(0x404n) }, otherKp.publicKey);
  const commA = BigInt(ncs.computeFullCommitment({ noteAddressHash: ncs.computeNoteAddressHash(RECIPIENT, secA), tokenId: TOKEN, value: "0x11c37937e08000", label: bigintToHex(0x101n) }));
  const commB = BigInt(ncs.computeFullCommitment({ noteAddressHash: ncs.computeNoteAddressHash(RECIPIENT, secB), tokenId: TOKEN, value: "0x2386f26fc10000", label: bigintToHex(0x202n) }));
  const noteAbi = [{ type: "event", name: "Note", inputs: [{ name: "_hint", type: "bytes32", indexed: true }, { name: "_data", type: "bytes", indexed: false }] }];
  const res = await scanNotesForAccount({
    aspBaseUrl: "https://asp.example", rpcUrl: "https://rpc.example", chainId: 8453, entrypoint: PROCESSOR, poolVault: PROCESSOR,
    ownerAddress: RECIPIENT, fromBlock: 100, snapshotBlock: 100, toBlock: 110, knownCommitments: [],
    volatileKeys: { viewingPrivateKey: bobKp.privateKey, privateNullifyingKey: `0x00${"99".repeat(31)}` }, opId: "test-scan",
    brokerHttp: async ({ role, url, bodyBase64 }) => {
      if (role === "pp_asp" && url.includes("/public/note-events")) {
        return b64Json([
          { blockNumber: "105", txHash: `0x${"aa".repeat(32)}`, hint: ndA.hint, ephemeralPubKey: `0x${ndA.data.slice(2, 66)}`, encryptedPayload: `0x${ndA.data.slice(66)}` },
          { blockNumber: "105", txHash: `0x${"bb".repeat(32)}`, hint: ndSpoof.hint, ephemeralPubKey: `0x${ndSpoof.data.slice(2, 66)}`, encryptedPayload: `0x${ndSpoof.data.slice(66)}` },
          { blockNumber: "105", txHash: `0x${"cc".repeat(32)}`, hint: ndOther.hint, ephemeralPubKey: `0x${ndOther.data.slice(2, 66)}`, encryptedPayload: `0x${ndOther.data.slice(66)}` },
        ]);
      }
      const rpc = JSON.parse(Buffer.from(bodyBase64, "base64").toString("utf8"));
      if (rpc.method === "eth_getLogs") {
        return b64Json({ jsonrpc: "2.0", id: rpc.id, result: [{ topics: encodeEventTopics({ abi: noteAbi, eventName: "Note", args: { _hint: ndB.hint } }), data: encodeAbiParameters([{ type: "bytes" }], [ndB.data]), transactionHash: `0x${"dd".repeat(32)}` }] });
      }
      const callData = rpc.params[0].data;
      if (callData.startsWith("0x839df945") || callData.startsWith("0x")) {
        const arg = BigInt(`0x${callData.slice(10)}`);
        const ts = arg === commA || arg === commB ? 1_796_841_574n : 0n;
        return b64Json({ jsonrpc: "2.0", id: rpc.id, result: encodeAbiParameters([{ type: "uint256" }], [ts]) });
      }
      throw new Error(`unexpected ${url}`);
    },
  });
  assert.equal(res.scanComplete, true);
  assert.equal(res.scannedToBlock, "110");
  assert.deepEqual(res.discoveredNotes.map((n) => n.value), ["5000000000000000", "10000000000000000"]);
});

test("validateAndBuild1x2CompatibilityWitness enforces AW-L-01, integer conservation, and independent recipient restore", async () => {
  const sA = privateKeyToAccount("0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80");
  const rA = privateKeyToAccount("0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d");
  const derive = async (a) => { const p = buildReferenceSecretDerivationPayload(a.address); return deriveAccountFromSignature({ signature: await a.signTypedData(p), signerAddress: a.address, addressHash: p.addressHash }); };
  const [sender, recipient] = await Promise.all([derive(sA), derive(rA)]);
  const eth = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
  const base = {
    volatileKeys: sender.volatileKeys, ownerAddress: sA.address, tokenId: eth,
    inputValueHex: bigintToHex(10n ** 18n), output0ValueHex: bigintToHex(312_500_000_000_000_000n), output1ValueHex: bigintToHex(6n * 10n ** 17n), amountOutHex: bigintToHex(87_500_000_000_000_000n),
    inputLabelHex: "0x123456789abcdef0", inputNoteSecretHex: `0x${"11".repeat(32)}`, output0NoteSecretHex: `0x${"22".repeat(32)}`, output1NoteSecretHex: `0x${"33".repeat(32)}`,
    recipientAddress: rA.address, recipientViewingPublicKey: recipient.volatileKeys.viewingPublicKey, processorAddress: PROCESSOR,
    signedFeeCommitment: makeSignedFeeCommitment({ recipient: rA.address, feeAmount: 87_500_000_000_000_000n, asset: eth }),
    payoutRecipientAddress: rA.address, feeAmount: "87500000000000000", isWithdraw: true, createdAtTimestampHex: "0x67570000",
  };
  const valid = await validateAndBuild1x2CompatibilityWitness(base);
  assert.equal(valid.outputs.length, 2);
  assert.equal(valid.amountOut, "87500000000000000");

  const h = new PoseidonHashService(); await h.initialize();
  const { COMMITMENT_LEAF_TAG } = await import("@0xbow/privacy-pools-v2-sdk");
  const recovered = await recoverRecipientNoteFromNoteData({
    volatileKeys: recipient.volatileKeys, recipientAddress: rA.address, noteData: valid.noteData[1],
    stateLeavesHex: [valid.input.stateLeafHex, h.hash([COMMITMENT_LEAF_TAG, valid.outputs[1].commitmentHex, "0x67570010"])],
    aspLeavesHex: [valid.input.labelHashHex], createdAtTimestampHex: "0x67570010",
  });
  assert.equal(recovered.value, "600000000000000000");
  assert.equal(recovered.commitment, valid.outputs[1].commitment);
  assert.equal(recovered.inStateTree && recovered.inAspTree, true);

  await assert.rejects(() => validateAndBuild1x2CompatibilityWitness({ ...base, output0ValueHex: bigintToHex(912_500_000_000_000_000n), output1ValueHex: "0x0", output1LabelHex: "0x99999999" }), /label_inheritance_violation/);
  await assert.rejects(() => validateAndBuild1x2CompatibilityWitness({ ...base, output1ValueHex: "0x853a0d2313c0001" }), /value_conservation_violation/);
  await assert.rejects(() => validateAndBuild1x2CompatibilityWitness({ ...base, inputValueHex: `0x${(1n << 128n).toString(16)}` }), /amount_bound_violation/);
});
