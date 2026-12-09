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
const POOL_VAULT_SPENT_ABI = fnAbi("spentNullifiers", [{ name: "", type: "uint256" }], [{ name: "", type: "bool" }]);
const POOL_VAULT_RAGEQUIT_ABI = fnAbi("ragequit", [proofTuple("_proof", "uint256[7]")], [], "nonpayable");
const POOL_VAULT_TRANSACT_ABI = fnAbi(
  "transact",
  [proofTuple("_proof", "uint256[][]"), TRANSACT_PARAMS_TUPLE("_transactParams"), NOTE_DATA_TUPLE("_noteData")],
  [],
  "nonpayable",
);
const PP_ROUTER_DEPOSIT_ABI = fnAbi(
  "depositExactShares",
  [proofTuple("proof", "uint256[4]"), { name: "noteData", type: "tuple", components: [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }] }, { name: "aspCiphertext", type: "bytes" }, { name: "maxUnderlyingIn", type: "uint256" }],
  [],
  "nonpayable",
);
const PP_ROUTER_DEPOSIT_NATIVE_ABI = fnAbi(
  "depositExactSharesNative",
  [proofTuple("proof", "uint256[4]"), { name: "noteData", type: "tuple", components: [{ name: "hint", type: "bytes32" }, { name: "data", type: "bytes" }] }, { name: "aspCiphertext", type: "bytes" }],
  [],
  "payable",
);
const PP_ROUTER_WITHDRAW_ABI = fnAbi(
  "withdrawToUnderlying",
  [
    proofTuple("proof", "uint256[][]"),
    TRANSACT_PARAMS_TUPLE("transactParams"),
    NOTE_DATA_TUPLE("noteData"),
    { name: "minUnderlyingOut", type: "uint256" },
  ],
  [{ name: "toRecipient", type: "uint256" }, { name: "fee", type: "uint256" }],
  "payable",
);
const PP_YIELD_TOKEN_VIEW_ABI = [
  ...fnAbi("symbol", [], [{ name: "", type: "string" }]),
  ...fnAbi("decimals", [], [{ name: "", type: "uint8" }]),
  ...fnAbi("exchangeRate", [], [{ name: "", type: "uint256" }]),
];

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

export async function proveDepositFromLocalCache({
  circuitFiles,
  witness,
  verifyOnChain = null,
  brokerHttp = null,
}) {
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "deposit",
    circuitFiles,
    prove: (ps) => ps.proveDeposit(witness),
    verify: (ps, pr) => ps.verifyDeposit(pr),
    label: "deposit proof",
    verifyOnChain,
    verifierAbi: DEPOSIT_VERIFIER_ABI,
    brokerHttp,
  });
  return {
    localVerified,
    onChainVerified,
    proveMs,
    pA: formatted.pA.map(String),
    pB: formatted.pB.map((row) => row.map(String)),
    pC: formatted.pC.map(String),
    pubSignals: formatted.pubSignals.map(String),
  };
}

