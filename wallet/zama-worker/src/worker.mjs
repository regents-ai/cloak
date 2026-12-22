#!/usr/bin/env node
/**
 * Self-contained, SHA-256-pinned sandboxed Zama Confidential Tokens worker (`@zama-fhe/sdk`).
 *
 * Security invariants:
 * - Zero unpinned relative JS imports (single pinned file loaded under Seatbelt read-only FS).
 * - Zero direct network sockets (`node:net` not imported) and zero filesystem writes (`node:fs` not imported).
 * - Zero private keys and zero relayer API keys in worker memory:
 *   - Signing stays in Cloak via `GenericSigner` over stdio `signer_request`.
 *   - Host broker injects `x-api-key` ONLY on host-verified `zama_relayer` origins.
 * - SDK telemetry forced OFF (`ZAMA_SDK_TELEMETRY=off`, `x-zama-sdk-*` headers stripped).
 * - Decrypted balances live strictly in `VolatileMemoryStorage` and wipe on `lock_session`/EOF/SIGTERM.
 * - Confidential TFHE encryption requires `@zama-fhe/sdk` (fails closed `fhe_sdk_not_installed` if absent).
 * - Dynamic-`bytes` Solidity ABI calldata follows the exact ABI head-offset + length + 32-byte-pad spec.
 */

import { createHash } from "node:crypto";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

process.env.ZAMA_SDK_TELEMETRY = "off";

export const WORKER_VERSION = "0.2.0";
export const PINNED_SDK_PACKAGE = "@zama-fhe/sdk";
export const TELEMETRY_MODE = "off";

const ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";
const ADDR_RE = /^0x[0-9a-fA-F]{40}$/;
const BYTES32_RE = /^0x[0-9a-fA-F]{64}$/;
const UINT_RE = /^[0-9]+$/;
const HEX_RE = /^0x([0-9a-fA-F]{2})*$/;
const UINT64_MAX = (1n << 64n) - 1n;

export const REVIEWED_REGISTRIES = Object.freeze({
  sepolia: {
    chainId: 11155111,
    wrapperRegistry: "0x2f0750Bbb0A246059d80e94c454586a7F27a128e",
    aclContract: "0xf0Ffdc93b7E186bC2f8CB3dAA75D86d1930A433D",
    decryptionVerifyingContract: "0x5D8BD78e2ea6bbE41f26dFe9fdaEAa349e077478",
    defaultRelayerUrl: "https://relayer.testnet.zama.org",
  },
  ethereumMainnet: {
    chainId: 1,
    wrapperRegistry: "0xeb5015fF021DB115aCe010f23F55C2591059bBA0",
    aclContract: "0xcA2E8f1F656CD25C01F05d0b243Ab1ecd4a8ffb6",
    decryptionVerifyingContract: "0x0f6024a97684f7d90ddb0fAAD79cB15F2C888D24",
    defaultRelayerUrl: "https://relayer.mainnet.zama.org",
  },
  polygonMainnet: {
    chainId: 137,
    wrapperRegistry: null,
    aclContract: null,
    decryptionVerifyingContract: null,
    defaultRelayerUrl: "https://relayer.mainnet.zama.org",
  },
});

// Verified Keccak-256 4-byte Solidity function selectors.
export const SELECTORS = Object.freeze({
  // getConfidentialTokenAddress(address)
  getConfidentialTokenAddress: "0xdd5ab629",
  // approve(address,uint256)
  erc20Approve: "0x095ea7b3",
  // wrap(address,uint256)
  wrap: "0xbf376c7a",
  // confidentialBalanceOf(address)
  confidentialBalanceOf: "0x344ff101",
  // observer(address)
  observerOf: "0xcb2ca1cd",
  // setOperator(address,uint48)
  setOperator: "0xd4febb96",
  // isOperator(address,address)
  isOperator: "0xb6363cf2",
  // confidentialTransfer(address,bytes32,bytes)
  confidentialTransfer: "0x2fb74e62",
  // unwrap(address,address,bytes32,bytes)
  unwrap: "0x5bf4ef06",
  // finalizeUnwrap(bytes32,uint64,bytes)
  finalizeUnwrap: "0x5bb67a05",
  // ACL delegateForUserDecryption(address,address,uint64)
  delegateForUserDecryption: "0x04f61a95",
  // ACL revokeDelegationForUserDecryption(address,address)
  revokeDelegationForUserDecryption: "0x669e6316",
});

