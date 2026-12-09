/**
 * Sandboxed Privacy Pools v2 worker entry point (newline-delimited JSON IPC).
 * Sensitive material is kept strictly in volatile RAM and scrubbed from logs.
 */

import { createHash } from "node:crypto";
import readline from "node:readline";
import * as adapter from "./adapter.mjs";

const REDACT_HEX_RE = /0x[0-9a-fA-F]{64,}/g;
const scrubLog = (value) => String(value).replace(REDACT_HEX_RE, "0x[REDACTED]");

for (const method of ["log", "info", "warn", "error", "debug"]) {
  console[method] = (...args) => {
    process.stderr.write(`[ppv2-worker:${method}] ${args.map(scrubLog).join(" ")}\n`);
  };
}

let volatileSessionKeys = null;
let nextBrokerReqId = 1;
const MAX_PENDING_BROKER_REQUESTS = 64;
const BROKER_REQUEST_TIMEOUT_MS = 120_000;
const pendingBrokerRequests = new Map();
let commandQueue = Promise.resolve();

const writeMessage = (msg) => process.stdout.write(`${JSON.stringify(msg)}\n`);

function brokerHttp({ role, opId, method, url, headers = {}, bodyBase64 = null }) {
  if (pendingBrokerRequests.size >= MAX_PENDING_BROKER_REQUESTS) {
    return Promise.reject(new Error("Too many concurrent broker_http requests"));
  }
  const id = nextBrokerReqId++;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      pendingBrokerRequests.delete(id);
      reject(new Error(`broker_http request ${id} timed out`));
    }, BROKER_REQUEST_TIMEOUT_MS);
    if (typeof timer.unref === "function") timer.unref();
    pendingBrokerRequests.set(id, {
      resolve: (val) => {
        clearTimeout(timer);
        resolve(val);
      },
      reject: (err) => {
        clearTimeout(timer);
        reject(err);
      },
    });
    writeMessage({ type: "broker_http", id, role, opId, method, url, headers, bodyBase64 });
  });
}

function wipeSessionKeys() {
  if (!volatileSessionKeys) return;
  volatileSessionKeys.privateNullifyingKey = null;
  volatileSessionKeys.privateRevocableKey = null;
  volatileSessionKeys.viewingPrivateKey = null;
  volatileSessionKeys = null;
}

