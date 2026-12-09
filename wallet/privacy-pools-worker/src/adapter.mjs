/**
 * Single replaceable Privacy Pools v2 SDK adapter for Cloak Shielded Wallet.
 *
 * Security invariants:
 * - Zero direct `fetch`/`http`/`https`/`net`/`dns` for protocol traffic — every
 *   request routes through the Rust host transport broker over IPC (`brokerHttp`).
 * - Zero persistent disk writes — host `CSW2` encrypted storage owns state.
 * - Derived spending keys stay strictly in volatile RAM and are never logged.
 */

import { createHash } from "node:crypto";
import dns from "node:dns/promises";
import fs from "node:fs";
import net from "node:net";
import {
  APP_IDENTIFIER,
  AddressSchema,
  COMMITMENT_LEAF_TAG,
  CryptoService,
  DEFAULT_CIRCUIT_MANIFEST,
  DEPLOYMENTS,
  EMPTY_ADDRESS,
  ENTRYPOINT_DEPOSIT_ABI,
  EvmContextHashService,
  EvmPayoutRoutingCodec,
  Groth16Prover,
  KeystoreManager,
  METADATA_STANDARD,
  MerkleService,
  NoteComputationService,
  PoseidonHashService,
  ProofService,
  WitnessPreparationService,
  assertDecodedPayoutRoutingMatchesQuote,
  assertFeeCommitmentLive,
  bigintToHex,
  decodeNoteData,
} from "@0xbow/privacy-pools-v2-sdk";
import {
  decodeEventLog,
  decodeFunctionData,
  decodeFunctionResult,
  encodeFunctionData,
  keccak256,
  toBytes,
  toFunctionSelector,
  toHex,
} from "viem";

export const SECRET_DERIVATION_PURPOSE =
  "This signature is used to deterministically derive application-specific secrets " +
  "from your master seed. It is not a transaction and will not cost any gas.";

export const ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";
const ZERO_BYTES32 = `0x${"00".repeat(32)}`;
const errMsg = (err) => (err instanceof Error ? err.message : String(err));

export function buildReferenceSecretDerivationPayload(signerAddress) {
  const addressHash = keccak256(toBytes(signerAddress));
  const salt = keccak256(toHex(APP_IDENTIFIER));
  return {
    domain: {
      name: "Standardized Secret Derivation",
      version: "1",
      verifyingContract: ZERO_ADDRESS,
      salt,
    },
    types: {
      SecretDerivation: [
        { name: "purpose", type: "string" },
        { name: "addressHash", type: "bytes32" },
      ],
    },
    primaryType: "SecretDerivation",
    message: { purpose: SECRET_DERIVATION_PURPOSE, addressHash },
    addressHash,
  };
}

export function deriveAccountFromSignature({
  signature,
  signerAddress,
  addressHash,
  revocableKeyIndex = "0x0",
}) {
  const keystoreManager = KeystoreManager.fromSignature(
    { signature, signerAddress, addressHash, revocableKeyIndex },
    { cryptoService: new CryptoService() },
  );
  const privateNullifyingKey = keystoreManager.getPrivateNullifyingKey();
  const privateRevocableKey = keystoreManager.getPrivateRevocableKey();
  const { privateKey: viewingPrivateKey, publicKey: viewingPublicKey } =
    keystoreManager.getViewingKeyPair();

  const keyFingerprintSha256 = createHash("sha256")
    .update("cloak.ppv2.key-fingerprint.v1\x1f")
    .update(
      [privateNullifyingKey, privateRevocableKey, viewingPrivateKey, viewingPublicKey]
        .map(String)
        .join("\x1f"),
    )
    .digest("hex");

  return {
    volatileKeys: {
      privateNullifyingKey,
      privateRevocableKey,
      viewingPrivateKey,
      viewingPublicKey,
      revocableKeyIndex,
      signerAddress,
    },
    publicSummary: {
      signerAddress,
      revocableKeyIndex,
      viewingPublicKey: String(viewingPublicKey),
      keyFingerprintSha256,
    },
  };
}

export function getSdkMetadata() {
  return {
    sdkPackage: "@0xbow/privacy-pools-v2-sdk",
    appIdentifier: APP_IDENTIFIER,
    deployments: DEPLOYMENTS,
    circuitCount: Object.keys(DEFAULT_CIRCUIT_MANIFEST).length,
    circuitManifest: DEFAULT_CIRCUIT_MANIFEST,
  };
}

export class BrokerHttpClient {
  constructor(brokerHttp, defaultRole, opId) {
    this.brokerHttp = brokerHttp;
    this.defaultRole = defaultRole;
    this.opId = opId;
  }

  async #request(method, url, body, options = {}, binary = false) {
    const isPost = method === "POST";
    const resp = await this.brokerHttp({
      role: options.role ?? this.defaultRole,
      opId: this.opId,
      method,
      url,
      headers: isPost
        ? { "content-type": "application/json", ...(options.headers ?? {}) }
        : (options.headers ?? {}),
      bodyBase64: isPost ? Buffer.from(JSON.stringify(body), "utf8").toString("base64") : null,
    });
    const raw = Buffer.from(resp.bodyBase64, "base64");
    return binary ? new Uint8Array(raw) : JSON.parse(raw.toString("utf8"));
  }

  get(url, options) {
    return this.#request("GET", url, null, options);
  }
  post(url, body, options) {
    return this.#request("POST", url, body, options);
  }
  getBinary(url, options) {
    return this.#request("GET", url, null, options, true);
  }
}

export class BrokerRpcInteractor {
  constructor(rpcUrl, brokerHttp, opId) {
    this.rpcUrl = rpcUrl;
    this.http = new BrokerHttpClient(brokerHttp, "pp_rpc", opId);
    this.nextRpcId = 1;
  }

  async rpcCall(method, params) {
    const json = await this.http.post(this.rpcUrl, {
      jsonrpc: "2.0",
      id: this.nextRpcId++,
      method,
      params,
    });
    if (json.error) throw new Error(`RPC error (${json.error.code}): ${json.error.message}`);
    return json.result;
  }

  getBlockNumber() {
    return this.rpcCall("eth_blockNumber", []);
  }

  async getFinalizedBlockNumber() {
    try {
      const block = await this.rpcCall("eth_getBlockByNumber", ["finalized", false]);
      return block?.number
        ? { status: "finalized", blockNumber: block.number }
        : { status: "unsupported" };
    } catch (err) {
      return { status: "unavailable", reason: errMsg(err) };
    }
  }

  async readContract({ address, abi, functionName, args = [] }) {
    const data = encodeFunctionData({ abi, functionName, args });
    const raw = await this.rpcCall("eth_call", [{ to: address, data }, "latest"]);
    return decodeFunctionResult({ abi, functionName, data: raw });
  }
}

export async function probeDirectNetwork(host, port) {
  const results = {};
  try {
    await fetch(`http://${host}:${port}/canary`);
    results.directFetch = { blocked: false };
  } catch (err) {
    results.directFetch = { blocked: true, error: errMsg(err) };
  }

  results.directTcp = await new Promise((resolve) => {
    const socket = net.createConnection({ host, port });
    const done = (res) => {
      clearTimeout(timer);
      socket.destroy();
      resolve(res);
    };
    const timer = setTimeout(() => done({ blocked: true, error: "timeout" }), 1500);
    socket.once("connect", () => done({ blocked: false }));
    socket.once("error", (err) => {
      clearTimeout(timer);
      resolve({ blocked: true, error: err.code || err.message });
    });
  });

  try {
    const addr = await dns.lookup("api-v2.0xbow.io");
    results.directDns = { blocked: false, address: addr.address };
  } catch (err) {
    results.directDns = { blocked: true, error: errMsg(err) };
  }
  return results;
}

export function probeDiskWrite(targetPath) {
  try {
    fs.writeFileSync(targetPath, "sandbox-escape-attempt", "utf8");
    return { blocked: false };
  } catch (err) {
    return { blocked: true, code: err?.code ?? null, error: errMsg(err) };
  }
}

export class VerifiedLocalPathArtifacts {
  constructor(circuitFilesByName) {
    this.circuitFilesByName = circuitFilesByName;
  }

  readAndVerify(filePath, expectedSha256, label) {
    if (!filePath || typeof filePath !== "string") {
      throw new Error(`Missing verified cache path for ${label}`);
    }
    const buf = fs.readFileSync(filePath);
    const actualSha256 = createHash("sha256").update(buf).digest("hex");
    if (!expectedSha256 || actualSha256.toLowerCase() !== String(expectedSha256).toLowerCase()) {
      throw new Error(`SHA-256 verification failed for ${label}`);
    }
    return new Uint8Array(buf);
  }

