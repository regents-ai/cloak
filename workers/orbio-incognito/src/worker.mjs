#!/usr/bin/env node
/**
 * Regents Cloak — Zero-Network Sandboxed Orbio Incognito Worker (`@orbiodotso/incognito@0.1.0-alpha.9`).
 *
 * CRITICAL INVARIANT:
 * `globalThis.fetch` MUST be replaced with `brokerFetch` BEFORE dynamically importing
 * `@orbiodotso/incognito`, because its transitive `@phala/dcap-qvl` dependency captures
 * `globalThis.fetch` at module load time for Intel PCS / Phala PCCS collateral fetches.
 *
 * No OAuth tokens or user secrets are ever passed to this process; the Rust `OrbioNetworkBroker`
 * injects `Authorization: Bearer ...` strictly for `https://api.orbio.so` and strips auth headers
 * on every attestation/collateral host.
 */

import path from 'node:path';
import readline from 'node:readline';
import { pathToFileURL } from 'node:url';

let nextBrokerId = 1;
const pendingBroker = new Map();
const activeControllers = new Map();

function writeMessage(obj) {
  process.stdout.write(`${JSON.stringify(obj)}\n`);
}

function normalizeHeaders(rawHeaders) {
  const out = {};
  if (!rawHeaders) return out;
  if (typeof rawHeaders.forEach === 'function') {
    rawHeaders.forEach((v, k) => { out[String(k).toLowerCase()] = String(v); });
  } else if (Array.isArray(rawHeaders)) {
    for (const [k, v] of rawHeaders) out[String(k).toLowerCase()] = String(v);
  } else if (typeof rawHeaders === 'object') {
    for (const [k, v] of Object.entries(rawHeaders)) {
      if (v !== undefined && v !== null) out[String(k).toLowerCase()] = String(v);
    }
  }
  return out;
}

async function serializeBodyBase64(body) {
  if (body == null) return null;
  if (typeof body === 'string') return Buffer.from(body, 'utf8').toString('base64');
  if (body instanceof Uint8Array) return Buffer.from(body).toString('base64');
  if (body instanceof ArrayBuffer) return Buffer.from(new Uint8Array(body)).toString('base64');
  if (ArrayBuffer.isView(body)) {
    return Buffer.from(body.buffer, body.byteOffset, body.byteLength).toString('base64');
  }
  if (typeof body.arrayBuffer === 'function') {
    const ab = await body.arrayBuffer();
    return Buffer.from(new Uint8Array(ab)).toString('base64');
  }
  return Buffer.from(String(body), 'utf8').toString('base64');
}

/**
 * Stdio JSON-RPC `fetch` implementation installed globally before loading `@orbiodotso/incognito`.
 */
export async function brokerFetch(input, init = {}) {
  const isRequest = typeof Request !== 'undefined' && input instanceof Request;
  const url = typeof input === 'string' ? input : (input instanceof URL ? input.toString() : input.url);
  const method = (init.method ?? (isRequest ? input.method : 'GET')).toUpperCase();
  const headers = {
    ...(isRequest ? normalizeHeaders(input.headers) : {}),
    ...normalizeHeaders(init.headers),
  };
  const bodySource = init.body !== undefined ? init.body : (isRequest ? input : null);
  const bodyBase64 = method === 'GET' || method === 'HEAD' ? null : await serializeBodyBase64(bodySource);

  const signal = init.signal ?? (isRequest ? input.signal : undefined);
  if (signal?.aborted) {
    throw new DOMException('The operation was aborted.', 'AbortError');
  }

  const id = nextBrokerId++;
  return await new Promise((resolve, reject) => {
    const onAbort = () => {
      pendingBroker.delete(id);
      reject(new DOMException('The operation was aborted.', 'AbortError'));
    };
    if (signal) signal.addEventListener('abort', onAbort, { once: true });

    pendingBroker.set(id, {
      resolve: (ok) => {
        if (signal) signal.removeEventListener('abort', onAbort);
        const status = Number(ok.status ?? 200);
        const rawBytes = ok.bodyBase64 ? Buffer.from(ok.bodyBase64, 'base64') : Buffer.alloc(0);
        const respBody = status === 204 || status === 205 || status === 304 ? null : rawBytes;
        resolve(new Response(respBody, { status, headers: ok.headers ?? {} }));
      },
      reject: (err) => {
        if (signal) signal.removeEventListener('abort', onAbort);
        const e = new Error(err?.message ?? 'Orbio broker request failed');
        e.code = err?.code ?? 'orbio_broker_blocked';
        reject(e);
      },
    });

    writeMessage({
      type: 'broker_http',
      id,
      method,
      url,
      headers,
      bodyBase64,
    });
  });
}

