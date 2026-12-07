/**
 * Single replaceable Privacy Pools v2 SDK adapter for Cloak Shielded Wallet.
 *
 * All `@0xbow/privacy-pools-v2-sdk` imports live strictly in this module so
 * Cloak can swap to Kohaku v2 or a future native Rust backend without changing
 * host orchestration, `CSW2` recovery storage, or UI layers.
 *
 * Security invariants:
 * - Zero direct `fetch`, `http`, `https`, `net`, or `dns` calls for protocol
 *   traffic — every network request routes through the Rust host transport
 *   broker over IPC (`brokerHttp`).
 * - Zero persistent disk writes — host `CSW2` encrypted storage owns state.
 * - Derived spending keys stay strictly in volatile RAM and are never returned
 *   or logged in plaintext.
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
  ENTRYPOINT_DEPOSIT_ABI,
  EvmContextHashService,
  Groth16Prover,
  KeystoreManager,
  METADATA_STANDARD,
  MerkleService,
  NoteComputationService,
  PoseidonHashService,
  ProofService,
  WitnessPreparationService,
  bigintToHex,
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

/**
 * Byte-for-byte canonical EIP-712 purpose string matching 0xbow's reference
 * `buildSecretDerivationPayload` (`apps/sample/src/keystore/secretDerivationPayload.ts`).
 */
export const SECRET_DERIVATION_PURPOSE =
  "This signature is used to deterministically derive application-specific secrets " +
  "from your master seed. It is not a transaction and will not cost any gas.";

export const ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";

/**
 * Builds the exact canonical EIP-712 `SecretDerivation` typed-data payload for
 * deterministic Privacy Pools v2 key derivation and cross-device recovery.
 */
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
    message: {
      purpose: SECRET_DERIVATION_PURPOSE,
      addressHash,
    },
    addressHash,
  };
}

/**
 * Derives the three Privacy Pools v2 protocol keys + viewing public key from
 * a 65-byte EIP-712 signature using the pinned `@0xbow/privacy-pools-v2-sdk`
 * `KeystoreManager.fromSignature` + `CryptoService`.
 *
 * Returns BOTH:
 * - `volatileKeys` (retained strictly in worker RAM until lock/teardown)
 * - `publicSummary` (safe non-secret summary + SHA-256 recovery fingerprint)
 */