  #load(circuitName, pathKey, shaKey, ext) {
    const entry = this.circuitFilesByName[circuitName];
    if (!entry) throw new Error(`No verified local artifact paths for circuit ${circuitName}`);
    return this.readAndVerify(entry[pathKey], entry[shaKey], `${circuitName}.${ext}`);
  }

  async getWasm(c) { return this.#load(c, "wasmPath", "wasmSha256", "wasm"); }
  async getProvingKey(c) { return this.#load(c, "provingKeyPath", "provingKeySha256", "zkey"); }
  async getVerificationKey(c) { return this.#load(c, "verificationKeyPath", "verificationKeySha256", "vkey.json"); }
}

const fnAbi = (name, inputs, outputs = [], stateMutability = "view") => [
  { type: "function", name, inputs, outputs, stateMutability },
];
const proofTuple = (name, pubType) => ({
  name,
  type: "tuple",
  components: [
    { name: "pA", type: "uint256[2]" },
    { name: "pB", type: "uint256[2][2]" },
    { name: "pC", type: "uint256[2]" },
    { name: "pubSignals", type: pubType },
  ],
});
const verifyProofAbi = (pubType) =>
  fnAbi(
    "verifyProof",
    [
      { name: "_pA", type: "uint256[2]" },
      { name: "_pB", type: "uint256[2][2]" },
      { name: "_pC", type: "uint256[2]" },
      { name: "_pubSignals", type: pubType },
    ],
    [{ name: "", type: "bool" }],
  );
const TRANSACT_PARAMS_TUPLE = (name) => ({
  name,
  type: "tuple",
  components: [{ name: "processor", type: "address" }, { name: "data", type: "bytes" }],
});
const NOTE_DATA_TUPLE = (name) => ({
  name,
  type: "tuple[]",
  components: [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }],
});

const DEPOSIT_VERIFIER_ABI = verifyProofAbi("uint256[4]");
const RAGEQUIT_VERIFIER_ABI = verifyProofAbi("uint256[7]");
const ASP_REGISTRY_ABI = fnAbi("latestASPRoot", [], [{ name: "", type: "uint256" }]);
const IS_KNOWN_ROOT_ABI = fnAbi("isKnownRoot", [{ name: "_root", type: "uint256" }], [{ name: "isKnown_", type: "bool" }]);
const POOL_VAULT_SPENT_ABI = fnAbi("spentNullifiers", [{ name: "_nullifierHash", type: "uint256" }], [{ name: "when_", type: "uint256" }]);
const POOL_VAULT_COMMITMENTS_ABI = fnAbi("commitments", [{ name: "_commitmentHash", type: "uint256" }], [{ name: "createdAt_", type: "uint256" }]);
const POOL_VAULT_RAGEQUIT_ABI = fnAbi("ragequit", [proofTuple("_proof", "uint256[7]")], [], "nonpayable");
const POOL_VAULT_TRANSACT_ABI = fnAbi(
  "transact",
  [proofTuple("_proof", "uint256[][]"), TRANSACT_PARAMS_TUPLE("_transactParams"), NOTE_DATA_TUPLE("_noteData")],
  [],
  "nonpayable",
);
const KEYSTORE_READ_ABI = [
  ...fnAbi("nullifyingKeys", [{ name: "_account", type: "address" }], [{ name: "nullifyingKeyHash_", type: "uint256" }]),
  ...fnAbi("viewingKeys", [{ name: "_account", type: "address" }], [{ name: "viewingKey_", type: "bytes32" }]),
  ...IS_KNOWN_ROOT_ABI,
];
const KEYSTORE_WRITE_ABI = [
  ...fnAbi("setAuthPolicy", [{ name: "_authDigest", type: "uint256" }, { name: "_nullifyingKeyHash", type: "uint256" }], [], "nonpayable"),
  ...fnAbi("setViewingKey", [{ name: "_viewingKey", type: "bytes32" }], [], "nonpayable"),
];
const POOL_VAULT_LEAVES_INSERTED_ABI = [{ type: "event", name: "LeavesInserted", inputs: [{ name: "_newLeaves", type: "uint256[]", indexed: false }, { name: "_root", type: "uint256", indexed: false }, { name: "_startIndex", type: "uint256", indexed: false }] }];
const POOL_VAULT_NOTE_ABI = [{ type: "event", name: "Note", inputs: [{ name: "_hint", type: "bytes32", indexed: true }, { name: "_data", type: "bytes", indexed: false }] }];
const KEYSTORE_EVENTS_ABI = [
  { type: "event", name: "LeafInserted", inputs: [{ name: "_newLeaf", type: "uint256", indexed: false }, { name: "_root", type: "uint256", indexed: false }, { name: "_leafIndex", type: "uint256", indexed: false }] },
  { type: "event", name: "LeafUpdated", inputs: [{ name: "_newLeaf", type: "uint256", indexed: false }, { name: "_root", type: "uint256", indexed: false }, { name: "_leafIndex", type: "uint256", indexed: false }] },
];
const LEAVES_INSERTED_TOPIC = keccak256(toBytes("LeavesInserted(uint256[],uint256,uint256)"));
const NOTE_EVENT_TOPIC = keccak256(toBytes("Note(bytes32,bytes)"));
const LEAF_INSERTED_TOPIC = keccak256(toBytes("LeafInserted(uint256,uint256,uint256)"));
const LEAF_UPDATED_TOPIC = keccak256(toBytes("LeafUpdated(uint256,uint256,uint256)"));
const MIN_PLAUSIBLE_NOTE_TIMESTAMP = 1_000_000_000n;
const STRICT_DECIMAL_RE = /^\d+$/;
const PP_ROUTER_DEPOSIT_ABI = fnAbi("depositExactShares", [proofTuple("proof", "uint256[4]"), { name: "noteData", type: "tuple", components: [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }] }, { name: "aspCiphertext", type: "bytes" }, { name: "maxUnderlyingIn", type: "uint256" }], [], "nonpayable");
const PP_ROUTER_DEPOSIT_NATIVE_ABI = fnAbi("depositExactSharesNative", [proofTuple("proof", "uint256[4]"), { name: "noteData", type: "tuple", components: [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }] }, { name: "aspCiphertext", type: "bytes" }], [], "payable");
const PP_ROUTER_WITHDRAW_ABI = fnAbi("withdrawToUnderlying", [proofTuple("proof", "uint256[][]"), TRANSACT_PARAMS_TUPLE("transactParams"), NOTE_DATA_TUPLE("noteData"), { name: "minUnderlyingOut", type: "uint256" }], [{ name: "toRecipient", type: "uint256" }, { name: "fee", type: "uint256" }], "payable");
const PP_ROUTER_QUOTE_ABI = [...fnAbi("quote", [{ name: "value", type: "uint256" }], [{ name: "underlyingNeeded", type: "uint256" }, { name: "total", type: "uint256" }]), ...fnAbi("quoteWithdraw", [{ name: "shares", type: "uint256" }], [{ name: "underlyingOut", type: "uint256" }])];
const PP_YIELD_TOKEN_VIEW_ABI = [...fnAbi("symbol", [], [{ name: "", type: "string" }]), ...fnAbi("decimals", [], [{ name: "", type: "uint8" }]), ...fnAbi("exchangeRate", [], [{ name: "", type: "uint256" }]), ...fnAbi("previewDeposit", [{ name: "assets", type: "uint256" }], [{ name: "shares", type: "uint256" }]), ...fnAbi("previewRedeem", [{ name: "shares", type: "uint256" }], [{ name: "assets", type: "uint256" }])];

let sharedPoseidonService = null;
async function getPoseidonService() {
  if (!sharedPoseidonService) {
    const svc = new PoseidonHashService();
    await svc.initialize();
    sharedPoseidonService = svc;
  }
  return sharedPoseidonService;
}

async function proveAndVerify({
  circuitName,
  circuitFiles,
  prove,
  verify,
  label,
  verifyOnChain = null,
  verifierAbi = null,
  brokerHttp = null,
}) {
  const proofService = new ProofService({
    circuitArtifacts: new VerifiedLocalPathArtifacts({ [circuitName]: circuitFiles }),
    groth16Prover: new Groth16Prover(),
  });
  const t0 = Date.now();
  const proofResult = await prove(proofService);
  const proveMs = Date.now() - t0;
  const localVerified = await verify(proofService, proofResult);
  if (!localVerified) throw new Error(`Local Groth16 ${label} verification failed`);
  const formatted = proofService.formatForChain(proofResult);

  let onChainVerified = null;
  if (verifyOnChain) {
    if (!brokerHttp) throw new Error(`brokerHttp required for on-chain ${label} verifier check`);
    const rpc = new BrokerRpcInteractor(verifyOnChain.rpcUrl, brokerHttp, verifyOnChain.opId);
    onChainVerified = Boolean(
      await rpc.readContract({
        address: verifyOnChain.verifierAddress,
        abi: verifierAbi,
        functionName: "verifyProof",
        args: [formatted.pA, formatted.pB, formatted.pC, formatted.pubSignals],
      }),
    );
  }
  return { proofResult, formatted, localVerified, onChainVerified, proveMs };
}

async function createWitnessContext(volatileKeys, ownerAddress, action) {
  if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.privateRevocableKey) {
    throw new Error(`Worker session locked; derive/unlock account before ${action} proving`);
  }
  const hashService = await getPoseidonService();
  const cryptoService = new CryptoService();
  const merkleService = new MerkleService({ hashService });
  const ncs = new NoteComputationService({ hashService, cryptoService });
  const witnessSvc = new WitnessPreparationService({
    noteComputationService: ncs,
    hashService,
    merkleService,
    addressSchema: AddressSchema,
  });
  const authDigest = ncs.computeAuthDigest(volatileKeys.privateRevocableKey);
  const nullifyingKeyHash = hashService.hash([volatileKeys.privateNullifyingKey]);
  const keystoreLeaf = hashService.hash([ownerAddress, nullifyingKeyHash, authDigest]);
  const makeNote = ({ tokenId, value, label, noteSecret, status, createdAtBlock, txHash, owner = ownerAddress, isOwned = true }) => {
    const noteAddressHash = ncs.computeNoteAddressHash(owner, noteSecret);
    const commitment = ncs.computeFullCommitment({ noteAddressHash, tokenId, value, label });
    return {
      noteAddressHash,
      commitment,
      value,
      tokenId,
      label,
      noteSecret,
      ownerAddress: owner,
      metadata: METADATA_STANDARD,
      status,
      isOwned,
      ...(createdAtBlock !== undefined ? { createdAtBlock, spentAtBlock: null, txHash } : {}),
    };
  };
  return { hashService, ncs, witnessSvc, keystoreLeaf, makeNote };
}

export async function proveDepositFromLocalCache({ circuitFiles, witness, verifyOnChain = null, brokerHttp = null }) {
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "deposit", circuitFiles, prove: (ps) => ps.proveDeposit(witness), verify: (ps, pr) => ps.verifyDeposit(pr),
    label: "deposit proof", verifyOnChain, verifierAbi: DEPOSIT_VERIFIER_ABI, brokerHttp,
  });
  return { localVerified, onChainVerified, proveMs, pA: formatted.pA.map(String), pB: formatted.pB.map((r) => r.map(String)), pC: formatted.pC.map(String), pubSignals: formatted.pubSignals.map(String) };
}