const OPS = {
  sdk_metadata: () => adapter.getSdkMetadata(),
  derivation_payload: (p) => adapter.buildReferenceSecretDerivationPayload(p.signerAddress),
  derive_account: (p) => {
    const derived = adapter.deriveAccountFromSignature({ ...p, revocableKeyIndex: p.revocableKeyIndex ?? "0x0" });
    volatileSessionKeys = derived.volatileKeys;
    return derived.publicSummary;
  },
  lock_session: () => {
    wipeSessionKeys();
    return { locked: true, hasVolatileKeys: volatileSessionKeys !== null };
  },
  session_status: () => ({
    hasVolatileKeys: volatileSessionKeys !== null,
    signerAddress: volatileSessionKeys?.signerAddress ?? null,
    revocableKeyIndex: volatileSessionKeys?.revocableKeyIndex ?? null,
  }),
  broker_http_get: async (p) => ({
    status: "ok",
    data: await new adapter.BrokerHttpClient(brokerHttp, p.role, p.opId).get(p.url),
  }),
  broker_http_binary_sha256: async (p) => {
    const bytes = await new adapter.BrokerHttpClient(brokerHttp, p.role, p.opId).getBinary(p.url);
    return { byteLength: bytes.byteLength, sha256: createHash("sha256").update(bytes).digest("hex") };
  },
  broker_rpc_block_number: async (p) => ({
    blockNumber: await new adapter.BrokerRpcInteractor(p.rpcUrl, brokerHttp, p.opId).getBlockNumber(),
  }),
  broker_rpc_finalized_block: (p) =>
    new adapter.BrokerRpcInteractor(p.rpcUrl, brokerHttp, p.opId).getFinalizedBlockNumber(),
  check_contract_codehash: (p) => adapter.checkContractCodehash({ ...p, brokerHttp }),
  prove_deposit_local_cache: (p) =>
    adapter.proveDepositFromLocalCache({ ...p, verifyOnChain: p.verifyOnChain ?? null, brokerHttp }),
  prove_and_encode_deposit: (p) =>
    adapter.proveAndEncodeDeposit({
      ...p,
      volatileKeys: volatileSessionKeys,
      verifyOnChain: p.verifyOnChain ?? null,
      brokerHttp,
    }),
  prove_and_encode_ragequit: (p) =>
    adapter.proveAndEncodeRagequit({
      ...p,
      volatileKeys: volatileSessionKeys,
      verifyOnChain: p.verifyOnChain ?? null,
      brokerHttp,
    }),
  prove_and_encode_transact: (p) =>
    adapter.proveAndEncodeTransact({
      ...p,
      volatileKeys: volatileSessionKeys,
      signedFeeCommitment: p.signedFeeCommitment ?? null,
      minUnderlyingOut: p.minUnderlyingOut ?? null,
    }),
  prove_and_encode_transact_1x1: (p) =>
    adapter.proveAndEncodeTransact1x1({
      ...p,
      volatileKeys: volatileSessionKeys,
      signedFeeCommitment: p.signedFeeCommitment ?? null,
      minUnderlyingOut: p.minUnderlyingOut ?? null,
    }),
  fetch_live_relayer_quote: (p) =>
    adapter.fetchLiveRelayerQuote({
      ...p,
      amount: p.amount ?? null,
      recipient: p.recipient ?? null,
      inputs: p.inputs ?? 1,
      outputs: p.outputs ?? 1,
      commit: p.commit ?? true,
      extraGas: p.extraGas ?? false,
      brokerHttp,
    }),
  inspect_base_pp_router: (p) => adapter.inspectBasePPRouterReadOnly({ ...p, brokerHttp }),
  get_latest_asp_root: (p) => adapter.getLatestAspRoot({ ...p, brokerHttp }),
  sync_bulk_asp: (p) =>
    adapter.syncBulkAspAndVerifyOnChain({ ...p, trackedLabels: p.trackedLabels ?? [], brokerHttp }),
  sync_merkle_trees: (p) => adapter.syncMerkleTrees({ ...p, brokerHttp }),
  check_keystore_registration: (p) =>
    adapter.checkKeystoreRegistration({ ...p, volatileKeys: volatileSessionKeys, brokerHttp }),
  get_recipient_viewing_key: (p) => adapter.getRecipientViewingKey({ ...p, brokerHttp }),
  get_commitment_timestamps: (p) => adapter.getCommitmentTimestamps({ ...p, brokerHttp }),
  compute_label_hashes: (p) => adapter.computeLabelHashes(p),
  decrypt_note_data: (p) => adapter.decryptNoteData({ ...p, volatileKeys: volatileSessionKeys }),
  scan_notes_for_account: (p) => adapter.scanNotesForAccount({ ...p, volatileKeys: volatileSessionKeys, brokerHttp }),
  quote_yield_deposit: (p) => adapter.quoteYieldDeposit({ ...p, brokerHttp }),
  quote_yield_withdraw: (p) => adapter.quoteYieldWithdraw({ ...p, brokerHttp }),
  verify_relayer_details: (p) => adapter.verifyRelayerDetails({ ...p, brokerHttp }),
  check_nullifiers_spent: (p) =>
    adapter.checkNullifiersSpent({ ...p, nullifiers: p.nullifiers ?? [], brokerHttp }),
  compute_note_commitment: (p) =>
    adapter.computeNoteCommitmentAndNullifier({ ...p, volatileKeys: volatileSessionKeys }),
  validate_1x2_compat_witness: (p) =>
    adapter.validateAndBuild1x2CompatibilityWitness({ ...p, volatileKeys: volatileSessionKeys }),
  recover_recipient_note: (p) =>
    adapter.recoverRecipientNoteFromNoteData({ ...p, volatileKeys: volatileSessionKeys }),
  probe_direct_network: (p) => adapter.probeDirectNetwork(p.host, p.port),
  probe_disk_write: (p) => adapter.probeDiskWrite(p.path),
};

async function handleCommand(op, params) {
  const fn = OPS[op];
  if (!fn) throw new Error(`Unsupported Privacy Pools worker op: ${op}`);
  return await fn(params);
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });

rl.on("line", (rawLine) => {
  const line = rawLine.trim();
  if (!line) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    writeMessage({ type: "reply", id: null, error: { code: "invalid-json", message: "Malformed worker IPC JSON" } });
    return;
  }

  if (msg.type === "broker_http_reply") {
    const pending = pendingBrokerRequests.get(msg.id);
    if (!pending) return;
    pendingBrokerRequests.delete(msg.id);
    if (msg.ok) pending.resolve(msg.ok);
    else pending.reject(new Error(scrubLog(msg.error?.message ?? "broker_http failed")));
    return;
  }

  if (msg.type === "cmd") {
    commandQueue = commandQueue.then(async () => {
      try {
        const ok = await handleCommand(msg.op, msg.params ?? {});
        writeMessage({ type: "reply", id: msg.id, ok });
      } catch (err) {
        writeMessage({
          type: "reply",
          id: msg.id,
          error: { code: "worker-error", message: scrubLog(err instanceof Error ? err.message : String(err)) },
        });
      }
    });
  }
});

const shutdown = () => {
  for (const [, pending] of pendingBrokerRequests) {
    pending.reject(new Error("worker shutting down"));
  }
  pendingBrokerRequests.clear();
  wipeSessionKeys();
  process.exit(0);
};
rl.on("close", shutdown);
for (const sig of ["SIGTERM", "SIGINT"]) process.on(sig, shutdown);