export function deriveAccountFromSignature({
  signature,
  signerAddress,
  addressHash,
  revocableKeyIndex = "0x0",
}) {
  const cryptoService = new CryptoService();
  const keystoreManager = KeystoreManager.fromSignature(
    {
      signature,
      signerAddress,
      addressHash,
      revocableKeyIndex,
    },
    { cryptoService },
  );

  const privateNullifyingKey = keystoreManager.getPrivateNullifyingKey();
  const privateRevocableKey = keystoreManager.getPrivateRevocableKey();
  const { privateKey: viewingPrivateKey, publicKey: viewingPublicKey } =
    keystoreManager.getViewingKeyPair();

  // Compute a one-way SHA-256 commitment over the derived key tuple strictly for
  // deterministic recovery verification without exposing any raw secret byte.
  const keyFingerprintSha256 = createHash("sha256")
    .update("cloak.ppv2.key-fingerprint.v1\x1f")
    .update(String(privateNullifyingKey))
    .update("\x1f")
    .update(String(privateRevocableKey))
    .update("\x1f")
    .update(String(viewingPrivateKey))
    .update("\x1f")
    .update(String(viewingPublicKey))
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

/**
 * Returns frozen upstream compatibility metadata directly from the installed
 * `@0xbow/privacy-pools-v2-sdk` package.
 */
export function getSdkMetadata() {
  return {
    sdkPackage: "@0xbow/privacy-pools-v2-sdk",
    appIdentifier: APP_IDENTIFIER,
    deployments: DEPLOYMENTS,
    circuitCount: Object.keys(DEFAULT_CIRCUIT_MANIFEST).length,
    circuitManifest: DEFAULT_CIRCUIT_MANIFEST,
  };
}

/**
 * SDK `IHTTPClient` adapter backed strictly by the Rust host transport broker.
 * Node/`undici` is never invoked directly, guaranteeing `rustls` TLS session
 * resumption disabled, zero connection pooling, and per-role/per-op Tor
 * `IsolateSOCKSAuth` scoping.
 */
export class BrokerHttpClient {
  constructor(brokerHttp, defaultRole, opId) {
    this.brokerHttp = brokerHttp;
    this.defaultRole = defaultRole;
    this.opId = opId;
  }

  async get(url, options = {}) {
    const resp = await this.brokerHttp({
      role: options.role ?? this.defaultRole,
      opId: this.opId,
      method: "GET",
      url,
      headers: options.headers ?? {},
      bodyBase64: null,
    });
    const text = Buffer.from(resp.bodyBase64, "base64").toString("utf8");
    return JSON.parse(text);
  }

  async post(url, body, options = {}) {
    const encoded = Buffer.from(JSON.stringify(body), "utf8").toString("base64");
    const resp = await this.brokerHttp({
      role: options.role ?? this.defaultRole,
      opId: this.opId,
      method: "POST",
      url,
      headers: { "content-type": "application/json", ...(options.headers ?? {}) },
      bodyBase64: encoded,
    });
    const text = Buffer.from(resp.bodyBase64, "base64").toString("utf8");
    return JSON.parse(text);
  }

  async getBinary(url, options = {}) {
    const resp = await this.brokerHttp({
      role: options.role ?? this.defaultRole,
      opId: this.opId,
      method: "GET",
      url,
      headers: options.headers ?? {},
      bodyBase64: null,
    });
    return new Uint8Array(Buffer.from(resp.bodyBase64, "base64"));
  }
}

/**
 * SDK `IRPCInteractor` adapter backed strictly by the Rust host transport broker
 * under the `pp_rpc` service role.
 */
export class BrokerRpcInteractor {
  constructor(rpcUrl, brokerHttp, opId) {
    this.rpcUrl = rpcUrl;
    this.http = new BrokerHttpClient(brokerHttp, "pp_rpc", opId);
    this.nextRpcId = 1;
  }

  async rpcCall(method, params) {
    const payload = {
      jsonrpc: "2.0",
      id: this.nextRpcId++,
      method,
      params,
    };
    const json = await this.http.post(this.rpcUrl, payload);
    if (json.error) {
      throw new Error(`RPC error (${json.error.code}): ${json.error.message}`);
    }
    return json.result;
  }

  async getBlockNumber() {
    return await this.rpcCall("eth_blockNumber", []);
  }

  async getFinalizedBlockNumber() {
    try {
      const block = await this.rpcCall("eth_getBlockByNumber", ["finalized", false]);
      if (!block || !block.number) {
        return { status: "unsupported" };
      }
      return { status: "finalized", blockNumber: block.number };
    } catch (err) {
      return { status: "unavailable", reason: err instanceof Error ? err.message : String(err) };
    }
  }

  async readContract(params) {
    const data = encodeFunctionData({
      abi: params.abi,
      functionName: params.functionName,
      args: params.args ?? [],
    });
    const raw = await this.rpcCall("eth_call", [{ to: params.address, data }, "latest"]);
    return decodeFunctionResult({
      abi: params.abi,
      functionName: params.functionName,
      data: raw,
    });
  }
}

/**
 * Negative-path sandbox probe: attempts direct clearnet `fetch`, raw TCP `net`
 * connect, and local `dns.lookup` from inside the sandboxed worker. Under
 * macOS `sandbox-exec (deny network*)`, every single probe MUST fail closed.
 */
export async function probeDirectNetwork(host, port) {
  const results = {};

  try {
    await fetch(`http://${host}:${port}/canary`);
    results.directFetch = { blocked: false };
  } catch (err) {
    results.directFetch = {
      blocked: true,
      error: err instanceof Error ? err.message : String(err),
    };
  }

  results.directTcp = await new Promise((resolve) => {
    const socket = net.createConnection({ host, port });
    const timer = setTimeout(() => {
      socket.destroy();
      resolve({ blocked: true, error: "timeout" });
    }, 1500);
    socket.once("connect", () => {
      clearTimeout(timer);
      socket.destroy();
      resolve({ blocked: false });
    });
    socket.once("error", (err) => {
      clearTimeout(timer);
      resolve({ blocked: true, error: err.code || err.message });
    });
  });

  try {
    const addr = await dns.lookup("api-v2.0xbow.io");
    results.directDns = { blocked: false, address: addr.address };
  } catch (err) {
    results.directDns = {
      blocked: true,
      error: err instanceof Error ? err.message : String(err),
    };
  }

  return results;
}

/**
 * Negative-path filesystem probe: attempts to write a file from inside the
 * sandboxed worker. Under macOS `sandbox-exec (deny file-write*)`, this MUST
 * fail closed with `EPERM`.
 */
export function probeDiskWrite(targetPath) {
  try {
    fs.writeFileSync(targetPath, "sandbox-escape-attempt", "utf8");
    return { blocked: false };
  } catch (err) {
    return {
      blocked: true,
      code: err?.code ?? null,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

/**
 * Read-only `ICircuitArtifacts` implementation that reads verified local files
 * staged by the Rust host broker into Cloak's `0o700` read-only artifact cache
 * and re-verifies exact SHA-256 inside worker RAM before handing bytes to
 * `snarkjs` / `Groth16Prover`. Avoids passing 50-100 MB `.zkey` files over
 * base64 JSON IPC and never writes to disk (`(deny file-write*)` safe).
 */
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

  async getWasm(circuitName) {
    const entry = this.circuitFilesByName[circuitName];
    if (!entry) throw new Error(`No verified local artifact paths for circuit ${circuitName}`);
    return this.readAndVerify(entry.wasmPath, entry.wasmSha256, `${circuitName}.wasm`);
  }

  async getProvingKey(circuitName) {
    const entry = this.circuitFilesByName[circuitName];
    if (!entry) throw new Error(`No verified local artifact paths for circuit ${circuitName}`);
    return this.readAndVerify(entry.provingKeyPath, entry.provingKeySha256, `${circuitName}.zkey`);
  }

  async getVerificationKey(circuitName) {
    const entry = this.circuitFilesByName[circuitName];
    if (!entry) throw new Error(`No verified local artifact paths for circuit ${circuitName}`);
    return this.readAndVerify(
      entry.verificationKeyPath,
      entry.verificationKeySha256,
      `${circuitName}.vkey.json`,
    );
  }
}

const DEPOSIT_VERIFIER_ABI = [
  {
    type: "function",
    name: "verifyProof",
    inputs: [
      { name: "_pA", type: "uint256[2]" },
      { name: "_pB", type: "uint256[2][2]" },
      { name: "_pC", type: "uint256[2]" },
      { name: "_pubSignals", type: "uint256[4]" },
    ],
    outputs: [{ name: "", type: "bool" }],
    stateMutability: "view",
  },
];

const ASP_REGISTRY_ABI = [
  {
    type: "function",
    name: "latestASPRoot",
    inputs: [],
    outputs: [{ name: "", type: "uint256" }],
    stateMutability: "view",
  },
];

const POOL_VAULT_SPENT_ABI = [
  {
    type: "function",
    name: "spentNullifiers",
    inputs: [{ name: "", type: "uint256" }],
    outputs: [{ name: "", type: "bool" }],
    stateMutability: "view",
  },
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

/**
 * Generates a real Groth16 `deposit` proof from verified local cache paths,
 * verifies it locally against the pinned verification key, and optionally
 * verifies it on-chain via `eth_call` (`depositVerifier.verifyProof`) strictly
 * through the Rust host transport broker (`pp_rpc`).
 */
export async function proveDepositFromLocalCache({
  circuitFiles,
  witness,
  verifyOnChain = null,
  brokerHttp = null,
}) {
  const artifacts = new VerifiedLocalPathArtifacts({ deposit: circuitFiles });
  const groth16Prover = new Groth16Prover();
  const proofService = new ProofService({ circuitArtifacts: artifacts, groth16Prover });

  const t0 = Date.now();
  const proofResult = await proofService.proveDeposit(witness);
  const proveMs = Date.now() - t0;
  const localVerified = await proofService.verifyDeposit(proofResult);
  if (!localVerified) {
    throw new Error("Local Groth16 deposit proof verification failed");
  }

  const formatted = proofService.formatForChain(proofResult);
  let onChainVerified = null;
  if (verifyOnChain) {
    if (!brokerHttp) throw new Error("brokerHttp required for on-chain verifier check");
    const rpc = new BrokerRpcInteractor(verifyOnChain.rpcUrl, brokerHttp, verifyOnChain.opId);
    onChainVerified = Boolean(
      await rpc.readContract({
        address: verifyOnChain.verifierAddress,
        abi: DEPOSIT_VERIFIER_ABI,
        functionName: "verifyProof",
        args: [formatted.pA, formatted.pB, formatted.pC, formatted.pubSignals],
      }),
    );
  }

  return {
    localVerified,
    onChainVerified,
    proveMs,
    pA: formatted.pA.map((v) => v.toString()),
    pB: formatted.pB.map((row) => row.map((v) => v.toString())),
    pC: formatted.pC.map((v) => v.toString()),
    pubSignals: formatted.pubSignals.map((v) => v.toString()),
  };
}

/**
 * Verifies an on-chain verifier contract's bytecode keccak256 matches the pinned
 * ceremony codehash before proving.
 */
export async function checkContractCodehash({ rpcUrl, address, expectedCodehash, opId, brokerHttp }) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const code = await rpc.rpcCall("eth_getCode", [address, "latest"]);
  if (!code || code === "0x") {
    throw new Error(`No bytecode deployed at ${address}`);
  }
  const actualCodehash = keccak256(code);
  const matches = actualCodehash.toLowerCase() === String(expectedCodehash).toLowerCase();
  return {
    address,
    actualCodehash,
    expectedCodehash,
    matches,
  };
}

/**
 * Fetches bulk ASP leaves over `pp_asp` (never `/labels`), reads on-chain
 * `ASPRegistry.latestASPRoot()` over `pp_rpc`, reconstructs the Poseidon LeanIMT
 * root locally, verifies exact equality, and checks membership of any host-supplied
 * deposit labels strictly in local worker memory.
 */
export async function syncBulkAspAndVerifyOnChain({
  aspBaseUrl,
  rpcUrl,
  chainId,
  entrypoint,
  aspRegistry,
  trackedLabels = [],
  opId,
  brokerHttp,
}) {
  const aspHttp = new BrokerHttpClient(brokerHttp, "pp_asp", opId);
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);

  const leavesPath = aspBaseUrl.endsWith("/")
    ? `${aspBaseUrl}association-set/leaves?chainId=${chainId}&entrypoint=${entrypoint}`
    : `${aspBaseUrl}/association-set/leaves?chainId=${chainId}&entrypoint=${entrypoint}`;
  const aspData = await aspHttp.get(leavesPath);
  const leavesRaw = Array.isArray(aspData?.leaves) ? aspData.leaves : [];
  if (leavesRaw.length === 0) {
    throw new Error("ASP returned empty association set leaves");
  }

  const onChainRootBigInt = BigInt(
    await rpc.readContract({
      address: aspRegistry,
      abi: ASP_REGISTRY_ABI,
      functionName: "latestASPRoot",
      args: [],
    }),
  );

  const hashService = await getPoseidonService();
  const merkle = new MerkleService({ hashService });
  const leavesHex = leavesRaw.map((l) => bigintToHex(BigInt(l)));
  const tree = merkle.generateTree(leavesHex);
  const computedRootBigInt = BigInt(tree.root);
  const rootMatchesOnChain = computedRootBigInt === onChainRootBigInt;

  const leafSet = new Set(leavesRaw.map((l) => BigInt(l).toString()));
  const approvedLabels = trackedLabels
    .map((l) => String(l))
    .filter((l) => {
      try {
        return leafSet.has(BigInt(l).toString());
      } catch {
        return false;
      }
    });

  return {
    onChainRoot: onChainRootBigInt.toString(),
    computedRoot: computedRootBigInt.toString(),
    leafCount: leavesRaw.length,
    rootMatchesOnChain,
    approvedLabels,
  };
}

/**
 * Fetches relayer `/v1/details` strictly over `pp_relayer` and cross-checks
 * chain contracts (`entrypoint`, `poolVault`, `relay`) and `relayerAddress`
 * against the frozen chain manifest.
 */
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
  const url = relayerBaseUrl.endsWith("/")
    ? `${relayerBaseUrl}v1/details`
    : `${relayerBaseUrl}/v1/details`;
  const details = await relayerHttp.get(url);
  const chains = Array.isArray(details?.chains) ? details.chains : [];
  const entry = chains.find((c) => Number(c.id) === Number(chainId));
  if (!entry) {
    throw new Error(`Relayer /v1/details missing chainId ${chainId}`);
  }

  const eq = (a, b) => String(a ?? "").toLowerCase() === String(b ?? "").toLowerCase();
  const entrypointMatch = eq(entry.contracts?.entrypoint, expectedEntrypoint);
  const poolVaultMatch = eq(entry.contracts?.poolVault, expectedPoolVault);
  const relayMatch = eq(entry.contracts?.relay, expectedRelay);
  const relayerAddrMatch = eq(entry.relayerAddress, expectedRelayerAddress);
  const processorValid = entrypointMatch && poolVaultMatch && relayMatch && relayerAddrMatch;

  return {
    chainId: Number(entry.id),
    name: entry.name ?? null,
    relayAddress: entry.contracts?.relay ?? null,
    relayerAddress: entry.relayerAddress ?? null,
    swapsSupported: Boolean(entry.swapsSupported),
    assetCount: Array.isArray(entry.assets) ? entry.assets.length : 0,
    processorValid,
    mismatches: {
      entrypoint: !entrypointMatch,
      poolVault: !poolVaultMatch,
      relay: !relayMatch,
      relayerAddress: !relayerAddrMatch,
    },
  };
}

/**
 * Queries `PoolVault.spentNullifiers(nf)` over `pp_rpc` for each nullifier so
 * host crash/timeout recovery reconciles exact on-chain spend state before
 * permitting any retry.
 */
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

/**
 * Derives deterministic Poseidon note commitment + nullifier using volatile
 * worker keys (never returning or logging private keys).
 */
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
  const commitment = hashService.hash([
    bigintToHex(BigInt(tokenId)),
    bigintToHex(BigInt(valueRaw)),
    bigintToHex(BigInt(label)),
    bigintToHex(BigInt(saltHex)),
  ]);
  const nullifier = hashService.hash([
    bigintToHex(BigInt(volatileKeys.privateNullifyingKey)),
    commitment,
  ]);
  return {
    commitment: BigInt(commitment).toString(),
    nullifier: BigInt(nullifier).toString(),
  };
}

