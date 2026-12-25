// Offline only. No RPC, filesystem, account unlock or agent tools here.
// See upstream dapp/starfish/wallet/starfish-v2-wallet.js (verifyBlocks,
// takeBlocks, depositTuple, proveFitting) at binding.mjs's pinned revision.
import { sponge256 } from './tacit-sha3.mjs';
import { createHash } from 'node:crypto';
import { loadBinding, loadReplay } from './binding.mjs';

export const lander = '0x000000000000001a8f86d612db457d7c0252a282';
export const assets = ['ETH', 'TAC', 'DAI', 'wstETH'];
const relation = '0x43f9d81777712d01fb2f81e718e7633476c3de291f1c563e112e8bd23907519d';
const dai = '0x6b175474e89094c44da98b954eedeac495271d0f';
const wsteth = '0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0';
const boxes = '0x0000000000004a589ba6e2eda4b4f4909bba600c';
const hex = b => '0x' + Buffer.from(b).toString('hex');
const raw = s => Buffer.from(s.slice(2), 'hex');
const word = n => n.toString(16).padStart(64, '0');
const max = (1n << 64n) - 1n;
function requireThat(ok, error) { if (!ok) throw new Error(error); }
function address(s) {
  if (typeof s !== 'string' || !/^0x[0-9a-fA-F]{40}$/.test(s) || BigInt(s) === 0n) return false;
  const body = s.slice(2);
  if (body === body.toLowerCase() || body === body.toUpperCase()) return true;
  const digest = hex(sponge256(Buffer.from(body.toLowerCase()), 0x01)).slice(2);
  return [...body].every((c,i) => c === (parseInt(digest[i],16) >= 8 ? c.toUpperCase() : c.toLowerCase()));
}
function hash(...parts) {
  const h = createHash('sha256');
  for (const part of parts) h.update(part);
  return h.digest();
}
function digest(tag, count, items) {
  const head = Buffer.alloc(9);
  head[0] = tag;
  head.writeBigUInt64BE(BigInt(count), 1);
  return hash('tacit-v2-list', head, items);
}
function checkLists(b) {
  const { pv, leaves, memos, nullifiers, deposits } = b;
  const n = leaves.length / 32;
  requireThat(pv.length === 576 && Number.isInteger(n) && memos.length === 1152 * n &&
    nullifiers.length % 32 === 0 && deposits.length % 128 === 0, 'Malformed published lists.');
  const outputs = Buffer.alloc(n * 64);
  for (let i = 0; i < n; i++) {
    outputs.set(leaves.subarray(32*i, 32*i+32), 64*i);
    outputs.set(hash('tacit-v2-memo', memos.subarray(1152*i, 1152*i+1152)), 64*i+32);
  }
  for (const [i, expected] of [
    [4, digest(1, n, outputs)], [5, digest(2, nullifiers.length / 32, nullifiers)],
    [7, digest(4, deposits.length / 128, deposits)], [9, raw(relation)],
  ]) requireThat(expected.equals(pv.subarray(i*32, i*32+32)), 'Starfish list or relation mismatch.');
}