export async function checkContractCodehash({ rpcUrl, address, expectedCodehash, opId, brokerHttp }) {
  const code = await new BrokerRpcInteractor(rpcUrl, brokerHttp, opId).rpcCall("eth_getCode", [address, "latest"]);
  if (!code || code === "0x") throw new Error(`No bytecode deployed at ${address}`);
  const actualCodehash = keccak256(code);
  return { address, actualCodehash, expectedCodehash, matches: actualCodehash.toLowerCase() === String(expectedCodehash).toLowerCase() };
}

export async function syncBulkAspAndVerifyOnChain({ aspBaseUrl, rpcUrl, chainId, entrypoint, aspRegistry, trackedLabels = [], includeLeaves = false, opId, brokerHttp }) {
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId), rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const aspData = await aspHttp.get(`${aspBaseUrl.replace(/\/$/, "")}/association-set/leaves?chainId=${chainId}&entrypoint=${entrypoint}`);
  const leavesRaw = Array.isArray(aspData?.leaves) ? aspData.leaves : [];
  if (leavesRaw.length === 0) throw new Error("ASP returned empty association set leaves");
  const onChainRootBigInt = BigInt(await rpc.readContract({ address: aspRegistry, abi: ASP_REGISTRY_ABI, functionName: "latestASPRoot" }));
  const hashService = await getPoseidonService(), ncs = new NoteComputationService({ hashService, cryptoService: new CryptoService() });
  const leavesHex = leavesRaw.map((l) => bigintToHex(BigInt(l)));
  const computedRootBigInt = BigInt(new MerkleService({ hashService }).generateTree(leavesHex).root);
  const leafSet = new Set(leavesRaw.map((l) => BigInt(l).toString())), trackedLabelHashes = {}, approvedLabels = [];
  for (const rawLabel of trackedLabels.map(String)) {
    try {
      const labelHashHex = ncs.computeLabelHash(bigintToHex(BigInt(rawLabel)));
      trackedLabelHashes[rawLabel] = bigintToHex(BigInt(labelHashHex));
      if (leafSet.has(BigInt(labelHashHex).toString())) approvedLabels.push(rawLabel);
    } catch { /* ignore malformed label */ }
  }
  return { onChainRoot: onChainRootBigInt.toString(), computedRoot: computedRootBigInt.toString(), leafCount: leavesRaw.length, rootMatchesOnChain: computedRootBigInt === onChainRootBigInt, approvedLabels, trackedLabelHashes, ...(includeLeaves ? { leavesHex } : {}) };
}

export async function getLatestAspRoot({ rpcUrl, aspRegistry, opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const onChainRootBigInt = BigInt(
    await rpc.readContract({ address: aspRegistry, abi: ASP_REGISTRY_ABI, functionName: "latestASPRoot" }),
  );
  return { onChainRoot: onChainRootBigInt.toString() };
}

async function fetchTypedLogsRange(rpc, address, topics, fromBlock, toBlock, chunkSize = 10_000n) {
  const out = [];
  const fetchChunk = async (start, end) => {
    try {
      const logs = await rpc.rpcCall("eth_getLogs", [{
        address,
        topics,
        fromBlock: `0x${start.toString(16)}`,
        toBlock: `0x${end.toString(16)}`,
      }]);
      if (Array.isArray(logs)) out.push(...logs);
    } catch (err) {
      if (end <= start) throw err;
      const msg = errMsg(err).toLowerCase();
      const isRangeLimit = msg.includes("limit") || msg.includes("range") || msg.includes("too many") || msg.includes("exceed") || msg.includes("10000");
      if (!isRangeLimit) throw err;
      const mid = start + (end - start) / 2n;
      await fetchChunk(start, mid);
      await fetchChunk(mid + 1n, end);
    }
  };
  for (let start = fromBlock; start <= toBlock; start += chunkSize) {
    const end = start + chunkSize - 1n < toBlock ? start + chunkSize - 1n : toBlock;
    await fetchChunk(start, end);
  }
  return out;
}

export async function syncMerkleTrees({ aspBaseUrl, rpcUrl, chainId, entrypoint = null, poolVault, keystore, fromBlock = 0, toBlock = null, opId, brokerHttp }) {
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const base = aspBaseUrl.replace(/\/$/, "");
  if (!entrypoint) throw new Error("entrypoint is required for Privacy Pools v2 event-snapshot tree sync");
  const snapshot = await aspHttp.get(`${base}/${chainId}/public/event-snapshot/payload?entrypoint=${entrypoint}`);
  if (!snapshot || typeof snapshot !== "object" || !Array.isArray(snapshot.leaves) || !Array.isArray(snapshot.keystoreLeaves)) {
    throw new Error("ASP event-snapshot payload missing required leaves or keystoreLeaves arrays");
  }
  const stateLeavesHex = [], keystoreLeavesHex = [];
  for (const row of snapshot.leaves) {
    const idx = Number(row.leafIndex);
    if (!Number.isSafeInteger(idx) || idx < 0) throw new Error(`Invalid state leafIndex in ASP snapshot: ${row.leafIndex}`);
    stateLeavesHex[idx] = bigintToHex(BigInt(row.leaf));
  }
  for (const row of snapshot.keystoreLeaves) {
    const idx = Number(row.leafIndex);
    if (!Number.isSafeInteger(idx) || idx < 0) throw new Error(`Invalid keystore leafIndex in ASP snapshot: ${row.leafIndex}`);
    keystoreLeavesHex[idx] = bigintToHex(BigInt(row.leaf));
  }
  const snapshotBlock = snapshot.snapshotBlockNumber != null ? BigInt(snapshot.snapshotBlockNumber) : (BigInt(fromBlock) > 0n ? BigInt(fromBlock) - 1n : 0n);
  const endBlock = toBlock != null ? BigInt(toBlock) : BigInt(await rpc.getBlockNumber());
  if (endBlock > snapshotBlock) {
    const [stateLogs, ksLogs] = await Promise.all([
      fetchTypedLogsRange(rpc, poolVault, [LEAVES_INSERTED_TOPIC], snapshotBlock + 1n, endBlock),
      fetchTypedLogsRange(rpc, keystore, [[LEAF_INSERTED_TOPIC, LEAF_UPDATED_TOPIC]], snapshotBlock + 1n, endBlock),
    ]);
    for (const log of stateLogs) {
      const decoded = decodeEventLog({ abi: POOL_VAULT_LEAVES_INSERTED_ABI, data: log.data, topics: log.topics });
      if (decoded.eventName !== "LeavesInserted") continue;
      const startIndex = Number(decoded.args._startIndex);
      decoded.args._newLeaves.forEach((leaf, i) => { stateLeavesHex[startIndex + i] = bigintToHex(BigInt(leaf)); });
    }
    for (const log of ksLogs) {
      const decoded = decodeEventLog({ abi: KEYSTORE_EVENTS_ABI, data: log.data, topics: log.topics });
      if (decoded.eventName === "LeafInserted" || decoded.eventName === "LeafUpdated") {
        keystoreLeavesHex[Number(decoded.args._leafIndex)] = bigintToHex(BigInt(decoded.args._newLeaf));
      }
    }
  }
  for (let i = 0; i < stateLeavesHex.length; i++) if (!stateLeavesHex[i]) throw new Error(`Sparse hole in synced state tree at index ${i}`);
  for (let i = 0; i < keystoreLeavesHex.length; i++) if (!keystoreLeavesHex[i]) throw new Error(`Sparse hole in synced keystore tree at index ${i}`);
  const merkle = new MerkleService({ hashService: await getPoseidonService() });
  const stateRoot = stateLeavesHex.length > 0 ? BigInt(merkle.generateTree(stateLeavesHex).root).toString() : null;
  const keystoreRoot = keystoreLeavesHex.length > 0 ? BigInt(merkle.generateTree(keystoreLeavesHex).root).toString() : null;
  const stateRootKnownOnChain = stateRoot !== null ? Boolean(await rpc.readContract({ address: poolVault, abi: IS_KNOWN_ROOT_ABI, functionName: "isKnownRoot", args: [BigInt(stateRoot)] })) : false;
  const keystoreRootKnownOnChain = keystoreRoot !== null ? Boolean(await rpc.readContract({ address: keystore, abi: IS_KNOWN_ROOT_ABI, functionName: "isKnownRoot", args: [BigInt(keystoreRoot)] })) : false;
  return { snapshotBlockNumber: snapshotBlock.toString(), syncedToBlock: endBlock.toString(), stateLeavesHex, keystoreLeavesHex, stateLeafCount: stateLeavesHex.length, keystoreLeafCount: keystoreLeavesHex.length, stateRoot, keystoreRoot, stateRootKnownOnChain, keystoreRootKnownOnChain };
}

export async function checkKeystoreRegistration({ rpcUrl, keystore, ownerAddress, volatileKeys, opId, brokerHttp }) {
  if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.privateRevocableKey || !volatileKeys?.viewingPublicKey) {
    throw new Error("Worker session locked; derive/unlock account before checking keystore registration");
  }
  const hashService = await getPoseidonService();
  const ncs = new NoteComputationService({ hashService, cryptoService: new CryptoService() });
  const authDigest = ncs.computeAuthDigest(volatileKeys.privateRevocableKey);
  const nullifyingKeyHash = hashService.hash([volatileKeys.privateNullifyingKey]);
  const keystoreLeaf = hashService.hash([ownerAddress, nullifyingKeyHash, authDigest]);
  const viewingPublicKey = String(volatileKeys.viewingPublicKey);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const [onChainNullifyingRaw, onChainViewingRaw] = await Promise.all([
    rpc.readContract({ address: keystore, abi: KEYSTORE_READ_ABI, functionName: "nullifyingKeys", args: [ownerAddress] }),
    rpc.readContract({ address: keystore, abi: KEYSTORE_READ_ABI, functionName: "viewingKeys", args: [ownerAddress] }),
  ]);
  const [onChainNullifying, onChainViewingHex] = [BigInt(onChainNullifyingRaw), String(onChainViewingRaw)];
  const onChainViewingBig = BigInt(onChainViewingHex);
  return {
    ownerAddress, keystore,
    authPolicyRegistered: onChainNullifying !== 0n, authPolicyMatchesLocal: onChainNullifying === BigInt(nullifyingKeyHash),
    viewingKeyRegistered: onChainViewingBig !== 0n, viewingKeyMatchesLocal: onChainViewingHex.toLowerCase() === viewingPublicKey.toLowerCase(),
    keystoreLeaf: bigintToHex(BigInt(keystoreLeaf)), authDigest: bigintToHex(BigInt(authDigest)),
    nullifyingKeyHash: bigintToHex(BigInt(nullifyingKeyHash)), viewingPublicKey,
    onChainViewingKey: onChainViewingBig !== 0n ? onChainViewingHex : null,
    setAuthPolicyCalldata: encodeFunctionData({ abi: KEYSTORE_WRITE_ABI, functionName: "setAuthPolicy", args: [BigInt(authDigest), BigInt(nullifyingKeyHash)] }),
    setViewingKeyCalldata: encodeFunctionData({ abi: KEYSTORE_WRITE_ABI, functionName: "setViewingKey", args: [viewingPublicKey] }),
  };
}