const RAGEQUIT_VERIFIER_ABI = [
  {
    type: "function",
    name: "verifyProof",
    inputs: [
      { name: "_pA", type: "uint256[2]" },
      { name: "_pB", type: "uint256[2][2]" },
      { name: "_pC", type: "uint256[2]" },
      { name: "_pubSignals", type: "uint256[7]" },
    ],
    outputs: [{ name: "", type: "bool" }],
    stateMutability: "view",
  },
];

const POOL_VAULT_RAGEQUIT_ABI = [
  {
    type: "function",
    name: "ragequit",
    inputs: [
      {
        name: "_proof",
        type: "tuple",
        components: [
          { name: "pA", type: "uint256[2]" },
          { name: "pB", type: "uint256[2][2]" },
          { name: "pC", type: "uint256[2]" },
          { name: "pubSignals", type: "uint256[7]" },
        ],
      },
    ],
    outputs: [],
    stateMutability: "nonpayable",
  },
];

const POOL_VAULT_TRANSACT_ABI = [
  {
    type: "function",
    name: "transact",
    inputs: [
      {
        name: "_proof",
        type: "tuple",
        components: [
          { name: "pA", type: "uint256[2]" },
          { name: "pB", type: "uint256[2][2]" },
          { name: "pC", type: "uint256[2]" },
          { name: "pubSignals", type: "uint256[][]" },
        ],
      },
      {
        name: "_transactParams",
        type: "tuple",
        components: [
          { name: "processor", type: "address" },
          { name: "data", type: "bytes" },
        ],
      },
      {
        name: "_noteData",
        type: "tuple[]",
        components: [
          { name: "hint", type: "bytes32" },
          { name: "data", type: "bytes" },
        ],
      },
    ],
    outputs: [],
    stateMutability: "nonpayable",
  },
];

