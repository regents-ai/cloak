import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { after, before, test } from 'node:test';
import { loadBinding, loadReplay } from './binding.mjs';
import { prepareRecovery } from './recovery.mjs';

const sdk = await loadBinding();
const { Replay, elements, digestBytes, compress, h64 } = await loadReplay();
const deployment = { chainId: 1, landing: '0x000000000000001a8f86d612db457d7c0252a282' };
const hex = bytes => '0x' + Buffer.from(bytes).toString('hex');
const bytes = text => Buffer.from(text.slice(2), 'hex');
const word = n => Buffer.from(n.toString(16).padStart(64, '0'), 'hex');
const address = n => Buffer.alloc(20, n);
const destination = hex(address(7));
const amount = 100_000_000n;
const committedAt = 1_800_000_000;
const boundAt = committedAt + 3600;
const exitAt = boundAt + 86400;

function restoredWallet(seed = 42) {
  const wallet = new sdk.Wallet(sdk.seedFromRoot(Buffer.alloc(32, seed)), 1n, bytes(deployment.landing),
    address(1), address(2), address(3), address(4), address(5), Buffer.alloc(32, 6));
  wallet.exodusBindCall = () => assert.fail('The offline worker must never construct a bind.');
  return wallet;
}

// Extract the published fields from actual WASM proofs. See forced_parts in block/src/lib.rs.
function published(spend) {
  const payload = Buffer.from(spend.payload());
  spend.free();
  const deposit = payload[64] & 1;
  const start = 65 + (deposit ? 48 : 0);
  const field = i => payload.subarray(start + 32 * i, start + 32 * (i + 1));
  const proof = start + 32 * 10;
  const memos = proof + 4 + payload.readUInt32BE(proof);
  const nullifiers = [field(3), field(4)].filter(nf => nf.some(Boolean));
  if (deposit) nullifiers.push(createHash('sha256').update('tacit-v2-deposit-nf').update(field(1)).digest());
  return {
    leaves: Buffer.concat([field(5), field(6)]),
    memos: payload.subarray(memos, memos + 2 * 1152),
    nullifiers: Buffer.concat(nullifiers),
    deposits: deposit ? Buffer.concat([field(2), field(7), field(1), word(amount)]) : Buffer.alloc(0),
  };
}

// Synthetic block envelopes, no network, leader, or on-chain settlement. Build the
// public roots with one JS tree, then replay both blocks into a fresh JS + WASM pair.
function block(builder, spends, pools) {
  const list = key => Buffer.concat(spends.map(s => s[key]));
  const leaves = list('leaves'), nullifiers = list('nullifiers');
  const pv = Buffer.alloc(18 * 32);
  pv.set(builder.digest());
  builder.notes.append(Array.from({ length: leaves.length / 32 }, (_, i) => elements(leaves, 32 * i)));
  const root = digestBytes(builder.notes.root);
  builder.remember(root);
  for (let i = 0; i < nullifiers.length; i += 32) builder.nf.insert(nullifiers.subarray(i, i + 32));
  const poolBytes = Buffer.alloc(64);
  pools.forEach((n, i) => poolBytes.writeBigUInt64BE(n, i * 8));
  builder.pools.set(poolBytes);
  pv.set(builder.digest(), 32);
  pv.set(root, 3 * 32);
  pv.set(poolBytes, 13 * 32);
  return { height: ++builder.height, pv, leaves, nullifiers, memos: list('memos'), deposits: list('deposits'), root };
}

function scan(wallet, b) {
  return wallet.scan(b.leaves, b.memos, b.nullifiers, b.deposits, b.root);
}

const wallet = restoredWallet();
const replay = new Replay(deployment);
const commit = { hash: '0x4ffd67afbae1a15abf48c8adb0b1b2ee848be5b5878f2e3dc69c3c848108b53c', committedAt };
const binding = { owner: '0x' + wallet.address().slice(9, 73), to: destination, committedAt, boundAt };
function plan(changes = {}, context = {}) {
  const evidence = { height: 2, frozen: true, state: hex(replay.last), timestamp: exitAt,
    destination, commit, binding, ...changes };
  return prepareRecovery({ wallet, replay, destination, evidence, ...context });
}