export class VolatileMemoryStorage {
  #store = new Map();
  getItem(key) {
    return this.#store.has(key) ? this.#store.get(key) : null;
  }
  setItem(key, value) {
    this.#store.set(String(key), String(value));
  }
  get size() {
    return this.#store.size;
  }
  wipe() {
    for (const key of this.#store.keys()) {
      this.#store.set(key, "");
    }
    this.#store.clear();
  }
}

export function sanitizeOutboundHeaders(headers = {}) {
  const clean = {};
  for (const [key, value] of Object.entries(headers || {})) {
    const lower = String(key).trim().toLowerCase();
    if (
      lower.startsWith("x-zama-sdk-") ||
      lower === "x-api-key" ||
      lower === "authorization" ||
      lower === "host" ||
      lower === "cookie" ||
      lower === "proxy-authorization" ||
      lower === "proxy-connection"
    ) {
      continue;
    }
    clean[key] = String(value);
  }
  return clean;
}

export function assertValidAddress(raw, field, { allowZero = false } = {}) {
  const s = String(raw ?? "").trim();
  if (!ADDR_RE.test(s)) throw new Error(`Invalid EVM address for ${field}`);
  if (!allowZero && s.toLowerCase() === ZERO_ADDRESS) {
    throw new Error(`Zero address is forbidden for ${field}`);
  }
  return s;
}

export function assertPositiveUint(raw, field, max = null) {
  const s = String(raw ?? "").trim();
  if (!UINT_RE.test(s)) throw new Error(`Invalid unsigned integer for ${field}`);
  const val = BigInt(s);
  if (val <= 0n) throw new Error(`${field} must be strictly positive`);
  if (max !== null && val > max) throw new Error(`${field} exceeds maximum width`);
  return val;
}

export function padAddress32(addr) {
  return addr.toLowerCase().replace(/^0x/, "").padStart(64, "0");
}

export function padUint256(value) {
  return BigInt(value).toString(16).padStart(64, "0");
}

/** Encodes a Solidity ABI dynamic `bytes` tail: 32-byte length word + 32-byte right-padded data. */
export function encodeDynamicBytes(hexInput, field = "bytes") {
  const s = String(hexInput ?? "0x").trim();
  if (!HEX_RE.test(s)) throw new Error(`Invalid even-length hex bytes for ${field}`);
  const body = s.slice(2).toLowerCase();
  const byteLen = body.length / 2;
  const paddedHexLen = Math.ceil(byteLen / 32) * 64;
  return `${padUint256(BigInt(byteLen))}${body.padEnd(paddedHexLen, "0")}`;
}

function sha256Prefixed(obj) {
  return `sha256:${createHash("sha256").update(JSON.stringify(obj)).digest("hex")}`;
}

function requireNetwork(network, { requireVerified = false, wrapperVerificationStatus = "verifiedValid", action = "operation" } = {}) {
  const net = REVIEWED_REGISTRIES[network];
  if (!net) throw new Error(`Unsupported Zama network '${network}'`);
  if (requireVerified && wrapperVerificationStatus !== "verifiedValid") {
    throw new Error(`Refusing ${action} on an unverified or revoked Zama wrapper`);
  }
  return net;
}

function createCloakGenericSigner({ signerRequest, opId }) {
  return Object.freeze({
    async getAddress() {
      const reply = await signerRequest({ opId, action: "get_address", payload: {} });
      return assertValidAddress(reply?.address, "signer.address");
    },
    async signTypedData(domain, types, message) {
      const reply = await signerRequest({ opId, action: "sign_typed_data", payload: { domain, types, message } });
      const sig = String(reply?.signature ?? "").trim();
      if (!/^0x[0-9a-fA-F]{130}$/.test(sig)) {
        throw new Error("Cloak signer returned an invalid EIP-712 signature");
      }
      return sig;
    },
  });
}

async function brokerJsonRpc({ brokerHttp, role, opId, url, method, params = [] }) {
  const payload = JSON.stringify({ jsonrpc: "2.0", id: 1, method, params });
  const resp = await brokerHttp({
    role,
    opId,
    method: "POST",
    url,
    headers: sanitizeOutboundHeaders({ "content-type": "application/json", accept: "application/json" }),
    bodyBase64: Buffer.from(payload, "utf8").toString("base64"),
  });
  const body = JSON.parse(Buffer.from(resp.bodyBase64 || "", "base64").toString("utf8") || "{}");
  if (body.error) throw new Error(`RPC ${method} failed: ${body.error.message || JSON.stringify(body.error)}`);
  return body.result;
}