const PP_ROUTER_WITHDRAW_ABI = [
  {
    type: "function",
    name: "withdrawToUnderlying",
    inputs: [
      {
        name: "proof",
        type: "tuple",
        components: [
          { name: "pA", type: "uint256[2]" },
          { name: "pB", type: "uint256[2][2]" },
          { name: "pC", type: "uint256[2]" },
          { name: "pubSignals", type: "uint256[][]" },
        ],
      },
      {
        name: "transactParams",
        type: "tuple",
        components: [
          { name: "processor", type: "address" },
          { name: "data", type: "bytes" },
        ],
      },
      {
        name: "noteData",
        type: "tuple[]",
        components: [
          { name: "hint", type: "bytes32" },
          { name: "data", type: "bytes" },
        ],
      },
      { name: "minUnderlyingOut", type: "uint256" },
    ],
    outputs: [
      { name: "toRecipient", type: "uint256" },
      { name: "fee", type: "uint256" },
    ],
    stateMutability: "payable",
  },
];

const PP_YIELD_TOKEN_VIEW_ABI = [
  {
    type: "function",
    name: "symbol",
    inputs: [],
    outputs: [{ name: "", type: "string" }],
    stateMutability: "view",
  },
  {
    type: "function",
    name: "decimals",
    inputs: [],
    outputs: [{ name: "", type: "uint8" }],
    stateMutability: "view",
  },
  {
    type: "function",
    name: "exchangeRate",
    inputs: [],
    outputs: [{ name: "", type: "uint256" }],
    stateMutability: "view",
  },
];