export async function checkContractCodehash({ rpcUrl, address, expectedCodehash, opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const code = await rpc.rpcCall("eth_getCode", [address, "latest"]);
  if (!code || code === "0x") throw new Error(`No bytecode deployed at ${address}`);
  const actualCodehash = keccak256(code);
  return {
    address,
    actualCodehash,
    expectedCodehash,
    matches: actualCodehash.toLowerCase() === String(expectedCodehash).toLowerCase(),
  };
}

export async function syncBulkAspAndVerifyOnChain({
  aspBaseUrl,
  rpcUrl,
  chainId,
  entrypoint,
  aspRegistry,
  trackedLabels = [],
  includeLeaves = false,
  opId,
  brokerHttp,
}) {
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const base = aspBaseUrl.replace(/\/$/, "");
  const aspData = await aspHttp.get(
    `${base}/association-set/leaves?chainId=${chainId}&entrypoint=${entrypoint}`,
  );
  const leavesRaw = Array.isArray(aspData?.leaves) ? aspData.leaves : [];
  if (leavesRaw.length === 0) throw new Error("ASP returned empty association set leaves");

  const onChainRootBigInt = BigInt(
    await rpc.readContract({ address: aspRegistry, abi: ASP_REGISTRY_ABI, functionName: "latestASPRoot" }),
  );
  const merkle = new MerkleService({ hashService: await getPoseidonService() });
  const leavesHex = leavesRaw.map((l) => bigintToHex(BigInt(l)));
  const computedRootBigInt = BigInt(merkle.generateTree(leavesHex).root);
  const leafSet = new Set(leavesRaw.map((l) => BigInt(l).toString()));
  const approvedLabels = trackedLabels.map(String).filter((l) => {
    try { return leafSet.has(BigInt(l).toString()); } catch { return false; }
  });
  return {
    onChainRoot: onChainRootBigInt.toString(),
    computedRoot: computedRootBigInt.toString(),
    leafCount: leavesRaw.length,
    rootMatchesOnChain: computedRootBigInt === onChainRootBigInt,
    approvedLabels,
    ...(includeLeaves ? { leavesHex } : {}),
  };
}

export async function getLatestAspRoot({ rpcUrl, aspRegistry, opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const onChainRootBigInt = BigInt(
    await rpc.readContract({ address: aspRegistry, abi: ASP_REGISTRY_ABI, functionName: "latestASPRoot" }),
  );
  return { onChainRoot: onChainRootBigInt.toString() };
}

export async function syncMerkleTrees({
  aspBaseUrl,
  rpcUrl,
  chainId,
  poolVault,
  keystore,
  fromBlock = 0,
  toBlock = null,
  opId,
  brokerHttp,
}) {
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const base = aspBaseUrl.replace(/\/$/, "");
  const normalizeLeaves = (arr) =>
    (Array.isArray(arr) ? arr : []).map((l) => bigintToHex(BigInt(l)));

  const fetchLeavesWithLogFallback = async (apiPath, contractAddr) => {
    try {
      const data = await aspHttp.get(`${base}${apiPath}`);
      const leaves = normalizeLeaves(data?.leaves);
      if (leaves.length > 0) return leaves;
    } catch {
      // Fall back to on-chain log extraction when indexer path is unavailable.
    }
    const fromHex = `0x${BigInt(fromBlock).toString(16)}`;
    const toParam = toBlock !== null && toBlock !== undefined ? `0x${BigInt(toBlock).toString(16)}` : "latest";
    const logs = await rpc.rpcCall("eth_getLogs", [{ address: contractAddr, fromBlock: fromHex, toBlock: toParam }]);
    const extracted = [];
    for (const log of Array.isArray(logs) ? logs : []) {
      const dataHex = typeof log?.data === "string" && log.data.length >= 66 ? `0x${log.data.slice(2, 66)}` : null;
      const topicLeaf = Array.isArray(log?.topics) && log.topics.length >= 2 ? log.topics[1] : null;
      const candidate = dataHex ?? topicLeaf;
      if (candidate) {
        try { extracted.push(bigintToHex(BigInt(candidate))); } catch { /* skip non-leaf logs */ }
      }
    }
    return extracted;
  };

  const stateLeavesHex = await fetchLeavesWithLogFallback(
    `/state-tree/leaves?chainId=${chainId}&poolVault=${poolVault}`,
    poolVault,
  );
  const keystoreLeavesHex = await fetchLeavesWithLogFallback(
    `/keystore-tree/leaves?chainId=${chainId}&keystore=${keystore}`,
    keystore,
  );
  const merkle = new MerkleService({ hashService: await getPoseidonService() });
  const stateRoot = stateLeavesHex.length > 0 ? BigInt(merkle.generateTree(stateLeavesHex).root).toString() : null;
  const keystoreRoot = keystoreLeavesHex.length > 0 ? BigInt(merkle.generateTree(keystoreLeavesHex).root).toString() : null;
  const stateRootKnownOnChain = stateRoot !== null
    ? Boolean(await rpc.readContract({ address: poolVault, abi: IS_KNOWN_ROOT_ABI, functionName: "isKnownRoot", args: [BigInt(stateRoot)] }))
    : false;
  const keystoreRootKnownOnChain = keystoreRoot !== null
    ? Boolean(await rpc.readContract({ address: keystore, abi: IS_KNOWN_ROOT_ABI, functionName: "isKnownRoot", args: [BigInt(keystoreRoot)] }))
    : false;
  return {
    stateLeavesHex,
    keystoreLeavesHex,
    stateLeafCount: stateLeavesHex.length,
    keystoreLeafCount: keystoreLeavesHex.length,
    stateRoot,
    keystoreRoot,
    stateRootKnownOnChain,
    keystoreRootKnownOnChain,
  };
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
    const spent = Boolean(
      await rpc.readContract({
        address: poolVault,
        abi: POOL_VAULT_SPENT_ABI,
        functionName: "spentNullifiers",
        args: [BigInt(nf)],
      }),
    );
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
  circuitFiles,
  witness,
  volatileKeys = null,
  ownerAddress = null,
  noteSecretHex = null,
  depositSecretHex = null,
  aspPublicKey = null,
  noteData = { hint: ZERO_BYTES32, data: "0x" },
  aspCiphertext = "0x",
  routerMode = null,
  maxUnderlyingIn = null,
  verifyOnChain = null,
  brokerHttp = null,
}) {
  let resolvedWitness = witness;
  let resolvedNoteData = noteData;
  let resolvedAspCiphertext = aspCiphertext;
  let derivedMeta = null;

  if (ownerAddress && noteSecretHex && depositSecretHex) {
    if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.viewingPublicKey) {
      throw new Error("Privacy Pools worker session is locked; derive/unlock keys before deposit proving");
    }
    const hashService = await getPoseidonService();
    const cryptoService = new CryptoService();
    const ncs = new NoteComputationService({ hashService, cryptoService });
    const noteAddressHash = ncs.computeNoteAddressHash(ownerAddress, noteSecretHex);
    const tokenId = witness.tokenId;
    const value = witness.value;
    const precommitment = ncs.computePrecommitment(noteAddressHash, tokenId, value);
    const label = ncs.computeLabel(precommitment, depositSecretHex);
    const commitment = ncs.computeFullCommitment({ noteAddressHash, tokenId, value, label });
    const nullifier = ncs.computeNullifier(volatileKeys.privateNullifyingKey, commitment);
    resolvedNoteData = ncs.generateNoteData(
      { noteSecret: noteSecretHex, value, tokenId, label },
      volatileKeys.viewingPublicKey,
    );
    const context = new EvmContextHashService().computeDepositContext(resolvedNoteData);
    resolvedWitness = { noteAddressHash, tokenId, value, context, depositSecret: depositSecretHex };
    if (aspPublicKey) {
      const eph = cryptoService.generateEphemeralKeyPair();
      const shared = cryptoService.ecdh(eph.privateKey, aspPublicKey);
      const enc = cryptoService.encrypt(
        new TextEncoder().encode(
          JSON.stringify({ noteAddressHash, tokenId, value, depositSecret: depositSecretHex, metadata: "0x0" }),
        ),
        shared,
      );
      resolvedAspCiphertext = `0x${eph.publicKey.slice(2)}${enc.slice(2)}`;
    }
    derivedMeta = {
      noteAddressHash,
      label: BigInt(label).toString(),
      commitment: BigInt(commitment).toString(),
      nullifier: nullifier ? BigInt(nullifier).toString() : null,
    };
  } else if (witness.context === "auto" || !witness.context) {
    resolvedWitness = { ...witness, context: new EvmContextHashService().computeDepositContext(resolvedNoteData) };
  }
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "deposit",
    circuitFiles,
    prove: (ps) => ps.proveDeposit(resolvedWitness),
    verify: (ps, pr) => ps.verifyDeposit(pr),
    label: "deposit",
    verifyOnChain,
    verifierAbi: DEPOSIT_VERIFIER_ABI,
    brokerHttp,
  });
  let calldata;
  let functionName;
  if (routerMode === "erc20") {
    calldata = encodeFunctionData({
      abi: PP_ROUTER_DEPOSIT_ABI,
      functionName: "depositExactShares",
      args: [formatted, resolvedNoteData, resolvedAspCiphertext, BigInt(maxUnderlyingIn)],
    });
    functionName = "depositExactShares";
  } else if (routerMode === "native") {
    calldata = encodeFunctionData({
      abi: PP_ROUTER_DEPOSIT_NATIVE_ABI,
      functionName: "depositExactSharesNative",
      args: [formatted, resolvedNoteData, resolvedAspCiphertext],
    });
    functionName = "depositExactSharesNative";
  } else {
    calldata = encodeFunctionData({
      abi: ENTRYPOINT_DEPOSIT_ABI,
      functionName: "deposit",
      args: [formatted, resolvedNoteData, resolvedAspCiphertext],
    });
    functionName = decodeFunctionData({ abi: ENTRYPOINT_DEPOSIT_ABI, data: calldata }).functionName;
  }
  return {
    localVerified,
    onChainVerified,
    proveMs,
    selector: calldata.slice(0, 10),
    functionName,
    calldata,
    pubSignals: formatted.pubSignals.map(String),
    ...(derivedMeta ?? {}),
  };
}