async function brokerRelayerPost({ brokerHttp, opId, relayerUrl, pathSuffix, body }) {
  const base = String(relayerUrl || "").replace(/\/+$/, "");
  const payload = JSON.stringify({ ...body, telemetry: TELEMETRY_MODE });
  const resp = await brokerHttp({
    role: "zama_relayer",
    opId,
    method: "POST",
    url: `${base}${pathSuffix}`,
    headers: sanitizeOutboundHeaders({ "content-type": "application/json", accept: "application/json" }),
    bodyBase64: Buffer.from(payload, "utf8").toString("base64"),
  });
  return JSON.parse(Buffer.from(resp.bodyBase64 || "", "base64").toString("utf8") || "{}");
}

/// Bridges Fetch API calls from `@zama-fhe/sdk` through Cloak's host `brokerHttp` inside the
/// zero-network Seatbelt sandbox (`deny network*`), pinning origins to `relayerUrl`/`fheRpcUrl`
/// and stripping telemetry/credential headers.
export function createBrokerFetch({ brokerHttp, opId, relayerUrl, fheRpcUrl = null }) {
  const relayerOrigin = relayerUrl ? new URL(relayerUrl).origin : null;
  const fheOrigin = fheRpcUrl ? new URL(fheRpcUrl).origin : null;
  return async (input, init = {}) => {
    if (typeof brokerHttp !== "function") {
      const err = new Error("Cloak brokerHttp bridge is required inside the zero-network sandbox.");
      err.code = "broker_unavailable";
      throw err;
    }
    const rawUrl = typeof input === "string" ? input : input instanceof URL ? input.toString() : String(input?.url ?? "");
    const parsed = new URL(rawUrl);
    let role = null;
    if (relayerOrigin && parsed.origin === relayerOrigin) role = "zama_relayer";
    else if (fheOrigin && parsed.origin === fheOrigin) role = "zama_fhe_rpc";
    if (!role) {
      const err = new Error(`Refused unpinned SDK fetch origin '${parsed.origin}'`);
      err.code = "disallowed_sdk_fetch_origin";
      throw err;
    }
    const method = String(init?.method || (typeof input === "object" && input?.method) || "GET").toUpperCase();
    const rawHeaders = {};
    const srcHeaders = init?.headers || (typeof input === "object" && input?.headers);
    if (srcHeaders && typeof srcHeaders.forEach === "function") {
      srcHeaders.forEach((v, k) => { rawHeaders[k] = String(v); });
    } else if (srcHeaders && typeof srcHeaders === "object") {
      for (const [k, v] of Object.entries(srcHeaders)) rawHeaders[k] = String(v);
    }
    let bodyBase64 = null;
    if (init?.body != null) {
      if (typeof init.body === "string") bodyBase64 = Buffer.from(init.body, "utf8").toString("base64");
      else if (init.body instanceof Uint8Array || Buffer.isBuffer(init.body)) bodyBase64 = Buffer.from(init.body).toString("base64");
      else if (init.body instanceof ArrayBuffer) bodyBase64 = Buffer.from(new Uint8Array(init.body)).toString("base64");
      else bodyBase64 = Buffer.from(String(init.body), "utf8").toString("base64");
    }
    const resp = await brokerHttp({
      role,
      opId,
      method,
      url: parsed.toString(),
      headers: sanitizeOutboundHeaders(rawHeaders),
      bodyBase64,
    });
    const status = Number(resp?.status ?? 500);
    const bytes = Buffer.from(resp?.bodyBase64 || "", "base64");
    const responseHeaders = new Headers();
    if (resp?.headers && typeof resp.headers === "object") {
      for (const [k, v] of Object.entries(resp.headers)) {
        if (k && v != null) responseHeaders.set(String(k), String(v));
      }
    }
    return {
      ok: status >= 200 && status < 300,
      status,
      headers: responseHeaders,
      async text() { return bytes.toString("utf8"); },
      async json() { return JSON.parse(bytes.toString("utf8") || "{}"); },
      async arrayBuffer() { return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength); },
      async bytes() { return new Uint8Array(bytes); },
    };
  };
}