/**
 * Generates a real Groth16 `deposit` proof from verified read-only cache paths,
 * verifies locally (and optionally on-chain via `depositVerifier.verifyProof`),
 * and ABI-encodes exact `Entrypoint.deposit(_proof, _noteData, _aspCiphertext)` calldata.
 */
export async function proveAndEncodeDeposit({
  circuitFiles,
  witness,
  noteData = { hint: `0x${"00".repeat(32)}`, data: "0x" },
  aspCiphertext = "0x",
  verifyOnChain = null,
  brokerHttp = null,
}) {
  const resolvedWitness =
    witness.context === "auto" || !witness.context
      ? {
          ...witness,
          context: new EvmContextHashService().computeDepositContext(noteData),
        }
      : witness;
  const artifacts = new VerifiedLocalPathArtifacts({ deposit: circuitFiles });
  const proofService = new ProofService({
    circuitArtifacts: artifacts,
    groth16Prover: new Groth16Prover(),
  });
  const t0 = Date.now();
  const proofResult = await proofService.proveDeposit(resolvedWitness);
  const proveMs = Date.now() - t0;
  const localVerified = await proofService.verifyDeposit(proofResult);
  if (!localVerified) {
    throw new Error("Local Groth16 deposit verification failed");
  }
  const formatted = proofService.formatForChain(proofResult);

  let onChainVerified = null;
  if (verifyOnChain) {
    if (!brokerHttp) throw new Error("brokerHttp required for on-chain depositVerifier check");
    const rpc = new BrokerRpcInteractor(verifyOnChain.rpcUrl, brokerHttp, verifyOnChain.opId);
    onChainVerified = Boolean(
      await rpc.readContract({
        address: verifyOnChain.verifierAddress,
        abi: DEPOSIT_VERIFIER_ABI,
        functionName: "verifyProof",
        args: [formatted.pA, formatted.pB, formatted.pC, formatted.pubSignals],
      }),
    );
  }

  const calldata = encodeFunctionData({
    abi: ENTRYPOINT_DEPOSIT_ABI,
    functionName: "deposit",
    args: [formatted, noteData, aspCiphertext],
  });
  const decoded = decodeFunctionData({ abi: ENTRYPOINT_DEPOSIT_ABI, data: calldata });

  return {
    localVerified,
    onChainVerified,
    proveMs,
    selector: calldata.slice(0, 10),
    functionName: decoded.functionName,
    calldata,
    pubSignals: formatted.pubSignals.map((v) => v.toString()),
  };
}

