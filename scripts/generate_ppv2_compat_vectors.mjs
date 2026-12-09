#!/usr/bin/env node
/**
 * Generates (or verifies with `--verify`) deterministic, runtime-produced
 * Privacy Pools v2 1x2 native ETH compatibility & adversarial rejection vectors
 * using Cloak's real `@0xbow/privacy-pools-v2-sdk@1.1.0` adapter.
 */
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT_PATH = path.join(ROOT, "docs/0xbow-compatibility-study/vectors/ppv2-1x2-eth-vectors.json");
const adapter = await import(path.join(ROOT, "wallet/privacy-pools-worker/src/adapter.mjs"));
const sdk = await import(path.join(ROOT, "wallet/privacy-pools-worker/node_modules/@0xbow/privacy-pools-v2-sdk/dist/index.js"));
const { privateKeyToAccount } = await import(path.join(ROOT, "wallet/privacy-pools-worker/node_modules/viem/_esm/accounts/index.js"));

const NATIVE_ETH = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
const PROCESSOR = "0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461";
const FEE_RECIPIENT = "0x3333333333333333333333333333333333333333";
const SENDER_ACCT = privateKeyToAccount("0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80");
const RECIPIENT_ACCT = privateKeyToAccount("0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d");
const WRONG_ACCT = privateKeyToAccount("0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a");
const PINNED_EXPIRATION_MS = 1893456000000;

const makeFee = (feeAmount = 10_000_000_000_000_000n) => ({
  asset: NATIVE_ETH,
  feeAmount: feeAmount.toString(),
  expiration: PINNED_EXPIRATION_MS,
  data: new sdk.EvmPayoutRoutingCodec().encode({ recipient: RECIPIENT_ACCT.address, feeRecipient: FEE_RECIPIENT, feeAmount, nativeGas: 0n }),
  signedRelayerCommitment: `0x${"ab".repeat(65)}`,
});

async function expectReject(id, category, enforcementLayer, fn, pat) {
  let caught = null;
  try { await fn(); } catch (err) { caught = err instanceof Error ? err.message : String(err); }
  assert.ok(caught, `Negative vector ${id} unexpectedly succeeded`);
  assert.match(caught, pat, `Negative vector ${id} error mismatch: ${caught}`);
  return {
    id, category, expectedOutcome: "reject", executionKind: "executed_sdk_adapter",
    enforcementLayer, groth16ProofExecuted: false, observedError: caught,
    executedBy: ["@0xbow/privacy-pools-v2-sdk@1.1.0 + wallet/privacy-pools-worker/src/adapter.mjs", "wallet/engine/tests/ppv2_compat_vectors.rs"],
  };
}

const deriveFromAcct = async (acct) => {
  const payload = adapter.buildReferenceSecretDerivationPayload(acct.address);
  return adapter.deriveAccountFromSignature({ signature: await acct.signTypedData(payload), signerAddress: acct.address, addressHash: payload.addressHash, revocableKeyIndex: "0x0" });
};

const [sender, recipient, wrongOwner] = await Promise.all([deriveFromAcct(SENDER_ACCT), deriveFromAcct(RECIPIENT_ACCT), deriveFromAcct(WRONG_ACCT)]);
const hashService = new sdk.PoseidonHashService();
await hashService.initialize();

const transferBase = {
  volatileKeys: sender.volatileKeys, ownerAddress: SENDER_ACCT.address, tokenId: NATIVE_ETH,
  inputValueHex: "0xde0b6b3a7640000", output0ValueHex: "0x58d15e176280000", output1ValueHex: "0x853a0d2313c0000", amountOutHex: "0x0",
  inputLabelHex: "0x123456789abcdef0", inputNoteSecretHex: `0x${"11".repeat(32)}`, output0NoteSecretHex: `0x${"22".repeat(32)}`, output1NoteSecretHex: `0x${"33".repeat(32)}`,
  recipientAddress: RECIPIENT_ACCT.address, recipientViewingPublicKey: recipient.volatileKeys.viewingPublicKey,
  processorAddress: PROCESSOR, transactParamsDataHex: "0x", isWithdraw: false, createdAtTimestampHex: "0x67570000",
};
const transferVec = await adapter.validateAndBuild1x2CompatibilityWitness(transferBase);
const transferMinedLeaf = hashService.hash([sdk.COMMITMENT_LEAF_TAG, transferVec.outputs[1].commitmentHex, "0x67570010"]);
const transferRestore = await adapter.recoverRecipientNoteFromNoteData({
  volatileKeys: recipient.volatileKeys, recipientAddress: RECIPIENT_ACCT.address, noteData: transferVec.noteData[1],
  stateLeavesHex: [transferVec.input.stateLeafHex, transferMinedLeaf], aspLeavesHex: [transferVec.input.labelHashHex], createdAtTimestampHex: "0x67570010",
});
assert.equal(transferRestore.commitment, transferVec.outputs[1].commitment);
assert.equal(transferRestore.inStateTree && transferRestore.inAspTree, true);