// Install global fetch shim BEFORE importing @orbiodotso/incognito or @phala/dcap-qvl.
globalThis.fetch = brokerFetch;

let incognitoModulePromise = null;
const clientsByBase = new Map();

async function getIncognitoModule() {
  if (!incognitoModulePromise) {
    incognitoModulePromise = import('@orbiodotso/incognito');
  }
  return await incognitoModulePromise;
}

async function getClient(baseUrl, sentinelToken) {
  const key = `${baseUrl || 'default'}|${sentinelToken || '__cloak_broker_injected__'}`;
  if (clientsByBase.has(key)) return clientsByBase.get(key);
  const mod = await getIncognitoModule();
  const token = sentinelToken || '__cloak_broker_injected__';
  const client = mod.createIncognitoClient({
    apiKey: async () => token,
    baseURL: baseUrl || mod.DEFAULT_BASE_URL,
    fetch: brokerFetch,
  });
  clientsByBase.set(key, client);
  return client;
}

async function handleCommand(msg) {
  const id = msg.id;
  const op = msg.op;
  const params = msg.params ?? {};

  if (op === 'ping') {
    writeMessage({
      type: 'result',
      id,
      ok: {
        ok: true,
        packageVersion: '0.1.0-alpha.9',
        fetchPatched: globalThis.fetch === brokerFetch,
      },
    });
    return;
  }

  if (op === 'cancel') {
    const targetId = params.targetId;
    const ctrl = activeControllers.get(targetId);
    if (ctrl) ctrl.abort();
    writeMessage({ type: 'result', id, ok: { cancelled: Boolean(ctrl) } });
    return;
  }

  const controller = new AbortController();
  activeControllers.set(id, controller);

  try {
    const client = await getClient(params.baseUrl, params.sentinelToken);
    if (op === 'doctor') {
      const res = await client.doctor({
        provider: params.provider || 'phala',
        model: params.model,
        signal: controller.signal,
      });
      writeMessage({ type: 'result', id, ok: res });
    } else if (op === 'prepare') {
      const res = await client.prepare({
        provider: params.provider || 'phala',
        model: params.model,
        signal: controller.signal,
      });
      writeMessage({ type: 'result', id, ok: res });
    } else if (op === 'private_text') {
      if (typeof params.prompt !== 'string' || !params.prompt.trim()) {
        throw Object.assign(new Error('Incognito requires a non-empty single text prompt.'), {
          code: 'invalid_request',
        });
      }
      const reqOpts = {
        prompt: params.prompt,
        provider: params.provider || 'phala',
        model: params.model,
        signal: controller.signal,
        onStage: (stage) => {
          writeMessage({ type: 'stage', id, stage: String(stage) });
        },
      };
      if (typeof params.maxTokens === 'number' && params.maxTokens > 0) {
        reqOpts.maxTokens = params.maxTokens;
      }
      const res = await client.request(reqOpts);
      writeMessage({ type: 'result', id, ok: res });
    } else {
      throw Object.assign(new Error(`Unknown worker op '${op}'`), { code: 'invalid_arguments' });
    }
  } catch (err) {
    writeMessage({
      type: 'result',
      id,
      error: {
        code: typeof err?.code === 'string' ? err.code : 'worker_error',
        message: err?.message ?? String(err),
      },
    });
  } finally {
    activeControllers.delete(id);
  }
}

export function startWorkerLoop() {
  const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  rl.on('line', (line) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    let msg;
    try {
      msg = JSON.parse(trimmed);
    } catch {
      return;
    }
    if (msg.type === 'broker_http_reply') {
      const entry = pendingBroker.get(msg.id);
      if (!entry) return;
      pendingBroker.delete(msg.id);
      if (msg.error) entry.reject(msg.error);
      else entry.resolve(msg.ok ?? {});
    } else if (msg.type === 'cmd') {
      // Launch asynchronously so incoming broker_http_reply lines are never blocked.
      void handleCommand(msg);
    }
  });
}

const invokedHref = process.argv[1] ? pathToFileURL(path.resolve(process.argv[1])).href : '';
if (import.meta.url === invokedHref) {
  startWorkerLoop();
}
