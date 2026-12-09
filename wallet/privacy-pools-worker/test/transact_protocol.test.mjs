import assert from "node:assert/strict";
import test from "node:test";
import {
  EMPTY_ADDRESS,
  EvmContextHashService,
  EvmPayoutRoutingCodec,
  MerkleService,
  PoseidonHashService,
  bigintToHex,
} from "@0xbow/privacy-pools-v2-sdk";
import { encodeAbiParameters } from "viem";
import { privateKeyToAccount } from "viem/accounts";
import {
  buildReferenceSecretDerivationPayload,
  deriveAccountFromSignature,
  proveAndEncodeDeposit,
  proveAndEncodeTransact,
  recoverRecipientNoteFromNoteData,
  resolveCanonicalTransactParams,
  restructureTransactPubSignals,
  syncMerkleTrees,
  validateAndBuild1x2CompatibilityWitness,
} from "../src/adapter.mjs";

const PROCESSOR = "0x38941e779407748844c546e4b84c714346c4b8f1";
const TOKEN = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
const RECIPIENT = "0x1111111111111111111111111111111111111111";
const OTHER_RECIPIENT = "0x2222222222222222222222222222222222222222";
const FEE_RECIPIENT = "0x3333333333333333333333333333333333333333";

function makeSignedFeeCommitment({
  recipient = RECIPIENT,
  feeRecipient = FEE_RECIPIENT,
  feeAmount = 1500n,
  nativeGas = 0n,
  asset = TOKEN,
  expiration = Date.now() + 120_000,
} = {}) {
  const codec = new EvmPayoutRoutingCodec();
  return {
    asset,
    feeAmount: feeAmount.toString(),
    expiration,
    data: codec.encode({ recipient, feeRecipient, feeAmount, nativeGas }),
    signedRelayerCommitment: `0x${"ab".repeat(65)}`,
  };
}

test("canonical transact context binds processor, routing data, and encrypted noteData", () => {
  const ctxSvc = new EvmContextHashService();
  const fc = makeSignedFeeCommitment();
  const noteData = [{ hint: `0x${"11".repeat(32)}`, data: "0xdeadbeef" }];
  const baseParams = resolveCanonicalTransactParams({
    processorAddress: PROCESSOR,
    signedFeeCommitment: fc,
    tokenId: TOKEN,
    payoutRecipient: RECIPIENT,
    feeAmount: "1500",
    extraGas: false,
    isWithdraw: true,
  });
  const baseCtx = ctxSvc.computeTransactContext(baseParams, noteData);

  // Mutating processor, routing data, or encrypted noteData MUST change canonical context.
  const diffProcCtx = ctxSvc.computeTransactContext({ ...baseParams, processor: OTHER_RECIPIENT }, noteData);
  const diffDataCtx = ctxSvc.computeTransactContext(
    { ...baseParams, data: makeSignedFeeCommitment({ recipient: OTHER_RECIPIENT }).data },
    noteData,
  );
  const diffNoteCtx = ctxSvc.computeTransactContext(baseParams, [
    { hint: `0x${"22".repeat(32)}`, data: "0xdeadbeef" },
  ]);
  assert.notEqual(baseCtx, diffProcCtx);
  assert.notEqual(baseCtx, diffDataCtx);
  assert.notEqual(baseCtx, diffNoteCtx);
});

test("resolveCanonicalTransactParams rejects mutated recipient, fee, nativeGas, asset, and expired quotes", () => {
  const fc = makeSignedFeeCommitment({ recipient: RECIPIENT, feeAmount: 1500n, nativeGas: 0n });
  assert.throws(
    () => resolveCanonicalTransactParams({
      processorAddress: PROCESSOR, signedFeeCommitment: fc, tokenId: TOKEN,
      payoutRecipient: OTHER_RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true,
    }),
    /recipient/i,
  );
  assert.throws(
    () => resolveCanonicalTransactParams({
      processorAddress: PROCESSOR, signedFeeCommitment: fc, tokenId: TOKEN,
      payoutRecipient: RECIPIENT, feeAmount: "9999", extraGas: false, isWithdraw: true,
    }),
    /feeAmount/i,
  );
  assert.throws(
    () => resolveCanonicalTransactParams({
      processorAddress: PROCESSOR,
      signedFeeCommitment: makeSignedFeeCommitment({ nativeGas: 10n }),
      tokenId: TOKEN, payoutRecipient: RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true,
    }),
    /nativeGas/i,
  );
  assert.throws(
    () => resolveCanonicalTransactParams({
      processorAddress: PROCESSOR,
      signedFeeCommitment: makeSignedFeeCommitment({ asset: OTHER_RECIPIENT }),
      tokenId: TOKEN, payoutRecipient: RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true,
    }),
    /asset/i,
  );
  assert.throws(
    () => resolveCanonicalTransactParams({
      processorAddress: PROCESSOR,
      signedFeeCommitment: makeSignedFeeCommitment({ expiration: 1_000 }),
      tokenId: TOKEN, payoutRecipient: RECIPIENT, feeAmount: "1500", extraGas: false, isWithdraw: true,
      nowMs: 2_000,
    }),
    /expired/i,
  );
});