const withdrawBase = {
  ...transferBase, output0ValueHex: "0x429d069189e0000", output1ValueHex: "0x853a0d2313c0000", amountOutHex: "0x16345785d8a0000",
  signedFeeCommitment: makeFee(), payoutRecipientAddress: RECIPIENT_ACCT.address, feeAmount: "10000000000000000", isWithdraw: true,
};
const withdrawVec = await adapter.validateAndBuild1x2CompatibilityWitness(withdrawBase);

const negativeVectors = [
  await expectReject("neg-01-wrong-owner-or-auth-secret", "wrong_owner_or_authorization_secret", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, volatileKeys: wrongOwner.volatileKeys, overrideKeystoreLeavesHex: [withdrawVec.keystoreLeafHex] }), /keystore_membership_violation/),
  await expectReject("neg-02a-wrong-state-path", "wrong_state_merkle_path", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, overrideStateLeavesHex: [`0x${"77".repeat(31)}01`] }), /state_membership_violation/),
  await expectReject("neg-02b-wrong-asp-path", "wrong_asp_merkle_path", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, overrideAspLeavesHex: [`0x${"88".repeat(31)}01`] }), /asp_membership_violation/),
  await expectReject("neg-03-incorrect-output-commitment", "incorrect_output_commitment", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, expectedOutputCommitments: [withdrawVec.outputs[0].commitment, "123456789"] }), /output_commitment_mismatch/),
  await expectReject("neg-04a-value-creation", "value_creation_violation", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, output1ValueHex: "0x853a0d2313c0001" }), /value_conservation_violation/),
  await expectReject("neg-04b-amount-bound-2pow128", "amount_bound_violation_ge_2pow128", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, inputValueHex: `0x${(1n << 128n).toString(16)}` }), /amount_bound_violation/),
  await expectReject("neg-05-zero-value-unauthorized-label", "zero_value_output_unauthorized_label_AW_L_01", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, output0ValueHex: "0xc7d713b49da0000", output1ValueHex: "0x0", output1LabelHex: "0xdeadbeef" }), /label_inheritance_violation/),
  await expectReject("neg-06a-changed-fee-in-quote", "mutated_fee_or_routing_context", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, feeAmount: "99999999999999999" }), /feeAmount/i),
  await expectReject("neg-06b-mutated-transaction-context", "mutated_transaction_context_hash", "adapter_witness_validation", () => adapter.validateAndBuild1x2CompatibilityWitness({ ...withdrawBase, overrideContextHex: `0x${"55".repeat(31)}01` }), /context_binding_violation/),
  { id: "neg-07-reused-nullifier-and-upgrade", category: "reused_nullifier_across_transact_ragequit_and_verifier_upgrade", expectedOutcome: "reject", executionKind: "linked_lifecycle_scenario", enforcementLayer: "wallet_lifecycle_and_formal_model", groth16ProofExecuted: false, canonicalNullifierDecimal: withdrawVec.input.nullifier, linkedArtifacts: ["formal/lean/CloakPPv2/SpentNullifierMonotonicity.lean::verifier_upgrade_cannot_revive_spent_note", "wallet/engine/tests/ppv2_recovery_demo_e2e.rs"] },
  { id: "neg-08-asp-root-update-during-preparation", category: "stale_asp_root_mid_preparation", expectedOutcome: "reject_and_require_reprove", executionKind: "linked_lifecycle_scenario", enforcementLayer: "wallet_lifecycle_and_formal_model", groth16ProofExecuted: false, linkedArtifacts: ["formal/models/PrivacyPoolsV2Lifecycle.tla::NoSubmitWithExpiredQuoteOrStaleAspRoot", "wallet/engine/tests/privacy_pools_phase1.rs::phase1_mandatory_failure_modes_quote_expiry_asp_drift_timeout_crash_outage"] },
  { id: "neg-09-post-submit-http-timeout-lost-response", category: "lost_response_after_relay_submission", expectedOutcome: "persist_in_flight_and_reconcile_on_chain_spentNullifiers", executionKind: "linked_lifecycle_scenario", enforcementLayer: "wallet_lifecycle_and_formal_model", groth16ProofExecuted: false, linkedArtifacts: ["wallet/engine/tests/ppv2_recovery_demo_e2e.rs", "formal/conformance/ppv2-lost-response-recovery-valid.jsonl"] },
  { id: "neg-10-restart-with-unresolved-in-flight-payment", category: "restart_blocks_second_spend_until_chain_evidence_resolves", expectedOutcome: "reject_second_spend_while_unresolved_then_reconcile", executionKind: "linked_lifecycle_scenario", enforcementLayer: "wallet_lifecycle_and_formal_model", groth16ProofExecuted: false, linkedArtifacts: ["wallet/engine/tests/ppv2_recovery_demo_e2e.rs", "formal/models/PrivacyPoolsV2Lifecycle.tla::NoDoubleSpendAfterTimeoutOrCrash"] },
];