async function loadFheEncryptor(override = null, brokerContext = null) {
  if (typeof override === "function") return override;
  let sdk;
  try {
    sdk = await import(PINNED_SDK_PACKAGE);
  } catch {
    const err = new Error("@zama-fhe/sdk is required to TFHE-encrypt confidential amounts; install the pinned Zama runtime pack.");
    err.code = "fhe_sdk_not_installed";
    throw err;
  }
  if (typeof sdk?.encryptUint64 === "function") return sdk.encryptUint64;
  if (typeof sdk?.createInstance === "function") {
    return async ({ chainId, contractAddress, userAddress, amount, relayerUrl }) => {
      const fetchAdapter = brokerContext?.brokerHttp
        ? createBrokerFetch({
            brokerHttp: brokerContext.brokerHttp,
            opId: brokerContext.opId,
            relayerUrl,
            fheRpcUrl: brokerContext.fheRpcUrl || null,
          })
        : undefined;
      const instance = await sdk.createInstance({
        chainId,
        relayerUrl,
        telemetry: TELEMETRY_MODE,
        ...(fetchAdapter ? { fetch: fetchAdapter } : {}),
      });
      const input = instance.createEncryptedInput(contractAddress, userAddress);
      input.add64(amount);
      const enc = await input.encrypt();
      const handle = Buffer.isBuffer(enc.handles?.[0]) || enc.handles?.[0] instanceof Uint8Array
        ? `0x${Buffer.from(enc.handles[0]).toString("hex")}`
        : String(enc.handles?.[0] ?? "");
      const inputProof = Buffer.isBuffer(enc.inputProof) || enc.inputProof instanceof Uint8Array
        ? `0x${Buffer.from(enc.inputProof).toString("hex")}`
        : String(enc.inputProof ?? "0x");
      return { handle, inputProof };
    };
  }
  const err = new Error("Installed @zama-fhe/sdk does not expose a compatible TFHE uint64 encryptor.");
  err.code = "fhe_sdk_incompatible";
  throw err;
}

export async function verifyWrapper({
  network = "sepolia",
  underlyingToken,
  accountAddress = null,
  chainRpcUrl,
  fheRpcUrl,
  wrapperRegistryAddress = null,
  brokerHttp,
  opId,
}) {
  const net = requireNetwork(network);
  const underlying = assertValidAddress(underlyingToken, "underlyingToken");
  const registry = assertValidAddress(wrapperRegistryAddress || net.wrapperRegistry, "wrapperRegistryAddress");
  const raw = await brokerJsonRpc({
    brokerHttp,
    role: "zama_chain_rpc",
    opId,
    url: chainRpcUrl,
    method: "eth_call",
    params: [{ to: registry, data: `${SELECTORS.getConfidentialTokenAddress}${padAddress32(underlying)}` }, "latest"],
  });
  const hex = String(raw || "").replace(/^0x/, "");
  if (hex.length < 128) throw new Error("Wrapper registry returned truncated ABI response");
  const isValid = BigInt(`0x${hex.slice(0, 64)}`) !== 0n;
  const wrapper = `0x${hex.slice(64 + 24, 128)}`;
  const isZero = wrapper.toLowerCase() === ZERO_ADDRESS;
  const verificationStatus = isZero ? "unregistered" : isValid ? "verifiedValid" : "revoked";

  let observerPolicy = { state: "unknown", reason: "Wrapper is not active.", holderRevocable: false };
  if (verificationStatus === "verifiedValid") {
    if (!accountAddress || !ADDR_RE.test(String(accountAddress).trim()) || String(accountAddress).trim().toLowerCase() === ZERO_ADDRESS) {
      observerPolicy = {
        state: "unknown",
        reason: "Set your Cloak EVM account address to inspect holder observer status.",
        holderRevocable: false,
      };
    } else {
      const holder = assertValidAddress(accountAddress, "accountAddress");
      try {
        const blockHex = await brokerJsonRpc({
          brokerHttp,
          role: "zama_fhe_rpc",
          opId,
          url: fheRpcUrl || chainRpcUrl,
          method: "eth_blockNumber",
          params: [],
        });
        const checkedAtBlock = Number(BigInt(blockHex || "0x0"));
        const obsRaw = await brokerJsonRpc({
          brokerHttp,
          role: "zama_fhe_rpc",
          opId,
          url: fheRpcUrl || chainRpcUrl,
          method: "eth_call",
          params: [{ to: wrapper, data: `${SELECTORS.observerOf}${padAddress32(holder)}` }, "latest"],
        });
        const obsHex = String(obsRaw || "").replace(/^0x/, "");
        const obsAddr = obsHex.length >= 64 ? `0x${obsHex.slice(24, 64)}` : ZERO_ADDRESS;
        const checkedAtRfc3339 = new Date().toISOString();
        observerPolicy =
          obsAddr.toLowerCase() === ZERO_ADDRESS
            ? { state: "noneDetected", checkedAtBlock, checkedAtRfc3339, holderRevocable: false }
            : { state: "appointed", observerAddress: obsAddr, checkedAtBlock, checkedAtRfc3339, holderRevocable: false };
      } catch {
        observerPolicy = {
          state: "unknown",
          reason: "Onchain observer(address) check unavailable or unsupported by this wrapper.",
          holderRevocable: false,
        };
      }
    }
  }
  return {
    network,
    underlyingToken: underlying,
    wrapperRegistry: registry,
    wrapperAddress: isZero ? null : wrapper,
    isValid,
    verificationStatus,
    observerPolicy,
  };
}