export async function getRecipientViewingKey({ rpcUrl, keystore, recipientAddress, opId, brokerHttp }) {
  const hex = String(await new BrokerRpcInteractor(rpcUrl, brokerHttp, opId).readContract({ address: keystore, abi: KEYSTORE_READ_ABI, functionName: "viewingKeys", args: [recipientAddress] }));
  const registered = BigInt(hex) !== 0n;
  return { recipientAddress, registered, viewingPublicKey: registered ? hex : null };
}

export async function getCommitmentTimestamps({ rpcUrl, poolVault, commitments = [], opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const timestamps = {};
  for (const c of commitments) {
    timestamps[String(c)] = BigInt(await rpc.readContract({ address: poolVault, abi: POOL_VAULT_COMMITMENTS_ABI, functionName: "commitments", args: [BigInt(c)] })).toString();
  }
  return { timestamps };
}

export async function computeLabelHashes({ labels = [] }) {
  const ncs = new NoteComputationService({ hashService: await getPoseidonService(), cryptoService: new CryptoService() });
  const labelHashes = {};
  for (const l of labels) labelHashes[String(l)] = bigintToHex(BigInt(ncs.computeLabelHash(bigintToHex(BigInt(l)))));
  return { labelHashes };
}

export async function decryptNoteData({ noteData, volatileKeys }) {
  if (!volatileKeys?.viewingPrivateKey) throw new Error("Worker session locked; derive/unlock keys before decrypting noteData");
  const rawHex = String(noteData?.data ?? "");
  if (!rawHex.startsWith("0x") || rawHex.length <= 66) return { matched: false };
  const cryptoService = new CryptoService();
  const ncs = new NoteComputationService({ hashService: await getPoseidonService(), cryptoService });
  try {
    const sharedSecret = cryptoService.ecdh(volatileKeys.viewingPrivateKey, `0x${rawHex.slice(2, 66)}`);
    const dec = ncs.decodeNotePayload(cryptoService.decrypt(`0x${rawHex.slice(66)}`, sharedSecret));
    return { matched: true, noteSecret: dec.noteSecret, value: BigInt(dec.value).toString(), valueHex: bigintToHex(BigInt(dec.value)), tokenId: dec.tokenId, label: BigInt(dec.label).toString(), labelHex: bigintToHex(BigInt(dec.label)), labelHash: bigintToHex(BigInt(ncs.computeLabelHash(dec.label))) };
  } catch { return { matched: false }; }
}

export async function scanNotesForAccount({
  aspBaseUrl, rpcUrl, chainId, entrypoint, poolVault, ownerAddress, fromBlock = 0, snapshotBlock = 0, toBlock = null,
  knownCommitments = [], volatileKeys, opId, brokerHttp,
}) {
  if (!volatileKeys?.viewingPrivateKey || !volatileKeys?.privateNullifyingKey) {
    throw new Error("Worker session locked; derive/unlock keys before scanning notes");
  }
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const endBlock = toBlock != null ? BigInt(toBlock) : BigInt(await rpc.getBlockNumber());
  const startBlock = BigInt(fromBlock);
  if (endBlock < startBlock) return { discoveredNotes: [], scannedToBlock: endBlock.toString(), scanComplete: true };
  const candidates = [];
  let aspOk = false, highestAspBlock = startBlock > 0n ? startBlock - 1n : 0n;
  if (aspBaseUrl && entrypoint) {
    try {
      const qs = new URLSearchParams({ entrypoint, since: startBlock.toString(), until: endBlock.toString() });
      const raw = await aspHttp.get(`${aspBaseUrl.replace(/\/$/, "")}/${chainId}/public/note-events?${qs}`);
      const rows = Array.isArray(raw) ? raw : (Array.isArray(raw?.events) ? raw.events : []);
      for (const ev of rows) {
        if (ev?.ephemeralPubKey && ev?.encryptedPayload && ev.encryptedPayload !== "0x") {
          candidates.push({ ephemeralPubKey: ev.ephemeralPubKey, encryptedPayload: ev.encryptedPayload, txHash: ev.txHash ?? null });
          if (ev.blockNumber != null) { const bn = BigInt(ev.blockNumber); if (bn > highestAspBlock) highestAspBlock = bn; }
        }
      }
      aspOk = true;
    } catch { /* ASP note-events optional; fall back to bounded on-chain Note logs */ }
  }
  const tailStart = aspOk ? (highestAspBlock + 1n > startBlock ? highestAspBlock + 1n : startBlock) : (BigInt(snapshotBlock) + 1n > startBlock ? BigInt(snapshotBlock) + 1n : startBlock);
  let scanComplete = aspOk;
  if (tailStart <= endBlock && endBlock - tailStart <= 50_000n) {
    const logs = await fetchTypedLogsRange(rpc, poolVault, [NOTE_EVENT_TOPIC], tailStart, endBlock);
    for (const log of logs) {
      try {
        const rawHex = String(decodeEventLog({ abi: POOL_VAULT_NOTE_ABI, data: log.data, topics: log.topics }).args._data ?? "");
        if (rawHex.startsWith("0x") && rawHex.length > 66) {
          candidates.push({ ephemeralPubKey: `0x${rawHex.slice(2, 66)}`, encryptedPayload: `0x${rawHex.slice(66)}`, txHash: log.transactionHash ?? null });
        }
      } catch { /* skip malformed log */ }
    }
    if (!aspOk && tailStart === startBlock) scanComplete = true;
  }
  const cryptoService = new CryptoService(), hashService = await getPoseidonService();
  const ncs = new NoteComputationService({ hashService, cryptoService });
  const known = new Set(knownCommitments.map(String)), discoveredNotes = [];
  for (const ev of candidates) {
    try {
      const dec = ncs.decodeNotePayload(cryptoService.decrypt(ev.encryptedPayload, cryptoService.ecdh(volatileKeys.viewingPrivateKey, ev.ephemeralPubKey)));
      const noteAddressHash = ncs.computeNoteAddressHash(ownerAddress, dec.noteSecret);
      const commitmentHex = ncs.computeFullCommitment({ noteAddressHash, tokenId: dec.tokenId, value: dec.value, label: dec.label });
      const commitment = BigInt(commitmentHex).toString();
      if (known.has(commitment)) continue;
      const createdAt = BigInt(await rpc.readContract({ address: poolVault, abi: POOL_VAULT_COMMITMENTS_ABI, functionName: "commitments", args: [BigInt(commitment)] }));
      if (createdAt < MIN_PLAUSIBLE_NOTE_TIMESTAMP) continue;
      const nullifier = BigInt(ncs.computeNullifier(volatileKeys.privateNullifyingKey, commitmentHex)).toString();
      const spentAt = BigInt(await rpc.readContract({ address: poolVault, abi: POOL_VAULT_SPENT_ABI, functionName: "spentNullifiers", args: [BigInt(nullifier)] }));
      known.add(commitment);
      discoveredNotes.push({
        commitment, nullifier, label: BigInt(dec.label).toString(), labelHash: bigintToHex(BigInt(ncs.computeLabelHash(dec.label))),
        noteSecret: dec.noteSecret, tokenId: dec.tokenId, value: BigInt(dec.value).toString(),
        createdAtTimestamp: createdAt.toString(), spent: spentAt > 0n, txHash: ev.txHash,
      });
    } catch { /* trial-decrypt miss */ }
  }
  return { discoveredNotes, scannedToBlock: scanComplete ? endBlock.toString() : null, scanComplete };
}

export async function quoteYieldDeposit({ rpcUrl, shareTokenAddress, ppRouterAddress, underlyingBudgetRaw, opId, brokerHttp }) {
  const budget = BigInt(underlyingBudgetRaw);
  if (budget <= 0n) throw new Error("underlyingBudgetRaw must be greater than zero");
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const spendNow = budget - (budget * 10n + 9_999n) / 10_000n;
  const principal = spendNow - 2n;
  if (principal <= 0n) throw new Error(`Yield deposit budget ${budget} is too small to cover router supply buffer and rate headroom`);
  const [capacityRaw, exchangeRateRaw] = await Promise.all([
    rpc.readContract({ address: shareTokenAddress, abi: PP_YIELD_TOKEN_VIEW_ABI, functionName: "previewDeposit", args: [principal] }),
    rpc.readContract({ address: shareTokenAddress, abi: PP_YIELD_TOKEN_VIEW_ABI, functionName: "exchangeRate" }),
  ]);
  const capacity = BigInt(capacityRaw);
  if (capacity <= 0n) throw new Error("Yield deposit budget buys zero shares at current exchange rate");
  const probeValue = capacity > 10_000n ? capacity : 10_000n;
  const probe = await rpc.readContract({ address: ppRouterAddress, abi: PP_ROUTER_QUOTE_ABI, functionName: "quote", args: [probeValue] });
  const feeBps = BigInt(probe[1]) > probeValue ? ((BigInt(probe[1]) - probeValue) * 10_000n + probeValue - 1n) / probeValue : 0n;
  let shares = feeBps === 0n ? capacity : (10_000n * (capacity + 1n) - 1n) / (10_000n + feeBps);
  if (shares <= 0n) throw new Error("Yield deposit budget buys zero shares after fees");
  let underlyingNeeded = BigInt((shares === probeValue ? probe : await rpc.readContract({ address: ppRouterAddress, abi: PP_ROUTER_QUOTE_ABI, functionName: "quote", args: [shares] }))[0]);
  if (underlyingNeeded > spendNow) {
    shares = (shares * spendNow) / underlyingNeeded;
    if (shares <= 0n) throw new Error("Yield deposit budget cannot satisfy router quote");
    underlyingNeeded = BigInt((await rpc.readContract({ address: ppRouterAddress, abi: PP_ROUTER_QUOTE_ABI, functionName: "quote", args: [shares] }))[0]);
  }
  if (underlyingNeeded > budget) throw new Error(`Router quote underlyingNeeded ${underlyingNeeded} exceeds budget ${budget}`);
  return { sharesRaw: shares.toString(), underlyingNeededRaw: underlyingNeeded.toString(), maxUnderlyingInRaw: budget.toString(), exchangeRate: BigInt(exchangeRateRaw).toString() };
}

export async function quoteYieldWithdraw({ rpcUrl, shareTokenAddress, ppRouterAddress, shareAmountRaw, slippageBps = 100, opId, brokerHttp }) {
  const [shares, bps] = [BigInt(shareAmountRaw), BigInt(slippageBps)];
  if (shares <= 0n) throw new Error("shareAmountRaw must be greater than zero");
  if (bps < 0n || bps >= 10_000n) throw new Error(`Invalid slippageBps: ${slippageBps}`);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const [quotedUnderlyingRaw, exchangeRateRaw] = await Promise.all([
    rpc.readContract({ address: ppRouterAddress, abi: PP_ROUTER_QUOTE_ABI, functionName: "quoteWithdraw", args: [shares] }),
    rpc.readContract({ address: shareTokenAddress, abi: PP_YIELD_TOKEN_VIEW_ABI, functionName: "exchangeRate" }),
  ]);
  const quotedUnderlying = BigInt(quotedUnderlyingRaw);
  return { shareAmountRaw: shares.toString(), quotedUnderlyingOutRaw: quotedUnderlying.toString(), minUnderlyingOutRaw: ((quotedUnderlying * (10_000n - bps)) / 10_000n).toString(), exchangeRate: BigInt(exchangeRateRaw).toString() };
}

export async function verifyRelayerDetails({
  relayerBaseUrl,
  chainId,
  expectedEntrypoint,
  expectedPoolVault,
  expectedRelay,
  expectedRelayerAddress,
  opId,
  brokerHttp,
}) {
  const relayerHttp = new BrokerHttpClient(brokerHttp, "pp_relayer", opId);
  const details = await relayerHttp.get(`${relayerBaseUrl.replace(/\/$/, "")}/v1/details`);
  const entry = (Array.isArray(details?.chains) ? details.chains : []).find(
    (c) => Number(c.id) === Number(chainId),
  );
  if (!entry) throw new Error(`Relayer /v1/details missing chainId ${chainId}`);

  const eq = (a, b) => String(a ?? "").toLowerCase() === String(b ?? "").toLowerCase();
  const entrypointMatch = eq(entry.contracts?.entrypoint, expectedEntrypoint);
  const poolVaultMatch = eq(entry.contracts?.poolVault, expectedPoolVault);
  const relayMatch = eq(entry.contracts?.relay, expectedRelay);
  const relayerAddrMatch = eq(entry.relayerAddress, expectedRelayerAddress);
  return {
    chainId: Number(entry.id),
    name: entry.name ?? null,
    relayAddress: entry.contracts?.relay ?? null,
    relayerAddress: entry.relayerAddress ?? null,
    swapsSupported: Boolean(entry.swapsSupported),
    assetCount: Array.isArray(entry.assets) ? entry.assets.length : 0,
    processorValid: entrypointMatch && poolVaultMatch && relayMatch && relayerAddrMatch,
    mismatches: {
      entrypoint: !entrypointMatch,
      poolVault: !poolVaultMatch,
      relay: !relayMatch,
      relayerAddress: !relayerAddrMatch,
    },
  };
}

export async function checkNullifiersSpent({ rpcUrl, poolVault, nullifiers, opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const results = {};
  let anySpent = false;
  let allSpent = nullifiers.length > 0;
  for (const nf of nullifiers) {
    const spentAt = BigInt(
      await rpc.readContract({
        address: poolVault,
        abi: POOL_VAULT_SPENT_ABI,
        functionName: "spentNullifiers",
        args: [BigInt(nf)],
      }),
    );
    const spent = spentAt > 0n;
    results[String(nf)] = spent;
    if (spent) anySpent = true;
    else allSpent = false;
  }
  return { results, anySpent, allSpent };
}

export async function computeNoteCommitmentAndNullifier({
  volatileKeys,
  tokenId,
  valueRaw,
  label,
  saltHex,
}) {
  if (!volatileKeys?.privateNullifyingKey) {
    throw new Error("Privacy Pools worker session is locked; derive/unlock keys first");
  }
  const hashService = await getPoseidonService();
  const commitment = hashService.hash([tokenId, valueRaw, label, saltHex].map((v) => bigintToHex(BigInt(v))));
  const nullifier = hashService.hash([bigintToHex(BigInt(volatileKeys.privateNullifyingKey)), commitment]);
  return { commitment: BigInt(commitment).toString(), nullifier: BigInt(nullifier).toString() };
}

export async function proveAndEncodeDeposit({
  circuitFiles, witness, volatileKeys = null, ownerAddress = null, noteSecretHex = null, depositSecretHex = null,
  aspPublicKey = null, noteData = { hint: ZERO_BYTES32, data: "0x" }, aspCiphertext = "0x", routerMode = null,
  maxUnderlyingIn = null, verifyOnChain = null, brokerHttp = null,
}) {
  let resolvedWitness = witness, resolvedNoteData = noteData, resolvedAspCiphertext = aspCiphertext, derivedMeta = null;
  if (ownerAddress && noteSecretHex && depositSecretHex) {
    if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.viewingPublicKey) {
      throw new Error("Privacy Pools worker session is locked; derive/unlock keys before deposit proving");
    }
    const hashService = await getPoseidonService(), cryptoService = new CryptoService();
    const ncs = new NoteComputationService({ hashService, cryptoService });
    const noteAddressHash = ncs.computeNoteAddressHash(ownerAddress, noteSecretHex);
    const { tokenId, value } = witness;
    const precommitment = ncs.computePrecommitment(noteAddressHash, tokenId, value);
    const label = ncs.computeLabel(precommitment, depositSecretHex);
    const commitment = ncs.computeFullCommitment({ noteAddressHash, tokenId, value, label });
    const nullifier = ncs.computeNullifier(volatileKeys.privateNullifyingKey, commitment);
    resolvedNoteData = ncs.generateNoteData({ noteSecret: noteSecretHex, value, tokenId, label }, volatileKeys.viewingPublicKey);
    const context = new EvmContextHashService().computeDepositContext(resolvedNoteData);
    resolvedWitness = { noteAddressHash, tokenId, value, context, depositSecret: depositSecretHex };
    if (aspPublicKey) {
      const eph = cryptoService.generateEphemeralKeyPair();
      const enc = cryptoService.encrypt(new TextEncoder().encode(JSON.stringify({ noteAddressHash, tokenId, value, depositSecret: depositSecretHex, metadata: "0x0" })), cryptoService.ecdh(eph.privateKey, aspPublicKey));
      resolvedAspCiphertext = `0x${eph.publicKey.slice(2)}${enc.slice(2)}`;
    }
    const labelHash = ncs.computeLabelHash(label);
    derivedMeta = { noteAddressHash, label: BigInt(label).toString(), labelHash: bigintToHex(BigInt(labelHash)), commitment: BigInt(commitment).toString(), nullifier: nullifier ? BigInt(nullifier).toString() : null };
  } else if (witness.context === "auto" || !witness.context) {
    resolvedWitness = { ...witness, context: new EvmContextHashService().computeDepositContext(resolvedNoteData) };
  }
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "deposit", circuitFiles, prove: (ps) => ps.proveDeposit(resolvedWitness), verify: (ps, pr) => ps.verifyDeposit(pr),
    label: "deposit", verifyOnChain, verifierAbi: DEPOSIT_VERIFIER_ABI, brokerHttp,
  });
  let calldata, functionName;
  if (routerMode === "erc20") {
    calldata = encodeFunctionData({ abi: PP_ROUTER_DEPOSIT_ABI, functionName: "depositExactShares", args: [formatted, resolvedNoteData, resolvedAspCiphertext, BigInt(maxUnderlyingIn)] });
    functionName = "depositExactShares";
  } else if (routerMode === "native") {
    calldata = encodeFunctionData({ abi: PP_ROUTER_DEPOSIT_NATIVE_ABI, functionName: "depositExactSharesNative", args: [formatted, resolvedNoteData, resolvedAspCiphertext] });
    functionName = "depositExactSharesNative";
  } else {
    calldata = encodeFunctionData({ abi: ENTRYPOINT_DEPOSIT_ABI, functionName: "deposit", args: [formatted, resolvedNoteData, resolvedAspCiphertext] });
    functionName = decodeFunctionData({ abi: ENTRYPOINT_DEPOSIT_ABI, data: calldata }).functionName;
  }
  return { localVerified, onChainVerified, proveMs, selector: calldata.slice(0, 10), functionName, calldata, pubSignals: formatted.pubSignals.map(String), ...(derivedMeta ?? {}) };
}

