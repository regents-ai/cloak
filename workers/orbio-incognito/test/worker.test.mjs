import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WORKER_SCRIPT = path.resolve(__dirname, '../src/worker.mjs');

function spawnWorker() {
  const child = spawn(process.execPath, [WORKER_SCRIPT], {
    stdio: ['pipe', 'pipe', 'pipe'],
    env: { PATH: process.env.PATH ?? '', NODE_NO_WARNINGS: '1' },
  });
  const rl = readline.createInterface({ input: child.stdout, crlfDelay: Infinity });
  const queue = [];
  const waiters = [];
  rl.on('line', (line) => {
    const msg = JSON.parse(line);
    if (waiters.length > 0) waiters.shift()(msg);
    else queue.push(msg);
  });
  const nextMsg = () => new Promise((resolve) => {
    if (queue.length > 0) resolve(queue.shift());
    else waiters.push(resolve);
  });
  const send = (obj) => child.stdin.write(`${JSON.stringify(obj)}\n`);
  return { child, nextMsg, send };
}

test('worker patches globalThis.fetch before loading incognito and responds to ping', async () => {
  const { child, nextMsg, send } = spawnWorker();
  try {
    send({ type: 'cmd', id: 1, op: 'ping', params: {} });
    const res = await nextMsg();
    assert.equal(res.type, 'result');
    assert.equal(res.id, 1);
    assert.equal(res.ok.ok, true);
    assert.equal(res.ok.packageVersion, '0.1.0-alpha.9');
    assert.equal(res.ok.fetchPatched, true);
  } finally {
    child.kill();
  }
});

test('worker rejects empty prompt fail-closed before making any broker HTTP call', async () => {
  const { child, nextMsg, send } = spawnWorker();
  try {
    send({
      type: 'cmd',
      id: 2,
      op: 'private_text',
      params: { provider: 'phala', model: 'deepseek/deepseek-v3.2', prompt: '   ' },
    });
    const res = await nextMsg();
    assert.equal(res.type, 'result');
    assert.equal(res.id, 2);
    assert.equal(res.error.code, 'invalid_request');
  } finally {
    child.kill();
  }
});

test('worker routes all outbound HTTP through broker_http without real OAuth credentials', async () => {
  const { child, nextMsg, send } = spawnWorker();
  try {
    send({
      type: 'cmd',
      id: 3,
      op: 'doctor',
      params: {
        provider: 'phala',
        model: 'deepseek/deepseek-v3.2',
        sentinelToken: '__cloak_broker_injected__',
      },
    });
    // First outbound call from doctor() must arrive as a broker_http IPC message.
    const msg = await nextMsg();
    assert.equal(msg.type, 'broker_http');
    assert.ok(typeof msg.url === 'string' && msg.url.startsWith('https://'));
    // Ensure no real bearer token leaked into the worker headers.
    const authHeader = msg.headers?.authorization ?? '';
    assert.ok(
      authHeader === '' || authHeader === 'Bearer __cloak_broker_injected__',
      `unexpected auth header in worker: ${authHeader}`,
    );

    // Reply with broker error to verify worker propagates failure cleanly without crashing.
    send({
      type: 'broker_http_reply',
      id: msg.id,
      error: { code: 'orbio_broker_blocked', message: 'simulated broker denial' },
    });
    let finalMsg = await nextMsg();
    while (finalMsg.type === 'broker_http') {
      send({
        type: 'broker_http_reply',
        id: finalMsg.id,
        error: { code: 'orbio_broker_blocked', message: 'simulated broker denial' },
      });
      finalMsg = await nextMsg();
    }
    assert.equal(finalMsg.type, 'result');
    assert.equal(finalMsg.id, 3);
    assert.ok(finalMsg.error || finalMsg.ok);
  } finally {
    child.kill();
  }
});

test('worker honors custom baseUrl (passed as baseURL to SDK) and pathToFileURL entrypoint', async () => {
  const { child, nextMsg, send } = spawnWorker();
  try {
    send({
      type: 'cmd',
      id: 4,
      op: 'doctor',
      params: {
        baseUrl: 'https://custom.orbio.test/api/v1',
        provider: 'orbio-private',
        model: 'orbio/deepseek-v4.1-flash-uncensored',
        sentinelToken: '__cloak_broker_injected__',
      },
    });
    const msg = await nextMsg();
    assert.equal(msg.type, 'broker_http');
    assert.ok(
      msg.url.startsWith('https://custom.orbio.test/api/v1/incognito/orbio/attestation?'),
      `expected custom baseURL to be honored, got: ${msg.url}`,
    );
    send({
      type: 'broker_http_reply',
      id: msg.id,
      error: { code: 'orbio_broker_blocked', message: 'stop test' },
    });
    const finalMsg = await nextMsg();
    assert.equal(finalMsg.type, 'result');
    assert.equal(finalMsg.id, 4);
  } finally {
    child.kill();
  }
});