/**
 * Generates a real Groth16 `ragequit` proof from verified read-only cache paths,
 * verifies locally (and optionally live on-chain via `ragequitVerifier.verifyProof`),
 * and ABI-encodes exact `PoolVault.ragequit(_proof)` calldata.
 */
export async function proveAndEncodeRagequit({
  circuitFiles,
  volatileKeys,
  ownerAddress,
  tokenId,
  valueHex,
  labelHex,
  noteSecretHex,
  createdAtBlockHex = "0xa7d000",
  txHashHex = `0x${"11".repeat(32)}`,
  verifyOnChain = null,
  brokerHttp = null,
}) {
  if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.privateRevocableKey) {
    throw new Error("Worker session locked; derive/unlock account before ragequit proving");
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
  const noteAddressHash = ncs.computeNoteAddressHash(ownerAddress, noteSecretHex);
  const commitment = ncs.computeFullCommitment({
    noteAddressHash,
    tokenId,
    value: valueHex,
    label: labelHex,
  });

  const note = {
    noteAddressHash,
    commitment,
    value: valueHex,
    tokenId,
    label: labelHex,
    noteSecret: noteSecretHex,
    ownerAddress,
    metadata: METADATA_STANDARD,
    status: "ACTIVE",
    isOwned: true,
    createdAtBlock: createdAtBlockHex,
    spentAtBlock: null,
    txHash: txHashHex,
  };

  const rqWitness = await witnessSvc.buildRagequitWitness({
    note,
    ownerAddress,
    privateNullifyingKey: volatileKeys.privateNullifyingKey,
    privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId,
    label: labelHex,
    keystoreLeaves: [keystoreLeaf],
  });

  const artifacts = new VerifiedLocalPathArtifacts({ ragequit: circuitFiles });
  const proofService = new ProofService({
    circuitArtifacts: artifacts,
    groth16Prover: new Groth16Prover(),
  });
  const t0 = Date.now();
  const rqProof = await proofService.proveRagequit(rqWitness.witness);
  const proveMs = Date.now() - t0;
  const localVerified = await proofService.verifyRagequit(rqProof);
  if (!localVerified) {
    throw new Error("Local Groth16 ragequit verification failed");
  }
  const formatted = proofService.formatForChain(rqProof);

  let onChainVerified = null;
  if (verifyOnChain) {
    if (!brokerHttp) throw new Error("brokerHttp required for on-chain ragequitVerifier check");
    const rpc = new BrokerRpcInteractor(verifyOnChain.rpcUrl, brokerHttp, verifyOnChain.opId);
    onChainVerified = Boolean(
      await rpc.readContract({
        address: verifyOnChain.verifierAddress,
        abi: RAGEQUIT_VERIFIER_ABI,
        functionName: "verifyProof",
        args: [formatted.pA, formatted.pB, formatted.pC, formatted.pubSignals],
      }),
    );
  }

  const calldata = encodeFunctionData({
    abi: POOL_VAULT_RAGEQUIT_ABI,
    functionName: "ragequit",
    args: [formatted],
  });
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
    pubSignals: formatted.pubSignals.map((v) => v.toString()),
  };
}

