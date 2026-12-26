// Offline preparation for the pinned Starfish beta. The worker checks the human's
// independent snapshot digest before entering here. No RPC, signing or key reveal.
import { createHash } from 'node:crypto';
import { lander } from './wallet.mjs';

const revealDelay = 3_600;
const bindingDelay = 86_400;
const witnessBytes = 32 * 3 + 8 + 32 * 32;
const hex = bytes => '0x' + Buffer.from(bytes).toString('hex');
const bytes = text => Buffer.from(text.slice(2), 'hex');
const word = n => n.toString(16).padStart(64, '0');
const call = data => ({ chainId: 1, to: lander, value: '0', data });

function check(ok, message) {
  if (!ok) throw new Error(message);
}

function fields(record, keys) {
  check(record && typeof record === 'object' && !Array.isArray(record)
    && Object.keys(record).length === keys.length && keys.every(k => Object.hasOwn(record, k)),
    'Invalid Starfish recovery evidence.');
}

function timestamp(n) {
  // TacitBlocksV2.Binding records both times in uint40 seconds.
  return Number.isSafeInteger(n) && n > 0 && n < 2 ** 40;
}

function frozenState(wallet, replay, evidence) {
  check(evidence.frozen === true, 'Recovery requires a frozen Starfish chain.');
  check(Number.isSafeInteger(evidence.height) && evidence.height >= 0
    && replay.height === evidence.height && !replay.refused && wallet.height() === BigInt(evidence.height),
    'Scan the complete frozen chain before recovery.');
  const state = replay.stateBytes();
  const digest = createHash('sha256').update('tacit-v2-state').update(state).digest();
  const chain = createHash('sha256').update('tacit-v2-chain').update(word(1), 'hex').update(bytes(lander)).digest();
  check(state.length === 2264 && chain.equals(replay.chain) && digest.equals(replay.last)
    && hex(digest) === evidence.state, 'Recovery state differs from the frozen checkpoint.');
  return state;
}

function commitFor(wallet, destination) {
  // The pinned SDK also refuses the deployment's token and contract addresses.
  const calls = JSON.parse(wallet.exodusCommitCalls(bytes(destination), new Uint8Array()));
  check(calls.length === 1 && calls[0].chainId === 1 && calls[0].to === lander
    && /^0xf14fcbc8[0-9a-f]{64}$/.test(calls[0].data), 'Invalid Starfish recovery commitment.');
  return calls[0].data;
}

function withdrawalPlan(destination, owed) {
  check(Array.isArray(owed) && owed.length === 4, 'Read credits for all four assets.');
  const calls = [];
  for (const [index, amount] of owed.entries()) {
    check(typeof amount === 'string' && /^(0|[1-9][0-9]{0,77})$/.test(amount)
      && BigInt(amount) < 2n ** 256n, 'Invalid recovery credit.');
    if (amount !== '0') calls.push(call('0x1b258d50' + word(index + 1) + destination.slice(2).padStart(64, '0')));
  }
  return { stage: calls.length ? 'withdraw' : 'noCredits', destination, calls };
}

function exitPlan(wallet, replay, state, binding, destination) {
  const nullifiers = wallet.exodusNullifiers();
  const notes = JSON.parse(wallet.notes()).filter(n => n.value !== '0');
  check(nullifiers.length === 32 * notes.length, 'Incomplete wallet note list.');
  const witnesses = [];
  for (const [i, note] of notes.entries()) {
    const nf = nullifiers.subarray(i * 32, i * 32 + 32);
    const spent = replay.spent(nf);
    check(spent === (note.spent !== null), 'Wallet and frozen tree disagree about a spend.');
    if (spent) continue;
    const witness = replay.witness(nf);
    check(witness?.length === witnessBytes && Buffer.from(witness.subarray(0, 32)).equals(nf),
      'Missing frozen-tree witness.');
    witnesses.push(witness);
  }
  const raw = JSON.parse(wallet.exodusExitCalls(state, Buffer.concat(witnesses), bytes(binding.to), bytes(destination)));
  // The SDK skips invalid witnesses. Require exact coverage before any openings
  // leave this process, including across the five-note calldata boundary.
  const unspent = notes.filter(n => n.spent === null);
  check(Array.isArray(raw) && raw.length === Math.ceil(unspent.length / 5), 'Incomplete recovery exit list.');
  const calls = raw.map((data, i) => {
    const batch = unspent.slice(i * 5, i * 5 + 5);
    const header = '0x28d69d47' + binding.owner.slice(2) + word(64) + word(batch.length);
    check(typeof data === 'string' && data.startsWith(header)
      && data.length === header.length + batch.length * 76 * 64, 'Incomplete recovery exit batch.');
    for (const [j, note] of batch.entries()) {
      const at = header.length + j * 76 * 64;
      check(data.slice(at, at + 64) === word(note.asset)
        && data.slice(at + 7 * 64, at + 9 * 64) === word(BigInt(note.value)) + word(note.position),
        'Exit differs from the scanned notes.');
    }
    return call(data);
  });
  return { stage: calls.length ? 'exit' : 'noUnspentNotes', destination, calls };
}

export function prepareRecovery({ wallet, replay, destination, evidence }) {
  const keys = ['frozen', 'height', 'state', 'timestamp', 'destination', 'commit', 'binding'];
  if (evidence && Object.hasOwn(evidence, 'owed')) keys.push('owed');
  fields(evidence, keys);
  check(typeof destination === 'string' && /^0x[0-9a-f]{40}$/.test(destination)
    && destination === evidence.destination, 'Confirm the original recovery address.');
  const state = frozenState(wallet, replay, evidence);
  const data = commitFor(wallet, destination);
  const { commit, binding, timestamp: now } = evidence;
  check(timestamp(now), 'Invalid recovery checkpoint time.');
  if (commit === null) {
    check(binding === null && !Object.hasOwn(evidence, 'owed'), 'Missing recovery commitment.');
    const hasNotes = JSON.parse(wallet.notes()).some(n => n.spent === null && n.value !== '0');
    if (!hasNotes) return { stage: 'noUnspentNotes', destination, calls: [] };
    return { stage: 'commit', destination, calls: [call(data)] };
  }
  fields(commit, ['hash', 'committedAt']);
  check(commit.hash === '0x' + data.slice(10) && timestamp(commit.committedAt)
    && commit.committedAt <= now, 'Commitment does not match the wallet, address or checkpoint.');
  const bindAt = commit.committedAt + revealDelay;
  if (binding === null) {
    check(!Object.hasOwn(evidence, 'owed'), 'Missing recovery binding.');
    // Binding discloses two keys. Even a forged snapshot must never elicit them.
    return { stage: now < bindAt ? 'waitForBind' : 'bindExternally', destination, bindAt, calls: [] };
  }
  fields(binding, ['owner', 'to', 'committedAt', 'boundAt']);
  // keys.rs encodes the public owner directly after address version 02.
  const address = wallet.address();
  check(/^tacit2:02[0-9a-f]{2506}$/.test(address) && binding.owner === '0x' + address.slice(9, 73)
    && binding.to === destination && binding.committedAt === commit.committedAt,
    'Binding does not match the wallet, address or commitment.');
  check(timestamp(binding.boundAt) && binding.boundAt >= bindAt && binding.boundAt <= now,
    'Invalid binding time.');
  const exitAt = binding.boundAt + bindingDelay;
  if (now < exitAt) return { stage: 'waitForExit', destination, exitAt, calls: [] };
  if (Object.hasOwn(evidence, 'owed')) return withdrawalPlan(destination, evidence.owed);
  return exitPlan(wallet, replay, state, binding, destination);
}