before(() => {
  const origin = restoredWallet();
  const builder = new Replay(deployment);
  const deposits = [1, 2, 3, 4, 1, 2, 3].map(id => {
    const terms = new sdk.AssetTerms(id, 0n, 0n);
    const result = published(origin.deposit(terms, amount, amount, 0n, bytes(destination)));
    terms.free();
    return result;
  });
  const pools = [2n, 2n, 2n, 2n, 2n, 2n, 1n, 1n].map(n => n * amount);
  const first = block(builder, deposits, pools);
  assert.equal(scan(origin, first), 14);
  const eth = new sdk.AssetTerms(1, 2n * amount, 2n * amount);
  const shares = amount - eth.leastFee();
  const ordinaryExit = published(origin.exit(eth, bytes(destination), shares, eth.leastFee()));
  pools[0] -= eth.paidOut(shares);
  pools[1] -= amount;
  const second = block(builder, [ordinaryExit], pools);
  eth.free();
  origin.free();
  for (const b of [first, second]) {
    replay.apply(b);
    scan(wallet, b);
  }
  assert.equal(wallet.balance(1), amount.toString());
});
after(() => wallet.free());

test('commit uses the pinned deployment, human destination and exact WASM commitment', () => {
  const result = plan({ commit: null, binding: null });
  assert.deepEqual(result, { stage: 'commit', destination, calls: [{
    chainId: 1, to: deployment.landing, value: '0', data: '0xf14fcbc8' + commit.hash.slice(2),
  }] });
  assert.equal(result.calls[0].data, hex(wallet.exodusCommitCall(bytes(destination))));
});

test('a new block checkpoint moves through both delays without ever building bind calldata', () => {
  for (const [timestamp, stage] of [[committedAt, 'waitForBind'], [boundAt - 1, 'waitForBind'], [boundAt, 'bindExternally']]) {
    assert.deepEqual(plan({ binding: null, timestamp }), { stage, destination, bindAt: boundAt, calls: [] });
  }
  assert.deepEqual(plan({ timestamp: exitAt - 1 }), { stage: 'waitForExit', destination, exitAt, calls: [] });
});

// Check the ABI against the frozen roots independently of the WASM exit encoder.
function verifyNote(words, owner, note) {
  const number = i => Number(BigInt(hex(words[i])));
  const limbs = [0, 16, 32, 48].map(shift => Number(BigInt(note.value) >> BigInt(shift) & 65535n));
  const salted = compress(owner, [number(4), number(5), number(6), 5, 0, 0, 0, 0]);
  let leaf = compress(salted, [number(1), number(2), number(3), note.asset, ...limbs]);
  assert.equal(hex(digestBytes(leaf)), note.leaf);
  assert.equal(number(0), note.asset);
  assert.equal(number(7), Number(note.value));
  assert.equal(number(8), note.position);
  let low = h64(words[41], words[42]);
  for (let d = 0; d < 32; d++) {
    const sibling = elements(words[9 + d]);
    leaf = note.position >>> d & 1 ? compress(sibling, leaf) : compress(leaf, sibling);
    low = number(43) >>> d & 1 ? h64(words[44 + d], low) : h64(low, words[44 + d]);
  }
  assert.deepEqual(leaf, replay.notes.root);
  assert.deepEqual(low, replay.nf.root());
}

