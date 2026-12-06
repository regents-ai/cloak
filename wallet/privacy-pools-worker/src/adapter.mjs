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
  CryptoService,
  DEFAULT_CIRCUIT_MANIFEST,
  DEPLOYMENTS,
  KeystoreManager,
} from "@0xbow/privacy-pools-v2-sdk";
import { decodeFunctionResult, encodeFunctionData, keccak256, toBytes, toHex } from "viem";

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