/**
 * Generates a real Groth16 `transact_1x1` proof from verified read-only cache paths,
 * verifies locally, constructs the exact live-staging relayer `/v1/relay/evm/{chainId}/{kind}`
 * JSON payload, AND ABI-encodes both `PoolVault.transact(...)` and optional Base `ppUSDC`
 * `PPRouter.withdrawToUnderlying(...)` calldata.
 */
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
  contextHex,
  processorAddress,
  transactParamsDataHex = "0x",
  signedFeeCommitment = null,
  minUnderlyingOut = null,
  createdAtBlockHex = "0xa7d000",
  txHashHex = `0x${"11".repeat(32)}`,
}) {
  if (!volatileKeys?.privateNullifyingKey || !volatileKeys?.privateRevocableKey) {
    throw new Error("Worker session locked; derive/unlock account before transact proving");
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

  const inAddrHash = ncs.computeNoteAddressHash(ownerAddress, inputNoteSecretHex);
  const inCommitment = ncs.computeFullCommitment({
    noteAddressHash: inAddrHash,
    tokenId,
    value: inputValueHex,
    label: labelHex,
  });
  const stateLeaf = hashService.hash([COMMITMENT_LEAF_TAG, inCommitment, createdAtBlockHex]);
  const aspLeaf = ncs.computeLabelHash(labelHex);

  const inputNote = {
    noteAddressHash: inAddrHash,
    commitment: inCommitment,
    value: inputValueHex,
    tokenId,
    label: labelHex,
    noteSecret: inputNoteSecretHex,
    ownerAddress,
    metadata: METADATA_STANDARD,
    status: "ACTIVE",
    isOwned: true,
    createdAtBlock: createdAtBlockHex,
    spentAtBlock: null,
    txHash: txHashHex,
  };

  const outAddrHash = ncs.computeNoteAddressHash(ownerAddress, changeNoteSecretHex);
  const outCommitment = ncs.computeFullCommitment({
    noteAddressHash: outAddrHash,
    tokenId,
    value: changeValueHex,
    label: labelHex,
  });
  const changeNote = {
    noteAddressHash: outAddrHash,
    commitment: outCommitment,
    value: changeValueHex,
    tokenId,
    label: labelHex,
    noteSecret: changeNoteSecretHex,
    ownerAddress,
    metadata: METADATA_STANDARD,
    status: "PENDING",
    isOwned: true,
  };

  const txWitness = await witnessSvc.buildTransactWitness({
    inputNotes: [inputNote],
    changeNotes: [changeNote],
    recipientNotes: [],
    ownerAddress,
    privateNullifyingKey: volatileKeys.privateNullifyingKey,
    privateRevocableKey: volatileKeys.privateRevocableKey,
    tokenId,
    amountOut: amountOutHex,
    tokenIdOut: tokenId,
    context: contextHex,
    stateLeaves: [stateLeaf],
    keystoreLeaves: [keystoreLeaf],
    aspLeaves: [aspLeaf],
  });

  const artifacts = new VerifiedLocalPathArtifacts({ transact_1x1: circuitFiles });
  const proofService = new ProofService({
    circuitArtifacts: artifacts,
    groth16Prover: new Groth16Prover(),
  });
  const t0 = Date.now();
  const txProof = await proofService.proveTransact(txWitness, 1, 1);
  const proveMs = Date.now() - t0;
  const localVerified = await proofService.verifyTransact(txProof, 1, 1);
  if (!localVerified) {
    throw new Error("Local Groth16 transact_1x1 verification failed");
  }

  const formatted = proofService.formatForChain(txProof);
  // PoolVault.transact / PPRouter.withdrawToUnderlying group pubSignals as `uint256[][]`
  // (one inner array per circuit proof slice).
  const vaultProofTuple = {
    pA: formatted.pA,
    pB: formatted.pB,
    pC: formatted.pC,
    pubSignals: [formatted.pubSignals],
  };
  const transactParams = {
    processor: processorAddress,
    data: transactParamsDataHex,
  };
  const noteData = [{ hint: `0x${"00".repeat(32)}`, data: "0x" }];

  const transactCalldata = encodeFunctionData({
    abi: POOL_VAULT_TRANSACT_ABI,
    functionName: "transact",
    args: [vaultProofTuple, transactParams, noteData],
  });

  let ppRouterWithdrawCalldata = null;
  let ppRouterWithdrawSelector = null;
  if (minUnderlyingOut !== null && minUnderlyingOut !== undefined) {
    ppRouterWithdrawCalldata = encodeFunctionData({
      abi: PP_ROUTER_WITHDRAW_ABI,
      functionName: "withdrawToUnderlying",
      args: [vaultProofTuple, transactParams, noteData, BigInt(minUnderlyingOut)],
    });
    ppRouterWithdrawSelector = ppRouterWithdrawCalldata.slice(0, 10);
  }

  const relayPayload = {
    proof: {
      ...txProof.proof,
      publicSignals: txProof.publicSignals,
    },
    noteData,
    signedFeeCommitment,
    inputNullifierNumber: 1,
    outputCommitmentNumber: 1,
    ...(minUnderlyingOut !== null && minUnderlyingOut !== undefined
      ? {
          processorAddress,
          minUnderlyingOut: bigintToHex(BigInt(minUnderlyingOut)),
        }
      : {}),
  };

  return {
    localVerified,
    proveMs,
    pubSignalsCount: txProof.publicSignals.length,
    transactSelector: transactCalldata.slice(0, 10),
    transactCalldata,
    ppRouterWithdrawSelector,
    ppRouterWithdrawCalldata,
    relayPayload,
  };
}

/**
 * Requests a real signed relayer quote over `pp_relayer` matching the live
 * `/v1/quote/evm/{chainId}/{transfer|receive}` API schema.
 */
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
  const base = relayerBaseUrl.replace(/\/$/, "");
  const isWithdraw = kind === "relayed_withdraw" || kind === "receive" || kind === "withdrawal";
  const path = isWithdraw
    ? `${base}/v1/quote/evm/${chainId}/receive`
    : `${base}/v1/quote/evm/${chainId}/transfer`;
  const body = isWithdraw
    ? { asset, commit, recipient, extraGas, amount: String(amount), inputs, outputs }
    : { asset, commit, inputs, outputs };
  const quote = await relayerHttp.post(path, body);
  if (!quote?.feeCommitment?.signedRelayerCommitment || !quote?.processor) {
    throw new Error("Relayer quote missing signedRelayerCommitment or processor");
  }
  return {
    endpoint: path,
    processor: quote.processor,
    feeAmount: String(quote.feeAmount ?? quote.feeCommitment.feeAmount),
    expirationMs: Number(quote.feeCommitment.expiration),
    feeCommitment: quote.feeCommitment,
  };
}