export async function revealBalance({
  network = "sepolia",
  wrapperAddress,
  fheRpcUrl,
  relayerUrl,
  brokerHttp,
  signerRequest,
  volatileStorage,
  opId,
}) {
  const net = requireNetwork(network);
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const signer = createCloakGenericSigner({ signerRequest, opId });
  const holder = await signer.getAddress();
  const handleRaw = await brokerJsonRpc({
    brokerHttp,
    role: "zama_fhe_rpc",
    opId,
    url: fheRpcUrl,
    method: "eth_call",
    params: [{ to: wrapper, data: `${SELECTORS.confidentialBalanceOf}${padAddress32(holder)}` }, "latest"],
  });
  const ciphertextHandle = `0x${String(handleRaw || "").replace(/^0x/, "").padStart(64, "0").slice(-64)}`;
  if (!BYTES32_RE.test(ciphertextHandle)) throw new Error("Invalid confidentialBalanceOf ciphertext handle");
  const startTimestamp = Math.floor(Date.now() / 1000);
  const durationDays = 1;
  const verifyingContract = assertValidAddress(net.decryptionVerifyingContract, "decryptionVerifyingContract");
  const domain = { name: "Decryption", version: "1", chainId: net.chainId, verifyingContract };
  const types = {
    UserDecryptRequestVerification: [
      { name: "publicKey", type: "bytes" },
      { name: "contractAddresses", type: "address[]" },
      { name: "startTimestamp", type: "uint256" },
      { name: "durationDays", type: "uint256" },
    ],
  };
  const message = {
    publicKey: `0x${createHash("sha256").update(`${holder}:${startTimestamp}`).digest("hex")}`,
    contractAddresses: [wrapper],
    startTimestamp: String(startTimestamp),
    durationDays: String(durationDays),
  };
  const signature = await signer.signTypedData(domain, types, message);
  const decrypted = await brokerRelayerPost({
    brokerHttp,
    opId,
    relayerUrl: relayerUrl || net.defaultRelayerUrl,
    pathSuffix: "/v1/user-decrypt",
    body: {
      chainId: net.chainId,
      contractAddress: wrapper,
      userAddress: holder,
      handle: ciphertextHandle,
      signature,
      startTimestamp,
      durationDays,
    },
  });
  const clearAmountAtomic = String(decrypted.clearAmountAtomic ?? decrypted.value ?? "0").trim();
  if (!UINT_RE.test(clearAmountAtomic)) throw new Error("Relayer user-decrypt response missing valid integer amount");
  volatileStorage.setItem(`${network}:${wrapper.toLowerCase()}:${holder.toLowerCase()}`, clearAmountAtomic);
  return {
    network,
    wrapperAddress: wrapper,
    holderAddress: holder,
    ciphertextHandle,
    clearAmountAtomic,
    storageMode: "memory_only",
    revealedAt: new Date().toISOString(),
  };
}

export function prepareWrap({
  network = "sepolia",
  underlyingToken,
  wrapperAddress,
  recipient,
  amountAtomic,
  wrapperVerificationStatus = "verifiedValid",
}) {
  const net = requireNetwork(network, { requireVerified: true, wrapperVerificationStatus, action: "wrap" });
  const token = assertValidAddress(underlyingToken, "underlyingToken");
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const to = assertValidAddress(recipient, "recipient");
  const amount = assertPositiveUint(amountAtomic, "amountAtomic");
  const approveTx = {
    to: token,
    data: `${SELECTORS.erc20Approve}${padAddress32(wrapper)}${padUint256(amount)}`,
    value: "0",
    chainId: net.chainId,
    step: "approve_exact_erc20",
  };
  const wrapTx = {
    to: wrapper,
    data: `${SELECTORS.wrap}${padAddress32(to)}${padUint256(amount)}`,
    value: "0",
    chainId: net.chainId,
    step: "wrap_to_confidential",
  };
  return {
    kind: "makeConfidential",
    network,
    chainId: net.chainId,
    underlyingToken: token,
    wrapperAddress: wrapper,
    recipient: to,
    amountAtomic: amount.toString(),
    transactions: [approveTx, wrapTx],
    preparedTxDigest: sha256Prefixed({ approveTx, wrapTx }),
  };
}

