/**
 * Sandboxed Privacy Pools v2 worker entry point (newline-delimited JSON IPC).
 *
 * Protocol:
 * - Host -> Worker commands: `{ "type": "cmd", "id": <u64>, "op": "<name>", "params": { ... } }`
 * - Worker -> Host brokered HTTP request: `{ "type": "broker_http", "id": <u64>, ... }`
 * - Host -> Worker brokered HTTP reply: `{ "type": "broker_http_reply", "id": <u64>, "ok"|"error": ... }`
 * - Worker -> Host command reply: `{ "type": "reply", "id": <u64>, "ok"|"error": ... }`
 *
 * Sensitive material (EIP-712 signatures, derived spending/viewing private keys,
 * note secrets, Groth16 witnesses) is NEVER written to stdout, stderr, or disk.
 */

import readline from "node:readline";
import {
  BrokerHttpClient,
  BrokerRpcInteractor,
  buildReferenceSecretDerivationPayload,
  checkContractCodehash,
  checkNullifiersSpent,
  computeNoteCommitmentAndNullifier,
  deriveAccountFromSignature,
  fetchLiveRelayerQuote,
  getSdkMetadata,
  inspectBasePPRouterReadOnly,
  probeDirectNetwork,
  probeDiskWrite,
  proveAndEncodeDeposit,
  proveAndEncodeRagequit,
  proveAndEncodeTransact1x1,
  proveDepositFromLocalCache,
  syncBulkAspAndVerifyOnChain,
  verifyRelayerDetails,
} from "./adapter.mjs";

const REDACT_HEX_RE = /0x[0-9a-fA-F]{64,}/g;
function scrubLog(value) {
  return String(value).replace(REDACT_HEX_RE, "0x[REDACTED]");
}

// Defensive log scrubbing so third-party SDK debug logs can never leak secrets.
for (const method of ["log", "info", "warn", "error", "debug"]) {
  console[method] = (...args) => {
    process.stderr.write(`[ppv2-worker:${method}] ${args.map(scrubLog).join(" ")}\n`);
  };
}

let volatileSessionKeys = null;
let nextBrokerReqId = 1;
const pendingBrokerRequests = new Map();

function writeMessage(msg) {
  process.stdout.write(`${JSON.stringify(msg)}\n`);
}

function brokerHttp(request) {
  const id = nextBrokerReqId++;
  return new Promise((resolve, reject) => {
    pendingBrokerRequests.set(id, { resolve, reject });
    writeMessage({
      type: "broker_http",
      id,
      role: request.role,
      opId: request.opId,
      method: request.method,
      url: request.url,
      headers: request.headers ?? {},
      bodyBase64: request.bodyBase64 ?? null,
    });
  });
}

function wipeSessionKeys() {
  if (volatileSessionKeys) {
    volatileSessionKeys.privateNullifyingKey = null;
    volatileSessionKeys.privateRevocableKey = null;
    volatileSessionKeys.viewingPrivateKey = null;
    volatileSessionKeys = null;
  }
}