/**
 * Read-only verification of Base `ppUSDC` (`symbol`, `decimals`, `exchangeRate`)
 * and `PPRouter` (`withdrawToUnderlying` `0x23b370bb` & `depositExactShares` `0xc63148e8`)
 * routed strictly through `pp_rpc`.
 */
export async function inspectBasePPRouterReadOnly({
  rpcUrl,
  ppUsdcAddress,
  ppRouterAddress,
  opId,
  brokerHttp,
}) {
  const rpc = new BrokerRpcInteractor(rpcUrl, brokerHttp, opId);
  const [symbol, decimals, exchangeRate, routerCode] = await Promise.all([
    rpc.readContract({
      address: ppUsdcAddress,
      abi: PP_YIELD_TOKEN_VIEW_ABI,
      functionName: "symbol",
    }),
    rpc.readContract({
      address: ppUsdcAddress,
      abi: PP_YIELD_TOKEN_VIEW_ABI,
      functionName: "decimals",
    }),
    rpc.readContract({
      address: ppUsdcAddress,
      abi: PP_YIELD_TOKEN_VIEW_ABI,
      functionName: "exchangeRate",
    }),
    rpc.rpcCall("eth_getCode", [ppRouterAddress, "latest"]),
  ]);
  const withdrawSelector = toFunctionSelector(
    "withdrawToUnderlying((uint256[2],uint256[2][2],uint256[2],uint256[][]),(address,bytes),(bytes32,bytes)[],uint256)",
  );
  const depositSelector = toFunctionSelector(
    "depositExactShares((uint256[2],uint256[2][2],uint256[2],uint256[4]),(bytes32,bytes),bytes,uint256)",
  );
  return {
    symbol: String(symbol),
    decimals: Number(decimals),
    exchangeRate: BigInt(exchangeRate).toString(),
    routerCodehash: keccak256(routerCode),
    withdrawToUnderlyingSelector: withdrawSelector,
    withdrawToUnderlyingPresent: String(routerCode).includes(withdrawSelector.slice(2)),
    depositExactSharesSelector: depositSelector,
    depositExactSharesPresent: String(routerCode).includes(depositSelector.slice(2)),
  };
}
