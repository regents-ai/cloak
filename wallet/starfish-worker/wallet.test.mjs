import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { loadReplay } from './binding.mjs';
import { openWallet, prepare, parseProposal, walletView, lander } from './wallet.mjs';

const lib = await loadReplay();
const alice = Buffer.alloc(32, 7);
const bob = Buffer.alloc(32, 8);
const refund = '0x' + '44'.repeat(20);
const deposit = '{"action":"deposit","asset":"ETH","amount":"1"}';
const yes = () => true;
const hex = b => '0x' + Buffer.from(b).toString('hex');
const word = v => Buffer.from(BigInt(v).toString(16).padStart(64,'0'), 'hex');
const hash = (...parts) => createHash('sha256').update(Buffer.concat(parts.map(p => Buffer.from(p)))).digest();
const digest = (tag,count,data) => hash('tacit-v2-list',[tag],word(count).subarray(24),data);
const fresh = () => new lib.Replay({chainId:1,landing:lander});
const genesis = () => ({ chainId:1, lander, state:hex(fresh().digest()), height:0, logs:[],
  tac:'0x'+'11'.repeat(20), switchedTac:'0x'+'22'.repeat(20), frozen:false,retired:false,caps:['1000000000'] });

// Test-only Published event encoder. Reuse real proven outputs and memos from
// forced_payload, but simulate the Ethereum event and pool transition locally.
function landed(snapshot, result) {
  const b = Buffer.from(result.payload.slice(2),'hex');
  const off = result.deposit ? 113 : 65;
  const pub = i => b.subarray(off+32*i,off+32*i+32);
  const leaves = Buffer.concat([pub(5),pub(6)]);
  const m = off+324+b.readUInt32BE(off+320);
  const memos = b.subarray(m,m+2304);
  const nfs = [pub(3),pub(4)].filter(n => n.some(Boolean));
  if (result.deposit) nfs.push(hash('tacit-v2-deposit-nf',pub(1)));
  const nullifiers = Buffer.concat(nfs);
  const deposits = result.deposit ? Buffer.concat([pub(2),pub(7),pub(1),word(result.review.depositUnits)]) : Buffer.alloc(0);
  const outputs = Buffer.concat([pub(5),hash('tacit-v2-memo',memos.subarray(0,1152)),
    pub(6),hash('tacit-v2-memo',memos.subarray(1152))]);
  const replay = fresh();
  for (const log of snapshot.logs) replay.apply(lib.decodePublished(log));
  const pv = Buffer.alloc(576);
  pv.set(replay.digest());
  pv.set(lib.digestBytes(replay.notes.root),64);
  replay.notes.append([lib.elements(leaves,0),lib.elements(leaves,32)]);
  for (const nf of nfs) replay.nf.insert(nf);
  const root = lib.digestBytes(replay.notes.root);
  replay.remember(root);
  replay.pools.set(word(100000000).subarray(24));
  replay.pools.set(word(99750000).subarray(24),8);
  pv.set(replay.digest(),32);
  pv.set(root,96);
  pv.set(digest(1,2,outputs),128);
  pv.set(digest(2,nfs.length,nullifiers),160);
  pv.set(digest(4,deposits.length/128,deposits),224);
  pv.set(Buffer.from('43f9d81777712d01fb2f81e718e7633476c3de291f1c563e112e8bd23907519d','hex'),288);
  pv.set(replay.pools,416);
  const bytes = data => Buffer.concat([word(data.length),data,Buffer.alloc((32-data.length%32)%32)]);
  const list = [bytes(leaves),bytes(memos),Buffer.concat([word(nfs.length),nullifiers]),word(0),bytes(deposits),
    word(0),word(0),word(0)];
  let pos = list.length * 32;
  const offsets = list.map(part => { const start = pos; pos += part.length; return word(start); });
  const data = hex(Buffer.concat([word(64),word(64+32+576),bytes(pv),...offsets,...list]));
  const height = snapshot.height+1;
  const log = { address:lander,topics:[lib.PUBLISHED_TOPIC,hex(word(height))],data };
  return {...snapshot, height, state:hex(replay.digest()), logs:[...snapshot.logs,log]};
}