test('the real SDK recovers all four assets in batches of five, excluding zero and spent notes', () => {
  const result = plan();
  assert.equal(result.stage, 'exit');
  assert.equal(result.calls.length, 2);
  const notes = JSON.parse(wallet.notes()).filter(n => n.spent === null && n.value !== '0');
  assert.deepEqual(notes.map(n => n.asset), [2, 3, 4, 1, 2, 3]);
  for (const [i, tx] of result.calls.entries()) {
    assert.equal(tx.chainId, 1);
    assert.equal(tx.to, deployment.landing);
    assert.equal(tx.value, '0');
    assert.equal(tx.data.slice(0, 10), '0x28d69d47');
    const data = bytes(tx.data).subarray(4);
    const words = Array.from({ length: data.length / 32 }, (_, j) => data.subarray(j * 32, j * 32 + 32));
    assert.equal(hex(words[0]), binding.owner);
    assert.deepEqual(words[1], word(64));
    const count = i === 0 ? 5 : 1;
    assert.deepEqual(words[2], word(count));
    assert.equal(words.length, 3 + 76 * count);
    for (let j = 0; j < count; j++) verifyNote(words.slice(3 + 76 * j), elements(words[0]), notes.shift());
  }
  assert.equal(notes.length, 0);
  assert.deepEqual(plan(), result, 'restarting preparation changes no wallet state');
});

test('only confirmed nonzero credits prepare withdrawals to the bound destination', () => {
  const owed = ['0', '1', '0', '9007199254740993'];
  const result = plan({ owed });
  assert.equal(result.stage, 'withdraw');
  assert.deepEqual(result.calls.map(c => c.data), [2, 4].map(id =>
    '0x1b258d50' + word(id).toString('hex') + word(BigInt(destination)).toString('hex')));
  assert.deepEqual(plan({ owed: Array(4).fill('0') }), { stage: 'noCredits', destination, calls: [] });
  for (const bad of [null, [], [0, '1', '0', '0'], ['0', '-1', '0', '0'], ['0', '0', '0', (2n ** 256n).toString()]]) {
    assert.throws(() => plan({ owed: bad }));
  }
});

test('malformed, unconfirmed or conflicting readings cannot release openings', () => {
  const other = hex(address(8));
  for (const change of [
    { height: 1 }, { state: hex(word(1)) }, { frozen: false }, { frozen: 'true' }, { timestamp: '123' },
    { timestamp: boundAt - 1 }, { destination: other }, { commit: null }, { binding: undefined },
    { commit: { ...commit, hash: hex(word(8)) } }, { commit: { ...commit, committedAt: 0 } },
    { binding: { ...binding, owner: hex(word(0)) } }, { binding: { ...binding, to: other } },
    { binding: { ...binding, committedAt: committedAt - 1 } }, { binding: { ...binding, boundAt: boundAt - 1 } },
    { binding: { ...binding, bindKey: 'unexpected' } }, { bind: true }, { binding: null, owed: [] },
  ]) assert.throws(() => plan(change));
  assert.throws(() => plan({ destination: other }, { destination: other }), /Commitment/);
  for (const addr of [0, 1, 2, 3, 4, 5].map(n => hex(address(n))).concat([deployment.landing, '0x1'])) {
    assert.throws(() => plan({ destination: addr, commit: null, binding: null }, { destination: addr }));
  }
});

test('wrong deployment, partial scan and lost witnesses fail closed', () => {
  const fresh = restoredWallet();
  const genesis = new Replay(deployment);
  assert.throws(() => plan({}, { wallet: fresh }), /Scan/);
  const empty = { height: 0, state: hex(genesis.last), binding: null, commit: null };
  assert.equal(plan(empty, { wallet: fresh, replay: genesis }).stage, 'noUnspentNotes');
  const foreign = new Replay({ ...deployment, chainId: 2 });
  assert.throws(() => plan({ ...empty, state: hex(foreign.last) }, { wallet: fresh, replay: foreign }), /state/);
  fresh.free();
  const broken = Object.create(replay);
  broken.witness = () => null;
  assert.throws(() => plan({}, { replay: broken }), /witness/);
  broken.witness = nf => {
    const proof = replay.witness(nf);
    proof[110] ^= 1;
    return proof;
  };
  assert.throws(() => plan({}, { replay: broken }), /Incomplete/);
});