export async function prepareConfidentialTransfer({
  network = "sepolia",
  wrapperAddress,
  sender,
  recipient,
  amountAtomic,
  relayerUrl,
  fheRpcUrl = null,
  wrapperVerificationStatus = "verifiedValid",
  fheEncryptor = null,
  brokerHttp = null,
  opId = null,
}) {
  const net = requireNetwork(network, { requireVerified: true, wrapperVerificationStatus, action: "confidential transfer" });
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const from = assertValidAddress(sender, "sender");
  const to = assertValidAddress(recipient, "recipient");
  const amount = assertPositiveUint(amountAtomic, "amountAtomic", UINT64_MAX);
  const encrypt = await loadFheEncryptor(fheEncryptor, { brokerHttp, opId, fheRpcUrl });
  const enc = await encrypt({
    chainId: net.chainId,
    contractAddress: wrapper,
    userAddress: from,
    amount,
    relayerUrl: relayerUrl || net.defaultRelayerUrl,
  });
  const handle = String(enc?.handle ?? "").trim();
  const inputProof = String(enc?.inputProof ?? "0x").trim();
  if (!BYTES32_RE.test(handle)) throw new Error("TFHE encryptor returned invalid 32-byte ciphertext handle");
  // confidentialTransfer(address to, bytes32 encryptedAmount, bytes inputProof): head = 3 * 32 = 96 (0x60)
  const data = `${SELECTORS.confidentialTransfer}${padAddress32(to)}${handle.slice(2)}${padUint256(96n)}${encodeDynamicBytes(inputProof, "inputProof")}`;
  const tx = { to: wrapper, data, value: "0", chainId: net.chainId, step: "confidential_transfer" };
  return {
    kind: "confidentialTransfer",
    network,
    chainId: net.chainId,
    wrapperAddress: wrapper,
    sender: from,
    recipient: to,
    amountAtomic: amount.toString(),
    ciphertextHandle: handle,
    transaction: tx,
    preparedTxDigest: sha256Prefixed({ tx, handle }),
  };
}

export async function prepareUnwrap({
  network = "sepolia",
  wrapperAddress,
  sender,
  recipient,
  amountAtomic,
  relayerUrl,
  fheRpcUrl = null,
  wrapperVerificationStatus = "verifiedValid",
  fheEncryptor = null,
  brokerHttp = null,
  opId = null,
}) {
  const net = requireNetwork(network, { requireVerified: true, wrapperVerificationStatus, action: "unwrap" });
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const from = assertValidAddress(sender, "sender");
  const to = assertValidAddress(recipient, "recipient");
  const amount = assertPositiveUint(amountAtomic, "amountAtomic", UINT64_MAX);
  const encrypt = await loadFheEncryptor(fheEncryptor, { brokerHttp, opId, fheRpcUrl });
  const enc = await encrypt({
    chainId: net.chainId,
    contractAddress: wrapper,
    userAddress: from,
    amount,
    relayerUrl: relayerUrl || net.defaultRelayerUrl,
  });
  const handle = String(enc?.handle ?? "").trim();
  const inputProof = String(enc?.inputProof ?? "0x").trim();
  if (!BYTES32_RE.test(handle)) throw new Error("TFHE encryptor returned invalid 32-byte unwrap handle");
  const unwrapRequestId = `unwrap_${createHash("sha256").update(`${net.chainId}:${wrapper}:${from}:${handle}`).digest("hex").slice(0, 24)}`;
  // unwrap(address from, address to, bytes32 encryptedAmount, bytes inputProof): head = 4 * 32 = 128 (0x80)
  const data = `${SELECTORS.unwrap}${padAddress32(from)}${padAddress32(to)}${handle.slice(2)}${padUint256(128n)}${encodeDynamicBytes(inputProof, "inputProof")}`;
  const tx = { to: wrapper, data, value: "0", chainId: net.chainId, step: "unwrap_request" };
  return {
    kind: "convertToPublic",
    stage: "claimOrFund",
    network,
    chainId: net.chainId,
    wrapperAddress: wrapper,
    recipient: to,
    amountAtomic: amount.toString(),
    unwrapRequestId,
    burntAmountHandle: handle,
    transaction: tx,
    preparedTxDigest: sha256Prefixed({ tx, unwrapRequestId }),
  };
}