test('Beta receive, deposit proof, scan, private transfer, spend detection and withdrawal',async t => {
  const open = async (...args) => {
    const s = await openWallet(...args);
    t.after(() => s.wallet.free());
    return s;
  };
  const a = await open(alice, genesis());
  const b = walletView(await open(bob));
  assert.equal(b.balances, undefined);
  assert.equal(a.wallet.shortAddress(),'tacit2:4041e71f6d3fbd2aa604e02d5dce882b3f094b5d7767fd5828f82282ab8006e9');
  await assert.rejects(prepare(a,deposit,refund,()=>false),/Cancelled/);
  assert.equal(a.wallet.counters()[0],0n);
  const paid = await prepare(a,deposit,refund,yes);
  assert.equal(paid.deposit.value,'1000000000000000000');
  assert.equal(paid.deposit.data,'0xc86a63b1'+[word(1),word(99750000),word(100000000),word(paid.body),word(refund)].map(v=>v.toString('hex')).join(''));
  const first = landed(genesis(),paid);
  const funded = await open(alice,first);
  assert.equal(walletView(funded).balances[0].shares,'99750000');
  assert.equal(walletView(await open(bob,first)).balances[0].shares,'0');
  const proposal = JSON.stringify({action:'send',asset:'ETH',amount:'0.2',recipient:b.address});
  const sent = await prepare(funded,proposal,null,r=>r.recipientFingerprint===b.fingerprint);
  const second = landed(first,sent);
  const a2 = await open(alice,second);
  assert.equal(BigInt(a2.wallet.balance(1)),99750000n-20000000n-BigInt(sent.review.feeShares));
  assert.ok(JSON.parse(a2.wallet.notes()).some(n=>n.spent===2));
  const b2 = await open(bob,second);
  assert.equal(walletView(b2).balances[0].shares,'20000000');
  const withdraw = JSON.stringify({action:'withdraw',asset:'ETH',amount:'0.1',recipient:refund});
  const exit = await prepare(b2,withdraw,null,r=>BigInt(r.payoutUnits)>0n);
  assert.equal(Buffer.from(exit.payload.slice(2),'hex')[64],2);
  const altered = structuredClone(second);
  const memo = hex(lib.decodePublished(altered.logs[0]).memos).slice(2);
  altered.logs[0].data = altered.logs[0].data.replace(memo,'0'.repeat(memo.length));
  await assert.rejects(openWallet(alice,altered),/list or relation/);
  await assert.rejects(openWallet(bob,{...second,state:first.state}),/checkpoint/);
  await assert.rejects(openWallet(alice,{...second,logs:[second.logs[1],second.logs[0]]}),/Published/);
});
test('refuse ambiguous, over-precise and stale inputs before proving',async t=>{
  for(const p of [deposit.replace('"1"','1'),deposit.replace('"1"','"0.000000001"'),
    deposit.replace('"1"','"184467440737.09551616"'),deposit.replace('{','{"amount":"1",'),
    '{"action":"emergencyExit","asset":"ETH"}','{"action":"send","asset":"ETH","amount":"1"}']) {
    assert.throws(()=>parseProposal(p));
  }
  await assert.rejects(openWallet(alice,{...genesis(),chainId:2}),/deployment/);
  for (const update of [{caps:['1']},{retired:true},{frozen:true}]) {
    const s = await openWallet(alice,{...genesis(),...update});
    t.after(()=>s.wallet.free());
    await assert.rejects(prepare(s,deposit,refund,yes),/cap|recovery/);
  }
});

test('reject malformed public payout checksums and preserve upper uint64 precision',()=>{
  const pay = recipient => JSON.stringify({action:'withdraw',asset:'ETH',amount:'184467440737.09551615',recipient});
  const valid = '0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed';
  assert.equal(parseProposal(pay(valid)).amount,'184467440737.09551615');
  assert.throws(()=>parseProposal(pay(valid.replace('aA','AA'))));
});

test('unverified SDK bytes are never imported',async t=>{
  const { mkdtemp, writeFile, rm } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const { join } = await import('node:path');
  const dir = await mkdtemp(join(tmpdir(),'starfish-test-'));
  t.after(()=>rm(dir,{recursive:true,force:true}));
  await writeFile(join(dir,'exodus-local.js'),'throw new Error("this must never run");');
  await assert.rejects(loadReplay(dir), /checksum mismatch/);
});