// Call once per process. An exception during replay invalidates the whole session.
// The caller independently establishes the snapshot digest before opening a root.
export async function openWallet(root, snapshot = null) {
  const [sdk, lib] = await Promise.all([loadBinding(), loadReplay()]);
  requireThat(root instanceof Uint8Array && root.length === 32 && root.some(Boolean), 'Expected a V2 root.');
  const replay = new lib.Replay({ chainId: 1, landing: lander });
  const tokens = snapshot ? [snapshot.tac, snapshot.switchedTac] : [];
  if (snapshot) {
    requireThat(snapshot.chainId === 1 && snapshot.lander === lander && tokens.every(address) &&
      typeof snapshot.frozen === 'boolean' && typeof snapshot.retired === 'boolean' &&
      Array.isArray(snapshot.logs) && snapshot.height === snapshot.logs.length &&
      snapshot.height <= 100000 && /^0x[0-9a-f]{64}$/.test(snapshot.state),
      'Wrong deployment, invalid checkpoint or missing Starfish history.');
  }
  const seed = sdk.seedFromRoot(root);
  let wallet;
  try {
    // Empty token slots are for address-only mode. No box operations are exposed.
    wallet = new sdk.Wallet(seed, 1n, raw(lander), ...[0,1].map(i => snapshot ? raw(tokens[i]) : new Uint8Array(20)),
      raw(dai), raw(wsteth), raw(boxes), new Uint8Array(32));
  } finally { seed.fill(0); }
  try {
    for (const log of snapshot?.logs ?? []) {
      requireThat(log.address?.toLowerCase() === lander && !log.removed &&
        Array.isArray(log.topics) && log.topics.length === 2 &&
        log.topics[0] === lib.PUBLISHED_TOPIC && log.topics[1] === '0x' + word(replay.height + 1) &&
        typeof log.data === 'string' && log.data.length <= 2_097_152, 'Unexpected or missing Published log.');
      const block = lib.decodePublished(log);
      checkLists(block);
      replay.apply(block);
      wallet.scan(block.leaves, block.memos, block.nullifiers, block.deposits, block.pv.slice(96, 128));
    }
    if (snapshot) requireThat(snapshot.state === hex(replay.digest()) && wallet.height() === BigInt(snapshot.height),
      'Replayed history does not match the checkpoint.');
    return { wallet, replay, sdk, snapshot };
  } catch (error) { wallet.free(); throw error; }
}

function termsFor({ sdk, replay }, id) {
  const pool = Buffer.from(replay.pools);
  const offset = (id - 1) * 16;
  return new sdk.AssetTerms(id, pool.readBigUInt64BE(offset), pool.readBigUInt64BE(offset+8));
}
export function walletView(session) {
  const { wallet, snapshot } = session;
  const result = { schema: 'cloak.starfish.view.v1', chainId: 1, lander,
    address: wallet.address(), fingerprint: wallet.shortAddress() };
  if (!snapshot) return result;
  const notes = JSON.parse(wallet.notes());
  const balances = assets.map((asset, i) => {
    const live = notes.filter(n => n.asset === i+1 && n.spent == null && BigInt(n.value) > 0n);
    const shares = BigInt(wallet.balance(i+1));
    requireThat(live.reduce((sum,n) => sum+BigInt(n.value), 0n) === shares && shares <= max,
      'Unspent notes do not reconcile.');
    const terms = termsFor(session, i+1);
    try {
      return { asset, shares: String(shares), unspent: live.length,
        exitUnits: snapshot.frozen ? null : String(terms.paidOut(shares)) };
    } finally { terms.free(); }
  });
  return { ...result, height: snapshot.height, state: snapshot.state, frozen: snapshot.frozen, balances };
}

function units(s) {
  requireThat(typeof s === 'string' && /^(0|[1-9][0-9]{0,11})(\.[0-9]{1,8})?$/.test(s), 'Invalid decimal amount.');
  const [integer, fraction = ''] = s.split('.');
  const n = BigInt(integer + fraction.padEnd(8, '0'));
  requireThat(n > 0n && n <= max, 'Amount is outside the Starfish range.');
  return n;
}
function payable(snapshot, dest) {
  requireThat(address(dest) && ![lander, boxes, dai, wsteth, snapshot.tac, snapshot.switchedTac]
    .some(s => s.toLowerCase() === dest.toLowerCase()), 'Invalid public payout or refund address.');
}
export function parseProposal(text) {
  const p = JSON.parse(text);
  const { action, asset, amount, recipient } = p;
  const fields = action === 'emergencyExit' ? {action} : action === 'deposit'
    ? {action, asset, amount} : {action, asset, amount, recipient};
  requireThat(JSON.stringify(fields) === text.trim(), 'Use the unmodified, compact Cloak proposal.');
  if (action === 'emergencyExit') return fields;
  requireThat(['deposit','send','withdraw'].includes(action) && assets.includes(asset), 'Unsupported action or asset.');
  units(amount);
  if (action === 'send') requireThat(typeof recipient === 'string' && /^tacit2:02[0-9a-f]{2506}$/.test(recipient),
    'Use a full Starfish Beta address.');
  if (action === 'withdraw') requireThat(address(recipient), 'Missing withdrawal destination.');
  return fields;
}