export async function proveAndEncodeRagequit({
  circuitFiles, volatileKeys, ownerAddress, tokenId, valueHex, labelHex, noteSecretHex, keystoreLeavesHex = null,
  requireSyncedTrees = false, createdAtBlockHex = "0xa7d000", txHashHex = `0x${"11".repeat(32)}`, verifyOnChain = null, brokerHttp = null,
}) {
  if (requireSyncedTrees && (!Array.isArray(keystoreLeavesHex) || keystoreLeavesHex.length === 0)) {
    throw new Error("Synced keystoreLeavesHex is required for live ragequit execution (refusing 1-leaf stub)");
  }
  const { witnessSvc, keystoreLeaf, makeNote } = await createWitnessContext(volatileKeys, ownerAddress, "ragequit");
  const note = makeNote({ tokenId, value: valueHex, label: labelHex, noteSecret: noteSecretHex, status: "ACTIVE", createdAtBlock: createdAtBlockHex, txHash: txHashHex });
  const rqWitness = await witnessSvc.buildRagequitWitness({
    note, ownerAddress, privateNullifyingKey: volatileKeys.privateNullifyingKey, privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId, label: labelHex, keystoreLeaves: Array.isArray(keystoreLeavesHex) && keystoreLeavesHex.length > 0 ? keystoreLeavesHex : [keystoreLeaf],
  });
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "ragequit", circuitFiles, prove: (ps) => ps.proveRagequit(rqWitness.witness), verify: (ps, pr) => ps.verifyRagequit(pr),
    label: "ragequit", verifyOnChain, verifierAbi: RAGEQUIT_VERIFIER_ABI, brokerHttp,
  });
  const calldata = encodeFunctionData({ abi: POOL_VAULT_RAGEQUIT_ABI, functionName: "ragequit", args: [formatted] });
  const decoded = decodeFunctionData({ abi: POOL_VAULT_RAGEQUIT_ABI, data: calldata });
  return { localVerified, onChainVerified, proveMs, selector: calldata.slice(0, 10), functionName: decoded.functionName, calldata, nullifierHash: String(rqWitness.nullifierHash), commitment: String(rqWitness.commitment), pubSignals: formatted.pubSignals.map(String) };
}