const detCtxSvc = new sdk.EvmContextHashService();
const sampleNd = [{ hint: `0x${"11".repeat(32)}`, data: "0xdeadbeef" }, { hint: `0x${"22".repeat(32)}`, data: "0xcafebabe" }];
const pack = (v) => {
  const detCtx = detCtxSvc.computeTransactContext(v.transactParams, sampleNd);
  return {
    tokenId: v.tokenId, tokenIdOut: v.tokenIdOut, input: v.input, keystoreLeaf: v.keystoreLeaf, keystoreLeafHex: v.keystoreLeafHex,
    outputs: v.outputs, amountOut: v.amountOut, roots: v.roots,
    canonicalContext: BigInt(detCtx).toString(), canonicalContextHex: detCtx, transactParams: v.transactParams,
    witnessPublicInputs: { ...v.witnessPublicInputs, context: BigInt(detCtx).toString() },
    noteDataByteLengths: v.noteData.map((nd) => ({ hintLengthBytes: (nd.hint.length - 2) / 2, ciphertextLengthBytes: (nd.data.length - 2) / 2 })),
    contextNote: "Deterministic reference context over fixed sample noteData fixtures; live runtime encrypts fresh X25519 ephemeral noteData and binds its exact context.",
  };
};

const corpus = {
  schema: "cloak-ppv2-compat/1x2-eth-vectors/v1",
  scope: {
    asset: "ETH (native)", tokenId: NATIVE_ETH, topology: "1x2 (1 input, 2 outputs, 1 provenance label)",
    ppv2MonorepoCommit: "61fac03acd1fc306164ddc234f7fac4147d04493", sdkPackage: "@0xbow/privacy-pools-v2-sdk@1.1.0",
    baselineAlignmentNote: "0xbow's public app (privacy-pools-website-v2@b04611f) currently vendors @privacy-pools-v2/sdk@1.2.0; exact artifact/circuit alignment is Question 1 before treating vectors as shared cross-implementation conformance.",
    groth16ProofExecuted: false,
    executionSummary: { positiveSdkAdapterCases: 2, negativeExecutedSdkAdapterCases: 9, negativeLinkedLifecycleScenarios: 4 },
    witnessClassification: "synthetic_test_fixture",
    publicOutflowConvention: "amountOut is total public outflow inclusive of any relayer fee leg (never double-counted)", productionClaim: false,
  },
  accounts: { senderPublicSummary: sender.publicSummary, recipientPublicSummary: recipient.publicSummary },
  positiveVectors: [
    {
      id: "pos-01-eth-1x2-private-transfer",
      description: "1.0 ETH input -> 0.4 ETH change + 0.6 ETH recipient + 0 ETH public outflow (single label)",
      executionKind: "executed_sdk_adapter", enforcementLayer: "adapter_witness_validation", groth16ProofExecuted: false,
      executedBy: ["@0xbow/privacy-pools-v2-sdk@1.1.0 + wallet/privacy-pools-worker/src/adapter.mjs", "wallet/engine/tests/ppv2_compat_vectors.rs"],
      ...pack(transferVec),
      recipientIndependentRestoreVerified: {
        recoveredValueWei: transferRestore.value, recoveredCommitment: transferRestore.commitment,
        recoveredNullifier: transferRestore.nullifier, inStateTree: transferRestore.inStateTree, inAspTree: transferRestore.inAspTree,
      },
    },
    {
      id: "pos-02-eth-1x2-withdraw-with-fee-leg",
      description: "1.0 ETH input -> 0.3 ETH change + 0.6 ETH recipient + 0.1 ETH public outflow (0.01 ETH fee included inside amountOut)",
      executionKind: "executed_sdk_adapter", enforcementLayer: "adapter_witness_validation", groth16ProofExecuted: false,
      executedBy: ["@0xbow/privacy-pools-v2-sdk@1.1.0 + wallet/privacy-pools-worker/src/adapter.mjs", "wallet/engine/tests/ppv2_compat_vectors.rs"],
      ...pack(withdrawVec),
      feeIncludedInAmountOutWei: "10000000000000000",
    },
  ],
  negativeVectors,
};

const serialized = `${JSON.stringify(corpus, null, 2)}\n`;
if (process.argv.includes("--verify")) {
  assert.equal(fs.readFileSync(OUT_PATH, "utf8"), serialized, `Committed vector corpus at ${OUT_PATH} drifted from runtime generator`);
  console.log(`PPV2_COMPAT_VECTORS_VERIFIED (${corpus.positiveVectors.length} positive, ${corpus.negativeVectors.length} negative)`);
} else {
  fs.mkdirSync(path.dirname(OUT_PATH), { recursive: true });
  fs.writeFileSync(OUT_PATH, serialized, "utf8");
  console.log(`Wrote ${OUT_PATH} (${corpus.positiveVectors.length} positive, ${corpus.negativeVectors.length} negative)`);
}