test("restructureTransactPubSignals produces canonical 8-row uint256[][] for 1x1 and 1x2", () => {
  const signals1x1 = ["101", "201", "301", "302", "303", "400", "500", "600"];
  const rows1x1 = restructureTransactPubSignals({ publicSignals: signals1x1 }, 1, 1);
  assert.deepEqual(rows1x1, [[101n], [201n], [301n], [302n], [303n], [400n], [500n], [600n]]);

  const signals1x2 = ["101", "201", "202", "301", "302", "303", "0", BigInt(EMPTY_ADDRESS).toString(), "600"];
  const rows1x2 = restructureTransactPubSignals({ publicSignals: signals1x2 }, 1, 2);
  assert.deepEqual(rows1x2, [[101n], [201n, 202n], [301n], [302n], [303n], [0n], [0n], [600n]]);

  assert.throws(() => restructureTransactPubSignals({ publicSignals: ["1", "2"] }, 1, 1), /Expected 8/);
});

test("syncMerkleTrees verifies state and keystore roots on-chain via isKnownRoot()", async () => {
  const hashService = new PoseidonHashService();
  await hashService.initialize();
  const merkle = new MerkleService({ hashService });
  const stateLeaves = [bigintToHex(11n), bigintToHex(22n), bigintToHex(33n)];
  const keystoreLeaves = [bigintToHex(44n), bigintToHex(55n)];
  const expectedStateRoot = BigInt(merkle.generateTree(stateLeaves).root);
  const expectedKeystoreRoot = BigInt(merkle.generateTree(keystoreLeaves).root);

  const makeBroker = (knownState, knownKeystore) => async ({ role, url, bodyBase64 }) => {
    if (role === "pp_asp" && url.includes("/state-tree/leaves")) {
      return { bodyBase64: Buffer.from(JSON.stringify({ leaves: stateLeaves })).toString("base64") };
    }
    if (role === "pp_asp" && url.includes("/keystore-tree/leaves")) {
      return { bodyBase64: Buffer.from(JSON.stringify({ leaves: keystoreLeaves })).toString("base64") };
    }
    const rpc = JSON.parse(Buffer.from(bodyBase64, "base64").toString("utf8"));
    assert.equal(rpc.method, "eth_call");
    const to = rpc.params[0].to.toLowerCase();
    const isKnown = to === RECIPIENT.toLowerCase() ? knownState : knownKeystore;
    const encoded = encodeAbiParameters([{ type: "bool" }], [isKnown]);
    return { bodyBase64: Buffer.from(JSON.stringify({ jsonrpc: "2.0", id: rpc.id, result: encoded })).toString("base64") };
  };

  const good = await syncMerkleTrees({
    aspBaseUrl: "https://asp.example",
    rpcUrl: "https://rpc.example",
    chainId: 8453,
    poolVault: RECIPIENT,
    keystore: OTHER_RECIPIENT,
    opId: "test-known",
    brokerHttp: makeBroker(true, true),
  });
  assert.equal(good.stateRoot, expectedStateRoot.toString());
  assert.equal(good.keystoreRoot, expectedKeystoreRoot.toString());
  assert.equal(good.stateRootKnownOnChain, true);
  assert.equal(good.keystoreRootKnownOnChain, true);

  const forged = await syncMerkleTrees({
    aspBaseUrl: "https://asp.example",
    rpcUrl: "https://rpc.example",
    chainId: 8453,
    poolVault: RECIPIENT,
    keystore: OTHER_RECIPIENT,
    opId: "test-forged",
    brokerHttp: makeBroker(false, true),
  });
  assert.equal(forged.stateRootKnownOnChain, false);
  assert.equal(forged.keystoreRootKnownOnChain, true);
});

test("proveAndEncodeTransact refuses 1-leaf stubs and non-canonical contextHex when requireSyncedTrees is true", async () => {
  await assert.rejects(
    () => proveAndEncodeTransact({
      circuitFiles: {},
      volatileKeys: { privateNullifyingKey: "0x1", privateRevocableKey: "0x2", viewingPublicKey: "0x02" + "11".repeat(32) },
      ownerAddress: RECIPIENT,
      tokenId: TOKEN,
      inputValueHex: "0x1000",
      changeValueHex: "0x500",
      amountOutHex: "0xb00",
      labelHex: "0x1234",
      inputNoteSecretHex: "0x11",
      changeNoteSecretHex: "0x22",
      processorAddress: PROCESSOR,
      requireSyncedTrees: true,
    }),
    /Synced stateLeavesHex is required/,
  );
});

test("proveAndEncodeDeposit fails closed when volatile keys are locked/absent", async () => {
  await assert.rejects(
    () => proveAndEncodeDeposit({
      circuitFiles: {},
      volatileKeys: null,
      ownerAddress: RECIPIENT,
      tokenId: TOKEN,
      valueHex: "0x1000",
      noteSecretHex: "0x11",
      depositSecretHex: "0x22",
      entrypointAddress: PROCESSOR,
      chainId: 8453,
    }),
    /worker session is locked/i,
  );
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