export async function checkAndPrepareFinalizeUnwrap({
  network = "sepolia",
  wrapperAddress,
  burntAmountHandle,
  relayerUrl,
  brokerHttp,
  opId,
}) {
  const net = requireNetwork(network);
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const handle = String(burntAmountHandle ?? "").trim();
  if (!BYTES32_RE.test(handle)) throw new Error("Invalid 32-byte burntAmountHandle");
  const resp = await brokerRelayerPost({
    brokerHttp,
    opId,
    relayerUrl: relayerUrl || net.defaultRelayerUrl,
    pathSuffix: "/v1/public-decrypt",
    body: { chainId: net.chainId, contractAddress: wrapper, handle },
  });
  if (resp.alreadyFinalized === true || resp.errorCode === "UnshieldAlreadyFinalizedError") {
    return { phase: "complete", alreadyFinalized: true, burntAmountHandle: handle, transaction: null, preparedTxDigest: null };
  }
  if (resp.ready !== true) {
    return { phase: "waitingForFinalization", alreadyFinalized: false, burntAmountHandle: handle, transaction: null, preparedTxDigest: null };
  }
  const cleartextAmount = assertPositiveUint(resp.cleartextAmountAtomic, "cleartextAmountAtomic", UINT64_MAX);
  const decryptionProof = String(resp.decryptionProof ?? "0x").trim();
  // finalizeUnwrap(bytes32 burntAmountHandle, uint64 cleartextAmount, bytes decryptionProof): head = 3 * 32 = 96 (0x60)
  const data = `${SELECTORS.finalizeUnwrap}${handle.slice(2)}${padUint256(cleartextAmount)}${padUint256(96n)}${encodeDynamicBytes(decryptionProof, "decryptionProof")}`;
  const tx = { to: wrapper, data, value: "0", chainId: net.chainId, step: "finalize_unwrap" };
  return {
    phase: "readyToFinish",
    stage: "finalPublish",
    alreadyFinalized: false,
    burntAmountHandle: handle,
    cleartextAmountAtomic: cleartextAmount.toString(),
    transaction: tx,
    preparedTxDigest: sha256Prefixed({ tx, handle, cleartextAmount: cleartextAmount.toString() }),
  };
}

export function prepareSetOperator({ network = "sepolia", wrapperAddress, operatorAddress, validUntilUnix }) {
  const net = requireNetwork(network);
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const operator = assertValidAddress(operatorAddress, "operatorAddress");
  const until = BigInt(validUntilUnix ?? 0);
  if (until < 0n || until > 0xffffffffffffn) throw new Error("validUntilUnix must fit in uint48");
  const tx = {
    to: wrapper,
    data: `${SELECTORS.setOperator}${padAddress32(operator)}${padUint256(until)}`,
    value: "0",
    chainId: net.chainId,
    step: until === 0n ? "revoke_operator" : "set_operator",
  };
  return {
    kind: until === 0n ? "revokeOperator" : "setOperator",
    network,
    chainId: net.chainId,
    wrapperAddress: wrapper,
    operatorAddress: operator,
    validUntilUnix: Number(until),
    transaction: tx,
    preparedTxDigest: sha256Prefixed({ tx }),
  };
}

export function prepareDelegatedDecryption({
  network = "sepolia",
  wrapperAddress,
  delegateAddress,
  expirationDateUnix = 0,
  revoke = false,
  aclContractAddress = null,
}) {
  const net = requireNetwork(network);
  const acl = assertValidAddress(aclContractAddress || net.aclContract, "aclContractAddress");
  const wrapper = assertValidAddress(wrapperAddress, "wrapperAddress");
  const delegate = assertValidAddress(delegateAddress, "delegateAddress");
  if (delegate.toLowerCase() === wrapper.toLowerCase()) {
    throw new Error("Delegate address cannot equal the confidential token wrapper contract");
  }
  let data;
  let exp = 0n;
  if (revoke) {
    data = `${SELECTORS.revokeDelegationForUserDecryption}${padAddress32(delegate)}${padAddress32(wrapper)}`;
  } else {
    exp = assertPositiveUint(expirationDateUnix, "expirationDateUnix", UINT64_MAX);
    const nowUnix = BigInt(Math.floor(Date.now() / 1000));
    if (exp <= nowUnix) throw new Error("expirationDateUnix must be strictly in the future");
    data = `${SELECTORS.delegateForUserDecryption}${padAddress32(delegate)}${padAddress32(wrapper)}${padUint256(exp)}`;
  }
  const tx = {
    to: acl,
    data,
    value: "0",
    chainId: net.chainId,
    step: revoke ? "revoke_decryption" : "grant_decryption",
  };
  return {
    kind: revoke ? "revokeDecryption" : "grantDecryption",
    network,
    chainId: net.chainId,
    aclContractAddress: acl,
    wrapperAddress: wrapper,
    delegateAddress: delegate,
    expirationDateUnix: revoke ? 0 : Number(exp),
    transaction: tx,
    preparedTxDigest: sha256Prefixed({ tx }),
  };
}