export async function proveAndEncodeRagequit({
  circuitFiles,
  volatileKeys,
  ownerAddress,
  tokenId,
  valueHex,
  labelHex,
  noteSecretHex,
  keystoreLeavesHex = null,
  requireSyncedTrees = false,
  createdAtBlockHex = "0xa7d000",
  txHashHex = `0x${"11".repeat(32)}`,
  verifyOnChain = null,
  brokerHttp = null,
}) {
  if (requireSyncedTrees && (!Array.isArray(keystoreLeavesHex) || keystoreLeavesHex.length === 0)) {
    throw new Error("Synced keystoreLeavesHex is required for live ragequit execution (refusing 1-leaf stub)");
  }
  const { witnessSvc, keystoreLeaf, makeNote } = await createWitnessContext(volatileKeys, ownerAddress, "ragequit");
  const note = makeNote({
    tokenId,
    value: valueHex,
    label: labelHex,
    noteSecret: noteSecretHex,
    status: "ACTIVE",
    createdAtBlock: createdAtBlockHex,
    txHash: txHashHex,
  });
  const rqWitness = await witnessSvc.buildRagequitWitness({
    note,
    ownerAddress,
    privateNullifyingKey: volatileKeys.privateNullifyingKey,
    privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId,
    label: labelHex,
    keystoreLeaves: Array.isArray(keystoreLeavesHex) && keystoreLeavesHex.length > 0 ? keystoreLeavesHex : [keystoreLeaf],
  });
  const { formatted, localVerified, onChainVerified, proveMs } = await proveAndVerify({
    circuitName: "ragequit",
    circuitFiles,
    prove: (ps) => ps.proveRagequit(rqWitness.witness),
    verify: (ps, pr) => ps.verifyRagequit(pr),
    label: "ragequit",
    verifyOnChain,
    verifierAbi: RAGEQUIT_VERIFIER_ABI,
    brokerHttp,
  });
  const calldata = encodeFunctionData({ abi: POOL_VAULT_RAGEQUIT_ABI, functionName: "ragequit", args: [formatted] });
  const decoded = decodeFunctionData({ abi: POOL_VAULT_RAGEQUIT_ABI, data: calldata });
  return {
    localVerified,
    onChainVerified,
    proveMs,
    selector: calldata.slice(0, 10),
    functionName: decoded.functionName,
    calldata,
    nullifierHash: String(rqWitness.nullifierHash),
    commitment: String(rqWitness.commitment),
    pubSignals: formatted.pubSignals.map(String),
  };
}