export function restructureTransactPubSignals(proofResult, nInputs, mOutputs) {
  const { publicSignals } = proofResult ?? {}, expectedLen = nInputs + mOutputs + 6;
  if (!Array.isArray(publicSignals) || publicSignals.length !== expectedLen) {
    throw new Error(`Expected ${expectedLen} transact publicSignals for ${nInputs}x${mOutputs}, got ${publicSignals?.length ?? 0}`);
  }
  const b = nInputs + mOutputs;
  return [
    publicSignals.slice(0, nInputs).map(BigInt), publicSignals.slice(nInputs, b).map(BigInt),
    [BigInt(publicSignals[b])], [BigInt(publicSignals[b + 1])], [BigInt(publicSignals[b + 2])],
    [BigInt(publicSignals[b + 3])], [BigInt(publicSignals[b + 4])], [BigInt(publicSignals[b + 5])],
  ];
}

export function resolveCanonicalTransactParams({
  processorAddress,
  transactParamsDataHex = "0x",
  signedFeeCommitment = null,
  tokenId,
  payoutRecipient = null,
  feeRecipient = null,
  feeAmount = null,
  extraGas = false,
  isWithdraw = false,
  nowMs = null,
}) {
  if (!processorAddress || typeof processorAddress !== "string") {
    throw new Error("processorAddress is required for canonical transactParams");
  }
  const codec = new EvmPayoutRoutingCodec();
  if (signedFeeCommitment) {
    const expMs = Number(signedFeeCommitment.expiration);
    if (!Number.isFinite(expMs)) throw new Error("Relayer feeCommitment missing valid expiration");
    if (nowMs !== null && nowMs !== undefined) {
      if (expMs <= Number(nowMs)) throw new Error(`Fee commitment expired at ${expMs}, current time ${nowMs}`);
    } else {
      assertFeeCommitmentLive(expMs);
    }
    const quotedAsset = signedFeeCommitment.asset;
    if (!quotedAsset || String(quotedAsset).toLowerCase() !== String(tokenId).toLowerCase()) {
      throw new Error(`feeCommitment.asset ${quotedAsset} does not match transact tokenId ${tokenId}`);
    }
    if (feeAmount !== null && feeAmount !== undefined && BigInt(signedFeeCommitment.feeAmount) !== BigInt(feeAmount)) {
      throw new Error(`feeCommitment.feeAmount ${signedFeeCommitment.feeAmount} does not match expected feeAmount ${feeAmount}`);
    }
    const data = signedFeeCommitment.data;
    if (typeof data !== "string" || !data.startsWith("0x") || data.length < 4) {
      throw new Error("Relayer feeCommitment missing canonical encoded transactParams.data");
    }
    if (isWithdraw) {
      if (!payoutRecipient) throw new Error("payoutRecipient is required to verify relayed withdrawal routing");
      const decoded = codec.decode(data);
      assertDecodedPayoutRoutingMatchesQuote(
        decoded,
        payoutRecipient,
        BigInt(feeAmount ?? signedFeeCommitment.feeAmount),
        { requested: Boolean(extraGas) },
      );
    }
    return { processor: processorAddress, data };
  }
  if (isWithdraw && transactParamsDataHex === "0x" && payoutRecipient && feeRecipient) {
    const data = codec.encode({
      recipient: payoutRecipient,
      feeRecipient,
      feeAmount: BigInt(feeAmount ?? 0),
      nativeGas: 0n,
    });
    return { processor: processorAddress, data };
  }
  return { processor: processorAddress, data: transactParamsDataHex };
}