function startStdioLoop() {
  const volatileStorage = new VolatileMemoryStorage();
  const pendingBroker = new Map();
  const pendingSigner = new Map();
  let nextSubId = 1;

  const sendFrame = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);
  const redact = (raw) => String(raw ?? "").replace(/0x[0-9a-fA-F]{64}/g, "0x<redacted-32b>");

  const brokerHttp = ({ role, opId, method, url, headers = {}, bodyBase64 = null }) =>
    new Promise((resolve, reject) => {
      const id = nextSubId++;
      pendingBroker.set(id, { resolve, reject });
      sendFrame({ type: "broker_http", id, opId, role, method, url, headers, bodyBase64 });
    });

  const signerRequest = ({ opId, action, payload }) =>
    new Promise((resolve, reject) => {
      const id = nextSubId++;
      pendingSigner.set(id, { resolve, reject });
      sendFrame({ type: "signer_request", id, opId, action, payload });
    });

  const teardown = () => {
    volatileStorage.wipe();
    for (const p of pendingBroker.values()) p.reject(new Error("worker_terminated"));
    for (const p of pendingSigner.values()) p.reject(new Error("worker_terminated"));
    pendingBroker.clear();
    pendingSigner.clear();
  };

  process.on("SIGTERM", () => {
    teardown();
    process.exit(0);
  });
  process.on("SIGINT", () => {
    teardown();
    process.exit(0);
  });

  const handleCommand = async (frame) => {
    const id = frame.id;
    const opId = String(frame.opId || `op_${id}`);
    const params = frame.params && typeof frame.params === "object" ? frame.params : {};
    try {
      let ok;
      switch (frame.op) {
        case "sdk_metadata":
          ok = {
            workerVersion: WORKER_VERSION,
            sdkPackage: PINNED_SDK_PACKAGE,
            telemetry: TELEMETRY_MODE,
            storageMode: "memory_only",
            cachedEntries: volatileStorage.size,
            zeroDirectSockets: true,
            zeroPrivateKeysInWorker: true,
          };
          break;
        case "lock_session":
          volatileStorage.wipe();
          ok = { locked: true, cachedEntries: volatileStorage.size };
          break;
        case "verify_wrapper":
          ok = await verifyWrapper({ ...params, brokerHttp, opId });
          break;
        case "reveal_balance":
          ok = await revealBalance({ ...params, brokerHttp, signerRequest, volatileStorage, opId });
          break;
        case "prepare_wrap":
          ok = prepareWrap(params);
          break;
        case "prepare_confidential_transfer":
          ok = await prepareConfidentialTransfer({ ...params, brokerHttp, opId });
          break;
        case "prepare_unwrap":
          ok = await prepareUnwrap({ ...params, brokerHttp, opId });
          break;
        case "check_and_prepare_finalize_unwrap":
          ok = await checkAndPrepareFinalizeUnwrap({ ...params, brokerHttp, opId });
          break;
        case "prepare_set_operator":
          ok = prepareSetOperator(params);
          break;
        case "prepare_delegated_decryption":
          ok = prepareDelegatedDecryption(params);
          break;
        default: {
          const err = new Error(`Unsupported Zama worker op '${frame.op}'`);
          err.code = "unknown_op";
          throw err;
        }
      }
      sendFrame({ type: "reply", id, ok });
    } catch (err) {
      sendFrame({
        type: "reply",
        id,
        error: { code: err?.code || "zama_worker_error", message: redact(err?.message || String(err)) },
      });
    }
  };

  const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  rl.on("line", (rawLine) => {
    const line = rawLine.trim();
    if (!line) return;
    let frame;
    try {
      frame = JSON.parse(line);
    } catch {
      sendFrame({ type: "reply", id: 0, error: { code: "invalid_json", message: "Malformed JSON frame" } });
      return;
    }
    if (frame.type === "broker_http_reply") {
      const p = pendingBroker.get(frame.id);
      if (p) {
        pendingBroker.delete(frame.id);
        frame.error ? p.reject(new Error(frame.error.message || frame.error.code)) : p.resolve(frame.ok);
      }
      return;
    }
    if (frame.type === "signer_reply") {
      const p = pendingSigner.get(frame.id);
      if (p) {
        pendingSigner.delete(frame.id);
        frame.error ? p.reject(new Error(frame.error.message || frame.error.code)) : p.resolve(frame.ok);
      }
      return;
    }
    if (frame.type === "cmd") {
      void handleCommand(frame);
    }
  });
  rl.on("close", () => {
    teardown();
    process.exit(0);
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  startStdioLoop();
}