async function handleCommand(op, params) {
  switch (op) {
    case "sdk_metadata":
      return getSdkMetadata();

    case "derivation_payload":
      return buildReferenceSecretDerivationPayload(params.signerAddress);

    case "derive_account": {
      const derived = deriveAccountFromSignature({
        signature: params.signature,
        signerAddress: params.signerAddress,
        addressHash: params.addressHash,
        revocableKeyIndex: params.revocableKeyIndex ?? "0x0",
      });
      volatileSessionKeys = derived.volatileKeys;
      return derived.publicSummary;
    }

    case "lock_session": {
      wipeSessionKeys();
      return { locked: true, hasVolatileKeys: volatileSessionKeys !== null };
    }

    case "session_status": {
      return {
        hasVolatileKeys: volatileSessionKeys !== null,
        signerAddress: volatileSessionKeys?.signerAddress ?? null,
        revocableKeyIndex: volatileSessionKeys?.revocableKeyIndex ?? null,
      };
    }

    case "broker_http_get": {
      const client = new BrokerHttpClient(brokerHttp, params.role, params.opId);
      const data = await client.get(params.url);
      return { status: "ok", data };
    }

    case "broker_http_binary_sha256": {
      const { createHash } = await import("node:crypto");
      const client = new BrokerHttpClient(brokerHttp, params.role, params.opId);
      const bytes = await client.getBinary(params.url);
      const sha256 = createHash("sha256").update(bytes).digest("hex");
      return { byteLength: bytes.byteLength, sha256 };
    }

    case "broker_rpc_block_number": {
      const rpc = new BrokerRpcInteractor(params.rpcUrl, brokerHttp, params.opId);
      const blockHex = await rpc.getBlockNumber();
      return { blockNumber: blockHex };
    }

    case "broker_rpc_finalized_block": {
      const rpc = new BrokerRpcInteractor(params.rpcUrl, brokerHttp, params.opId);
      return await rpc.getFinalizedBlockNumber();
    }

    case "check_contract_codehash": {
      return await checkContractCodehash({
        rpcUrl: params.rpcUrl,
        address: params.address,
        expectedCodehash: params.expectedCodehash,
        opId: params.opId,
        brokerHttp,
      });
    }

    case "prove_deposit_local_cache": {
      return await proveDepositFromLocalCache({
        circuitFiles: params.circuitFiles,
        witness: params.witness,
        verifyOnChain: params.verifyOnChain ?? null,
        brokerHttp,
      });
    }

    case "prove_and_encode_deposit": {
      return await proveAndEncodeDeposit({
        circuitFiles: params.circuitFiles,
        witness: params.witness,
        noteData: params.noteData,
        aspCiphertext: params.aspCiphertext,
        verifyOnChain: params.verifyOnChain ?? null,
        brokerHttp,
      });
    }

    case "prove_and_encode_ragequit": {
      return await proveAndEncodeRagequit({
        circuitFiles: params.circuitFiles,
        volatileKeys: volatileSessionKeys,
        ownerAddress: params.ownerAddress,
        tokenId: params.tokenId,
        valueHex: params.valueHex,
        labelHex: params.labelHex,
        noteSecretHex: params.noteSecretHex,
        createdAtBlockHex: params.createdAtBlockHex,
        txHashHex: params.txHashHex,
        verifyOnChain: params.verifyOnChain ?? null,
        brokerHttp,
      });
    }

    case "prove_and_encode_transact_1x1": {
      return await proveAndEncodeTransact1x1({
        circuitFiles: params.circuitFiles,
        volatileKeys: volatileSessionKeys,
        ownerAddress: params.ownerAddress,
        tokenId: params.tokenId,
        inputValueHex: params.inputValueHex,
        changeValueHex: params.changeValueHex,
        amountOutHex: params.amountOutHex,
        labelHex: params.labelHex,
        inputNoteSecretHex: params.inputNoteSecretHex,
        changeNoteSecretHex: params.changeNoteSecretHex,
        contextHex: params.contextHex,
        processorAddress: params.processorAddress,
        transactParamsDataHex: params.transactParamsDataHex,
        signedFeeCommitment: params.signedFeeCommitment ?? null,
        minUnderlyingOut: params.minUnderlyingOut ?? null,
        createdAtBlockHex: params.createdAtBlockHex,
        txHashHex: params.txHashHex,
      });
    }

    case "fetch_live_relayer_quote": {
      return await fetchLiveRelayerQuote({
        relayerBaseUrl: params.relayerBaseUrl,
        chainId: params.chainId,
        kind: params.kind,
        asset: params.asset,
        amount: params.amount ?? null,
        recipient: params.recipient ?? null,
        inputs: params.inputs ?? 1,
        outputs: params.outputs ?? 1,
        commit: params.commit ?? true,
        extraGas: params.extraGas ?? false,
        opId: params.opId,
        brokerHttp,
      });
    }

    case "inspect_base_pp_router": {
      return await inspectBasePPRouterReadOnly({
        rpcUrl: params.rpcUrl,
        ppUsdcAddress: params.ppUsdcAddress,
        ppRouterAddress: params.ppRouterAddress,
        opId: params.opId,
        brokerHttp,
      });
    }

    case "sync_bulk_asp": {
      return await syncBulkAspAndVerifyOnChain({
        aspBaseUrl: params.aspBaseUrl,
        rpcUrl: params.rpcUrl,
        chainId: params.chainId,
        entrypoint: params.entrypoint,
        aspRegistry: params.aspRegistry,
        trackedLabels: params.trackedLabels ?? [],
        opId: params.opId,
        brokerHttp,
      });
    }

    case "verify_relayer_details": {
      return await verifyRelayerDetails({
        relayerBaseUrl: params.relayerBaseUrl,
        chainId: params.chainId,
        expectedEntrypoint: params.expectedEntrypoint,
        expectedPoolVault: params.expectedPoolVault,
        expectedRelay: params.expectedRelay,
        expectedRelayerAddress: params.expectedRelayerAddress,
        opId: params.opId,
        brokerHttp,
      });
    }

    case "check_nullifiers_spent": {
      return await checkNullifiersSpent({
        rpcUrl: params.rpcUrl,
        poolVault: params.poolVault,
        nullifiers: params.nullifiers ?? [],
        opId: params.opId,
        brokerHttp,
      });
    }

    case "compute_note_commitment": {
      return await computeNoteCommitmentAndNullifier({
        volatileKeys: volatileSessionKeys,
        tokenId: params.tokenId,
        valueRaw: params.valueRaw,
        label: params.label,
        saltHex: params.saltHex,
      });
    }

    case "probe_direct_network": {
      return await probeDirectNetwork(params.host, params.port);
    }

    case "probe_disk_write": {
      return probeDiskWrite(params.path);
    }

    default:
      throw new Error(`Unsupported Privacy Pools worker op: ${op}`);
  }
}

const rl = readline.createInterface({
  input: process.stdin,
  crlfDelay: Infinity,
});

rl.on("line", (rawLine) => {
  const line = rawLine.trim();
  if (!line) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }

  if (msg.type === "broker_http_reply") {
    const pending = pendingBrokerRequests.get(msg.id);
    if (!pending) return;
    pendingBrokerRequests.delete(msg.id);
    if (msg.ok) {
      pending.resolve(msg.ok);
    } else {
      pending.reject(new Error(scrubLog(msg.error?.message ?? "broker_http failed")));
    }
    return;
  }

  if (msg.type === "cmd") {
    handleCommand(msg.op, msg.params ?? {})
      .then((result) => {
        writeMessage({ type: "reply", id: msg.id, ok: result });
      })
      .catch((err) => {
        writeMessage({
          type: "reply",
          id: msg.id,
          error: {
            code: "worker-error",
            message: scrubLog(err instanceof Error ? err.message : String(err)),
          },
        });
      });
  }
});

rl.on("close", () => {
  wipeSessionKeys();
  process.exit(0);
});

for (const sig of ["SIGTERM", "SIGINT"]) {
  process.on(sig, () => {
    wipeSessionKeys();
    process.exit(0);
  });
}