export async function proveAndEncodeTransact1x1({
  circuitFiles,
  volatileKeys,
  ownerAddress,
  tokenId,
  inputValueHex,
  changeValueHex,
  amountOutHex,
  labelHex,
  inputNoteSecretHex,
  changeNoteSecretHex,
  contextHex = "auto",
  processorAddress,
  transactParamsDataHex = "0x",
  signedFeeCommitment = null,
  payoutRecipientAddress = null,
  feeAmount = null,
  extraGas = false,
  isWithdraw = null,
  minUnderlyingOut = null,
  aspLeavesHex = null,
  stateLeavesHex = null,
  keystoreLeavesHex = null,
  requireSyncedTrees = false,
  recipientAddress = null,
  recipientNoteSecretHex = null,
  recipientValueHex = null,
  recipientViewingPublicKey = null,
  recipientNotes = null,
  createdAtTimestampHex = null,
  createdAtBlockHex = "0xa7d000",
  txHashHex = `0x${"11".repeat(32)}`,
}) {
  const effectiveTimestampHex = createdAtTimestampHex ?? createdAtBlockHex;
  if (requireSyncedTrees) {
    if (!Array.isArray(stateLeavesHex) || stateLeavesHex.length === 0) {
      throw new Error("Synced stateLeavesHex is required for live transact execution (refusing 1-leaf stub)");
    }
    if (!Array.isArray(keystoreLeavesHex) || keystoreLeavesHex.length === 0) {
      throw new Error("Synced keystoreLeavesHex is required for live transact execution (refusing 1-leaf stub)");
    }
    if (!Array.isArray(aspLeavesHex) || aspLeavesHex.length === 0) {
      throw new Error("Synced aspLeavesHex is required for live transact execution (refusing 1-leaf stub)");
    }
    if (!effectiveTimestampHex || BigInt(effectiveTimestampHex) < MIN_PLAUSIBLE_NOTE_TIMESTAMP) {
      throw new Error("On-chain commitment timestamp in seconds (>= 1e9) is required for live transact proofs (refusing block number or zero)");
    }
  }
  const { hashService, ncs, witnessSvc, keystoreLeaf, makeNote } = await createWitnessContext(
    volatileKeys,
    ownerAddress,
    "transact",
  );
  const inputNote = makeNote({
    tokenId,
    value: inputValueHex,
    label: labelHex,
    noteSecret: inputNoteSecretHex,
    status: "ACTIVE",
    createdAtBlock: effectiveTimestampHex,
    txHash: txHashHex,
  });
  const changeNote = makeNote({
    tokenId,
    value: changeValueHex,
    label: labelHex,
    noteSecret: changeNoteSecretHex,
    status: "PENDING",
  });
  let resolvedRecipientNotes = [];
  if (Array.isArray(recipientNotes) && recipientNotes.length > 0) {
    resolvedRecipientNotes = recipientNotes.map((r) =>
      r.commitment
        ? r
        : makeNote({
            tokenId: r.tokenId ?? tokenId,
            value: r.valueHex ?? r.value,
            label: r.labelHex ?? r.label ?? labelHex,
            noteSecret: r.noteSecretHex ?? r.noteSecret,
            status: "PENDING",
            owner: r.recipientAddress ?? r.ownerAddress,
            isOwned: false,
          }),
    );
  } else if (recipientAddress) {
    if (!recipientNoteSecretHex || !recipientValueHex) {
      throw new Error("recipientNoteSecretHex and recipientValueHex are required for private transfer");
    }
    resolvedRecipientNotes = [
      makeNote({
        tokenId,
        value: recipientValueHex,
        label: labelHex,
        noteSecret: recipientNoteSecretHex,
        status: "PENDING",
        owner: recipientAddress,
        isOwned: false,
      }),
    ];
  }
  const hasChange = BigInt(changeValueHex) > 0n || resolvedRecipientNotes.length === 0;
  const resolvedChangeNotes = hasChange ? [changeNote] : [];
  const outputCount = resolvedChangeNotes.length + resolvedRecipientNotes.length;
  if (outputCount !== 1 && outputCount !== 2) {
    throw new Error(`Unsupported transact output count ${outputCount} (supported: 1 or 2)`);
  }
  const circuitName = `transact_1x${outputCount}`;
  const stateLeaf = hashService.hash([COMMITMENT_LEAF_TAG, inputNote.commitment, effectiveTimestampHex]);
  const aspLeaf = ncs.computeLabelHash(labelHex);

  const encryptNote = (noteSecret, value, viewingPubKey, roleLabel) => {
    if (!viewingPubKey || typeof viewingPubKey !== "string" || !/^0x[0-9a-fA-F]{64}$/.test(viewingPubKey) || BigInt(viewingPubKey) === 0n) {
      throw new Error(`${roleLabel} viewing public key is missing or unregistered; refusing to encrypt noteData`);
    }
    return ncs.generateNoteData({ noteSecret, value, tokenId, label: labelHex }, viewingPubKey);
  };
  const noteData = [
    ...resolvedChangeNotes.map(() =>
      encryptNote(changeNoteSecretHex, changeValueHex, volatileKeys?.viewingPublicKey, "Sender"),
    ),
    ...resolvedRecipientNotes.map((rn, idx) =>
      encryptNote(
        rn.noteSecret ?? recipientNoteSecretHex,
        rn.value ?? recipientValueHex,
        recipientNotes?.[idx]?.viewingPublicKey ?? recipientViewingPublicKey,
        "Recipient",
      ),
    ),
  ];

  const withdrawFlag = isWithdraw ?? (resolvedRecipientNotes.length === 0 && BigInt(amountOutHex) > 0n);
  if (requireSyncedTrees && !signedFeeCommitment && transactParamsDataHex === "0x") {
    throw new Error("Canonical signedFeeCommitment or encoded transactParams.data is required for live transact execution");
  }
  const transactParams = resolveCanonicalTransactParams({
    processorAddress,
    transactParamsDataHex,
    signedFeeCommitment,
    tokenId,
    payoutRecipient: payoutRecipientAddress ?? recipientAddress,
    feeAmount,
    extraGas,
    isWithdraw: withdrawFlag,
  });
  const canonicalContext = new EvmContextHashService().computeTransactContext(transactParams, noteData);
  const callerContextExplicit = Boolean(contextHex && contextHex !== "auto");
  if (requireSyncedTrees && callerContextExplicit && BigInt(contextHex) !== BigInt(canonicalContext)) {
    throw new Error("Refused non-canonical transact contextHex; context must equal EvmContextHashService.computeTransactContext(transactParams, noteData)");
  }
  const resolvedContext = requireSyncedTrees || !callerContextExplicit ? canonicalContext : contextHex;
  const resolvedTokenIdOut = BigInt(amountOutHex) === 0n ? EMPTY_ADDRESS : tokenId;

  const txWitness = await witnessSvc.buildTransactWitness({
    inputNotes: [inputNote],
    changeNotes: resolvedChangeNotes,
    recipientNotes: resolvedRecipientNotes,
    ownerAddress,
    privateNullifyingKey: volatileKeys.privateNullifyingKey,
    privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId,
    amountOut: amountOutHex,
    tokenIdOut: resolvedTokenIdOut,
    context: resolvedContext,
    stateLeaves: Array.isArray(stateLeavesHex) && stateLeavesHex.length > 0 ? stateLeavesHex : [stateLeaf],
    keystoreLeaves: Array.isArray(keystoreLeavesHex) && keystoreLeavesHex.length > 0 ? keystoreLeavesHex : [keystoreLeaf],
    aspLeaves: Array.isArray(aspLeavesHex) && aspLeavesHex.length > 0 ? aspLeavesHex : [aspLeaf],
  });
  const { proofResult: txProof, formatted, localVerified, proveMs } = await proveAndVerify({
    circuitName,
    circuitFiles,
    prove: (ps) => ps.proveTransact(txWitness, 1, outputCount),
    verify: (ps, pr) => ps.verifyTransact(pr, 1, outputCount),
    label: circuitName,
  });

  const pubSignals2d = restructureTransactPubSignals(txProof, 1, outputCount);
  const vaultProofTuple = { pA: formatted.pA, pB: formatted.pB, pC: formatted.pC, pubSignals: pubSignals2d };
  const transactCalldata = encodeFunctionData({
    abi: POOL_VAULT_TRANSACT_ABI,
    functionName: "transact",
    args: [vaultProofTuple, transactParams, noteData],
  });

  const hasMinOut = minUnderlyingOut !== null && minUnderlyingOut !== undefined;
  const ppRouterWithdrawCalldata = hasMinOut
    ? encodeFunctionData({
        abi: PP_ROUTER_WITHDRAW_ABI,
        functionName: "withdrawToUnderlying",
        args: [vaultProofTuple, transactParams, noteData, BigInt(minUnderlyingOut)],
      })
    : null;
  const relayPayload = {
    proof: { ...txProof.proof, publicSignals: txProof.publicSignals },
    noteData,
    signedFeeCommitment,
    inputNullifierNumber: 1,
    outputCommitmentNumber: outputCount,
    ...(hasMinOut ? { processorAddress, minUnderlyingOut: bigintToHex(BigInt(minUnderlyingOut)) } : {}),
  };
  const changeCommitment = hasChange ? BigInt(changeNote.commitment).toString() : null;
  const changeNullifier = hasChange
    ? BigInt(ncs.computeNullifier(volatileKeys.privateNullifyingKey, changeNote.commitment)).toString()
    : null;
  const changeLabel = hasChange ? BigInt(labelHex).toString() : null;
  return {
    localVerified,
    proveMs,
    circuitName,
    canonicalContext,
    transactParams,
    pubSignalsCount: txProof.publicSignals.length,
    pubSignals2d: pubSignals2d.map((row) => row.map(String)),
    transactSelector: transactCalldata.slice(0, 10),
    transactCalldata,
    ppRouterWithdrawSelector: ppRouterWithdrawCalldata ? ppRouterWithdrawCalldata.slice(0, 10) : null,
    ppRouterWithdrawCalldata,
    relayPayload,
    noteData,
    changeCommitment,
    changeNullifier,
    changeLabel,
    recipientCommitments: resolvedRecipientNotes.map((n) => BigInt(n.commitment).toString()),
  };
}

export const proveAndEncodeTransact = proveAndEncodeTransact1x1;

const AMOUNT_BOUND_128 = 1n << 128n;