export function restructureTransactPubSignals(proofResult, nInputs, mOutputs) {
  const { publicSignals } = proofResult ?? {};
  const expectedLen = nInputs + mOutputs + 6;
  if (!Array.isArray(publicSignals) || publicSignals.length !== expectedLen) {
    throw new Error(`Expected ${expectedLen} transact publicSignals for ${nInputs}x${mOutputs}, got ${publicSignals?.length ?? 0}`);
  }
  const nullifiers = publicSignals.slice(0, nInputs).map((s) => BigInt(s));
  const outputCommitments = publicSignals.slice(nInputs, nInputs + mOutputs).map((s) => BigInt(s));
  const base = nInputs + mOutputs;
  return [
    nullifiers,
    outputCommitments,
    [BigInt(publicSignals[base])],
    [BigInt(publicSignals[base + 1])],
    [BigInt(publicSignals[base + 2])],
    [BigInt(publicSignals[base + 3])],
    [BigInt(publicSignals[base + 4])],
    [BigInt(publicSignals[base + 5])],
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
  createdAtBlockHex = "0xa7d000",
  txHashHex = `0x${"11".repeat(32)}`,
}) {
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
    createdAtBlock: createdAtBlockHex,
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
  const stateLeaf = hashService.hash([COMMITMENT_LEAF_TAG, inputNote.commitment, createdAtBlockHex]);
  const aspLeaf = ncs.computeLabelHash(labelHex);

  const encryptNote = (noteSecret, value, viewingPubKey) => {
    const key = viewingPubKey ?? volatileKeys?.viewingPublicKey;
    if (!key) throw new Error("Viewing public key required to encrypt transact noteData");
    return ncs.generateNoteData({ noteSecret, value, tokenId, label: labelHex }, key);
  };
  const noteData = [
    ...resolvedChangeNotes.map(() =>
      encryptNote(changeNoteSecretHex, changeValueHex, volatileKeys?.viewingPublicKey),
    ),
    ...resolvedRecipientNotes.map((rn, idx) =>
      encryptNote(
        rn.noteSecret ?? recipientNoteSecretHex,
        rn.value ?? recipientValueHex,
        recipientNotes?.[idx]?.viewingPublicKey ?? recipientViewingPublicKey ?? volatileKeys?.viewingPublicKey,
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
  return {
    endpoint,
    processor: quote.processor,
    feeAmount: String(quote.feeAmount ?? quote.feeCommitment.feeAmount),
    expirationMs: Number(quote.feeCommitment.expiration),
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