// Build the precise terms before prompting the person. No proof exists until
// approve returns true. The resulting payload is spend authority, never a draft.
export async function prepare(session, text, refund, approve) {
  const p = parseProposal(text);
  const { snapshot, wallet, sdk, replay } = session;
  requireThat(snapshot && !snapshot.frozen && p.action !== 'emergencyExit', 'Use frozen-chain recovery.');
  const id = assets.indexOf(p.asset)+1;
  const amount = units(p.amount);
  const deposit = p.action === 'deposit';
  const to = deposit ? refund : p.recipient;
  if (p.action === 'send') {
    const a = Buffer.from(to.slice(7), 'hex');
    requireThat(hash('tacit-v2-address', replay.chain, a.subarray(0,-4)).subarray(0,4).equals(a.subarray(-4)),
      'Not a valid Beta recipient.');
  } else payable(snapshot, to);
  const terms = termsFor(session, id);
  try {
    const shares = deposit ? terms.bought(amount, 25n) : amount;
    const fee = deposit ? 0n : terms.leastFee();
    requireThat(shares > 0n && shares + fee <= max, 'Invalid share count.');
    if (deposit) {
      const cap = snapshot.caps?.[id-1];
      requireThat(!snapshot.retired && typeof cap === 'string' && /^[0-9]{1,20}$/.test(cap) &&
        BigInt(cap) <= max && Buffer.from(replay.pools).readBigUInt64BE(16*(id-1))+amount <= BigInt(cap),
        'Deposit cap unavailable, exceeded or deployment retired.');
    } else {
      requireThat(shares + fee <= BigInt(wallet.balance(id)), 'Insufficient shares including fee.');
    }
    const payout = terms.paidOut(shares);
    requireThat(deposit || fee * 100n <= shares * 5n, 'Minimum spend fee exceeds 5% of the shares.');
    requireThat(p.action !== 'withdraw' || payout > 0n, 'Withdrawal would pay zero.');
    const review = { chainId: 1, lander, state: snapshot.state, height: snapshot.height,
      wallet: wallet.shortAddress(), ...p, shares: String(shares), feeShares: String(fee),
      ...(p.action === 'send' ? { recipientFingerprint: sdk.shortAddressOf(to) }
        : deposit ? { refund: to, depositUnits: String(amount), roomBps: 25 }
          : { payoutUnits: String(payout) }) };
    requireThat(await approve(Object.freeze(review)) === true, 'Cancelled. No proof was made.');
    for (let attempt=0; attempt<3; attempt++) {
      const spent = deposit ? wallet.deposit(terms, shares, amount, fee, raw(to))
        : p.action === 'send' ? wallet.send(terms, to, shares, fee) : wallet.exit(terms, raw(to), shares, fee);
      try {
        const payload = spent.payload();
        if (payload.length > 126976) continue;
        const body = hex(spent.body());
        const result = { review, body, payload: hex(payload) };
        if (deposit) {
          requireThat(spent.depositShares() === shares && spent.depositAmount() === amount, 'Deposit terms changed.');
          result.deposit = { chainId: 1, to: lander, value: String(id === 1 ? amount * 10000000000n : 0n),
            data: '0xc86a63b1' + word(id) + word(shares) + word(amount) + body.slice(2) + to.slice(2).padStart(64,'0') };
        }
        return result;
      } finally { spent.free(); }
    }
    throw new Error('Proof exceeded the Starfish queue size limit. Nothing was sent.');
  } finally { terms.free(); }
}