export async function validateAndBuild1x2CompatibilityWitness(p) {
  const {
    volatileKeys, ownerAddress, tokenId = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE",
    inputValueHex, output0ValueHex, output1ValueHex, amountOutHex = "0x0", inputLabelHex,
    output0LabelHex = inputLabelHex, output1LabelHex = inputLabelHex,
    inputNoteSecretHex, output0NoteSecretHex, output1NoteSecretHex,
    recipientAddress, recipientViewingPublicKey, processorAddress, signedFeeCommitment = null,
    transactParamsDataHex = "0x", payoutRecipientAddress = null, feeAmount = "0", extraGas = false,
    isWithdraw = null, createdAtTimestampHex = "0x67570000",
    extraStateLeavesHex = [], extraKeystoreLeavesHex = [], extraAspLeavesHex = [],
    overrideStateLeavesHex = null, overrideKeystoreLeavesHex = null, overrideAspLeavesHex = null,
    expectedOutputCommitments = null, overrideContextHex = null,
  } = p;
  const [inVal, out0, out1, amtOut] = [inputValueHex, output0ValueHex, output1ValueHex, amountOutHex].map(BigInt);
  const [inLbl, out0Lbl, out1Lbl] = [inputLabelHex, output0LabelHex, output1LabelHex].map(BigInt);
  for (const [name, val] of [["inputValue", inVal], ["output0Value", out0], ["output1Value", out1], ["amountOut", amtOut]]) {
    if (val < 0n || val >= AMOUNT_BOUND_128) throw new Error(`amount_bound_violation: ${name} out of [0, 2^128)`);
  }
  if (inVal !== out0 + out1 + amtOut) throw new Error(`value_conservation_violation: input ${inVal} != out0(${out0}) + out1(${out1}) + amountOut(${amtOut})`);
  if (out0Lbl !== inLbl || out1Lbl !== inLbl) throw new Error("label_inheritance_violation: AW-L-01 requires both output labels (even if zero-value) to equal input label");

  const { hashService, ncs, witnessSvc, keystoreLeaf, makeNote } = await createWitnessContext(volatileKeys, ownerAddress, "transact_1x2_compat");
  const inputNote = makeNote({ tokenId, value: bigintToHex(inVal), label: bigintToHex(inLbl), noteSecret: inputNoteSecretHex, status: "ACTIVE", createdAtBlock: createdAtTimestampHex, txHash: `0x${"11".repeat(32)}` });
  const changeNote = makeNote({ tokenId, value: bigintToHex(out0), label: bigintToHex(out0Lbl), noteSecret: output0NoteSecretHex, status: "PENDING" });
  const recipientNote = makeNote({ tokenId, value: bigintToHex(out1), label: bigintToHex(out1Lbl), noteSecret: output1NoteSecretHex, status: "PENDING", owner: recipientAddress, isOwned: false });

  if (Array.isArray(expectedOutputCommitments)) {
    const actual = [BigInt(changeNote.commitment).toString(), BigInt(recipientNote.commitment).toString()];
    if (expectedOutputCommitments.length !== 2 || BigInt(expectedOutputCommitments[0]).toString() !== actual[0] || BigInt(expectedOutputCommitments[1]).toString() !== actual[1]) {
      throw new Error("output_commitment_mismatch: supplied output commitments do not match NoteCommitment");
    }
  }
  const stateLeaf = hashService.hash([COMMITMENT_LEAF_TAG, inputNote.commitment, createdAtTimestampHex]);
  const aspLeaf = ncs.computeLabelHash(bigintToHex(inLbl));
  const nullifier = ncs.computeNullifier(volatileKeys.privateNullifyingKey, inputNote.commitment);
  const stateLeaves = overrideStateLeavesHex ?? [stateLeaf, ...extraStateLeavesHex];
  const keystoreLeaves = overrideKeystoreLeavesHex ?? [keystoreLeaf, ...extraKeystoreLeavesHex];
  const aspLeaves = overrideAspLeavesHex ?? [aspLeaf, ...extraAspLeavesHex];
  const has = (arr, leaf) => arr.some((l) => BigInt(l).toString() === BigInt(leaf).toString());
  if (!has(keystoreLeaves, keystoreLeaf)) throw new Error("keystore_membership_violation: derived keystore leaf absent from keystore tree");
  if (!has(stateLeaves, stateLeaf)) throw new Error("state_membership_violation: input state leaf absent from state tree");
  if (!has(aspLeaves, aspLeaf)) throw new Error("asp_membership_violation: input label hash absent from ASP association set");

  const noteData = [
    ncs.generateNoteData({ noteSecret: output0NoteSecretHex, value: bigintToHex(out0), tokenId, label: bigintToHex(out0Lbl) }, volatileKeys.viewingPublicKey),
    ncs.generateNoteData({ noteSecret: output1NoteSecretHex, value: bigintToHex(out1), tokenId, label: bigintToHex(out1Lbl) }, recipientViewingPublicKey),
  ];
  const transactParams = resolveCanonicalTransactParams({
    processorAddress, transactParamsDataHex, signedFeeCommitment, tokenId,
    payoutRecipient: payoutRecipientAddress ?? recipientAddress, feeAmount: String(feeAmount), extraGas, isWithdraw: isWithdraw ?? amtOut > 0n,
  });
  const canonicalContext = new EvmContextHashService().computeTransactContext(transactParams, noteData);
  if (overrideContextHex && BigInt(overrideContextHex) !== BigInt(canonicalContext)) {
    throw new Error("context_binding_violation: supplied context does not match canonical EvmContextHashService");
  }
  const resolvedTokenIdOut = amtOut === 0n ? EMPTY_ADDRESS : tokenId;
  const merkle = new MerkleService({ hashService });
  const [stateRoot, keystoreRoot, aspRoot] = [stateLeaves, keystoreLeaves, aspLeaves].map((ls) => merkle.generateTree(ls).root);
  const witness = await witnessSvc.buildTransactWitness({
    inputNotes: [inputNote], changeNotes: [changeNote], recipientNotes: [recipientNote],
    ownerAddress, privateNullifyingKey: volatileKeys.privateNullifyingKey, privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId, amountOut: bigintToHex(amtOut), tokenIdOut: resolvedTokenIdOut, context: canonicalContext, stateLeaves, keystoreLeaves, aspLeaves,
  });
  return {
    tokenId, tokenIdOut: resolvedTokenIdOut,
    input: {
      value: inVal.toString(), label: inLbl.toString(), noteAddressHash: inputNote.noteAddressHash,
      commitment: BigInt(inputNote.commitment).toString(), commitmentHex: inputNote.commitment,
      nullifier: BigInt(nullifier).toString(), nullifierHex: nullifier,
      stateLeaf: BigInt(stateLeaf).toString(), stateLeafHex: stateLeaf, labelHash: BigInt(aspLeaf).toString(), labelHashHex: aspLeaf,
    },
    keystoreLeaf: BigInt(keystoreLeaf).toString(), keystoreLeafHex: keystoreLeaf,
    outputs: [
      { role: "change", value: out0.toString(), label: out0Lbl.toString(), commitment: BigInt(changeNote.commitment).toString(), commitmentHex: changeNote.commitment },
      { role: "recipient", value: out1.toString(), label: out1Lbl.toString(), commitment: BigInt(recipientNote.commitment).toString(), commitmentHex: recipientNote.commitment },
    ],
    amountOut: amtOut.toString(),
    roots: { stateRoot: BigInt(stateRoot).toString(), stateRootHex: stateRoot, keystoreRoot: BigInt(keystoreRoot).toString(), keystoreRootHex: keystoreRoot, aspRoot: BigInt(aspRoot).toString(), aspRootHex: aspRoot },
    canonicalContext: BigInt(canonicalContext).toString(), canonicalContextHex: canonicalContext, transactParams, noteData,
    witnessPublicInputs: {
      stateRoot: BigInt(witness.stateRoot).toString(), keystoreRoot: BigInt(witness.keystoreRoot).toString(),
      associationSetRoot: BigInt(witness.associationSetRoot).toString(), amountOut: BigInt(witness.amountOut).toString(),
      tokenIdOut: witness.tokenIdOut, context: BigInt(witness.context).toString(),
    },
    witness,
  };
}

export async function recoverRecipientNoteFromNoteData({ volatileKeys, recipientAddress, noteData, stateLeavesHex, aspLeavesHex, createdAtTimestampHex }) {
  if (!volatileKeys?.viewingPrivateKey || !volatileKeys?.privateNullifyingKey) throw new Error("Recipient worker session is locked; derive recipient keys first");
  const hashService = await getPoseidonService();
  const cryptoService = new CryptoService();
  const ncs = new NoteComputationService({ hashService, cryptoService });
  const { ephemeralPubKey, encryptedPayload } = decodeNoteData(noteData.data);
  const decoded = ncs.decodeNotePayload(cryptoService.decrypt(encryptedPayload, cryptoService.ecdh(volatileKeys.viewingPrivateKey, ephemeralPubKey)));
  const commitment = ncs.computeFullCommitment({ noteAddressHash: ncs.computeNoteAddressHash(recipientAddress, decoded.noteSecret), tokenId: decoded.tokenId, value: decoded.value, label: decoded.label });
  const nullifier = ncs.computeNullifier(volatileKeys.privateNullifyingKey, commitment);
  const stateLeaf = hashService.hash([COMMITMENT_LEAF_TAG, commitment, createdAtTimestampHex]);
  const labelHash = ncs.computeLabelHash(decoded.label);
  const has = (arr, leaf) => Array.isArray(arr) && arr.some((l) => BigInt(l).toString() === BigInt(leaf).toString());
  return {
    tokenId: decoded.tokenId, value: BigInt(decoded.value).toString(), label: BigInt(decoded.label).toString(),
    commitment: BigInt(commitment).toString(), commitmentHex: commitment, nullifier: BigInt(nullifier).toString(), nullifierHex: nullifier,
    stateLeafHex: stateLeaf, labelHashHex: labelHash, inStateTree: has(stateLeavesHex, stateLeaf), inAspTree: has(aspLeavesHex, labelHash),
  };
}

export async function fetchLiveRelayerQuote({
  relayerBaseUrl,
  chainId,
  kind,
  asset,
  amount = null,
  recipient = null,
  inputs = 1,
  outputs = 1,
  commit = true,
  extraGas = false,
  opId,
  brokerHttp,
}) {
  const relayerHttp = new BrokerHttpClient(brokerHttp, "pp_relayer", opId);
  const isWithdraw = kind === "relayed_withdraw" || kind === "receive" || kind === "withdrawal";
  const endpoint = `${relayerBaseUrl.replace(/\/$/, "")}/v1/quote/evm/${chainId}/${isWithdraw ? "receive" : "transfer"}`;
  const body = isWithdraw
    ? { asset, commit, recipient, extraGas, amount: String(amount), inputs, outputs }
    : { asset, commit, inputs, outputs };
  const quote = await relayerHttp.post(endpoint, body);
  if (!quote?.feeCommitment?.signedRelayerCommitment || !quote?.processor) {
    throw new Error("Relayer quote missing signedRelayerCommitment or processor");
  }
  const rawFee = quote.feeAmount ?? quote.feeCommitment.feeAmount;
  if (typeof rawFee !== "string" && typeof rawFee !== "number") {
    throw new Error("Relayer quote missing feeAmount");
  }
  const feeAmount = String(rawFee).trim();
  if (!STRICT_DECIMAL_RE.test(feeAmount)) {
    throw new Error(`Relayer quote returned non-decimal feeAmount: ${feeAmount}`);
  }
  if (quote.feeCommitment.feeAmount !== undefined && String(quote.feeCommitment.feeAmount).trim() !== feeAmount) {
    throw new Error("Relayer quote feeAmount disagrees with feeCommitment.feeAmount");
  }
  const expirationMs = Number(quote.feeCommitment.expiration);
  if (!Number.isSafeInteger(expirationMs) || expirationMs <= 0) {
    throw new Error("Relayer quote missing valid feeCommitment.expiration");
  }
  return {
    endpoint,
    processor: quote.processor,
    feeAmount,
    amountSent: quote.amountSent ?? quote.feeCommitment.amountSent ?? null,
    amountReceived: quote.amountReceived ?? quote.feeCommitment.amountReceived ?? null,
    expirationMs,
    feeCommitment: quote.feeCommitment,
  };
}

export async function inspectBasePPRouterReadOnly({
  rpcUrl,
  ppUsdcAddress,
  ppRouterAddress,
  opId,
  brokerHttp,
}) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const [symbol, decimals, exchangeRate, routerCode] = await Promise.all([
    ...["symbol", "decimals", "exchangeRate"].map((functionName) =>
      rpc.readContract({ address: ppUsdcAddress, abi: PP_YIELD_TOKEN_VIEW_ABI, functionName }),
    ),
    rpc.rpcCall("eth_getCode", [ppRouterAddress, "latest"]),
  ]);
  const withdrawSelector = toFunctionSelector(
    "withdrawToUnderlying((uint256[2],uint256[2][2],uint256[2],uint256[][]),(address,bytes),(bytes32,bytes)[],uint256)",
  );
  const depositSelector = toFunctionSelector(
    "depositExactShares((uint256[2],uint256[2][2],uint256[2],uint256[4]),(bytes32,bytes),bytes,uint256)",
  );
  const codeStr = String(routerCode);
  return {
    symbol: String(symbol),
    decimals: Number(decimals),
    exchangeRate: BigInt(exchangeRate).toString(),
    routerCodehash: keccak256(routerCode),
    withdrawToUnderlyingSelector: withdrawSelector,
    withdrawToUnderlyingPresent: codeStr.includes(withdrawSelector.slice(2)),
    depositExactSharesSelector: depositSelector,
    depositExactSharesPresent: codeStr.includes(depositSelector.slice(2)),
  };
}
