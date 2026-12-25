// One isolated terminal session. No root in argv, files, IPC, env or logs.
import { createHash, randomBytes } from 'node:crypto';
import { mkdir, open, link, unlink, lstat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, dirname } from 'node:path';
import { install, loadBinding, loadReplay, revision } from './binding.mjs';
import { openWallet, parseProposal, prepare, walletView } from './wallet.mjs';
import { prepareRecovery } from './recovery.mjs';

const sha = data => createHash('sha256').update(data).digest('hex');
function check(ok, reason) {
  if (!ok) throw new Error(reason);
}
async function input(path, limit) {
  const meta = await lstat(path);
  check(meta.isFile() && meta.size <= limit, 'Choose a bounded regular JSON file.');
  const f = await open(path, 'r');
  try {
    const buf = Buffer.alloc(meta.size);
    let filled = 0;
    while (filled < buf.length) {
      const n = (await f.read(buf, filled, buf.length - filled)).bytesRead;
      check(n > 0, 'Input changed while reading.');
      filled += n;
    }
    check((await f.stat()).size === filled, 'Input changed while reading.');
    return buf;
  } finally { await f.close(); }
}

async function save(path, object) {
  // A partial or duplicate output must never replace an earlier spend.
  const tmp = join(dirname(path), '.starfish-' + randomBytes(16).toString('hex'));
  const f = await open(tmp, 'wx', 0o600);
  try {
    try { await f.writeFile(JSON.stringify(object) + '\n'); await f.sync(); }
    finally { await f.close(); }
    await link(tmp, path);
  } finally { await unlink(tmp); }
}

// Raw, echo-free input. No readline history or shell interpolation. Reject a
// pasted second line so that a proposal cannot answer its own approval prompt.
function ask(label, limit = 96, secret = false) {
  const stream = process.stdin;
  process.stdout.write(label + ' ');
  return new Promise((resolve, reject) => {
    const buf = Buffer.alloc(limit);
    let n = 0;
    const finish = error => {
      stream.off('data', receive);
      stream.pause();
      stream.setRawMode(false);
      process.stdout.write('\n');
      if (error) reject(new Error('Input cancelled or malformed.'));
      else if (secret) {
        if (n !== 64 || buf.some(c => !(c >= 48 && c <= 57 || c >= 65 && c <= 70 || c >= 97 && c <= 102)))
          reject(new Error('Use a 32-byte Tacit V2 root in hexadecimal.'));
        else {
          const root = Buffer.alloc(32);
          const digit = c => c <= 57 ? c-48 : (c|32)-87;
          for (let i=0; i<32; i++) root[i] = digit(buf[2*i])*16 + digit(buf[2*i+1]);
          resolve(root);
        }
      } else resolve(buf.toString('ascii',0,n));
      buf.fill(0);
    };
    function receive(chunk) {
      try {
        for (const [i,c] of chunk.entries()) {
          if (c === 13 || c === 10) return finish(i !== chunk.length-1);
          if (c === 8 || c === 127) { if (n) buf[--n] = 0; continue; }
          if (c < 32 || c > 126 || n === limit) return finish(true);
          buf[n++] = c;
        }
      } finally { chunk.fill(0); }
    }
    stream.setRawMode(true);
    stream.on('data', receive);
    stream.resume();
  });
}

async function authorize(review) {
  const digest = sha(JSON.stringify(review)).slice(0,12);
  console.log(JSON.stringify(review,null,2));
  console.log('Units and share counts below the decimal amount are integers in hundred-millionths.');
  console.log('An exported proof can authorize a spend. Keep it private. No broadcast or signature by Cloak.');
  return await ask('To export exactly this request, type APPROVE ' + digest) === 'APPROVE ' + digest;
}

async function reserve(dir, tag) {
  const path = join(dir, sha(tag));
  try {
    const f = await open(path, 'wx', 0o600);
    await f.close();
  } catch (e) {
    if (e.code !== 'EEXIST') throw e;
    throw new Error('Already prepared or interrupted. Reconcile before retrying.');
  }
}

async function main([cmd, ...paths]) {
  if (cmd === 'install' && paths.length === 1) {
    await install(paths[0]);
    console.log('Verified and installed Tacit wallet ' + revision);
    return;
  }
  const expected = new Map([['receive',1],['scan',2],['prepare',3],['recover',2]]);
  check(expected.get(cmd) === paths.length,
    'Use install SDK_DIR, receive CARD, scan SNAPSHOT REPORT, prepare SNAPSHOT PROPOSAL OUTPUT, or recover SNAPSHOT OUTPUT.');
  check(process.stdin.isTTY && process.stdout.isTTY && process.stdin.setRawMode, 'A private interactive terminal is required.');
  await Promise.all([loadBinding(),loadReplay()]);
  const out = paths.at(-1);
  await lstat(out).then(() => { throw new Error('Choose a new output path.'); },
    e => { if (e.code !== 'ENOENT') throw e; });
  let snapshot = null;
  let proposal, refund, destination;
  if (cmd !== 'receive') {
    const bytes = await input(paths[0], 128 * 1024 * 1024);
    const digest = await ask('Enter the trusted snapshot SHA-256 from Cloak, then press Return.');
    check(digest === sha(bytes), 'Snapshot digest mismatch.');
    snapshot = JSON.parse(bytes.toString('utf8'));
    if (cmd === 'prepare') fresh(snapshot.timestamp);
    if (cmd === 'prepare') {
      proposal = (await input(paths[1],4096)).toString('utf8');
      const p = parseProposal(proposal);
      check(p.action !== 'emergencyExit','Use recover for a frozen chain.');
      if (p.action === 'deposit') refund = await ask('Enter your Ethereum refund address.');
    }
    if (cmd === 'recover') {
      check(snapshot.recovery?.timestamp === snapshot.timestamp, 'Cross-check the recovery block timestamp.');
    }
    if (cmd === 'recover') destination = await ask('Enter your independently checked lowercase payout address.');
  }
  const root = await ask('Enter the Tacit V2 root as 64 hex digits, hidden. Never use a wallet private key.',64,true);
  let session;
  try {
    session = await openWallet(root,snapshot);
  } finally { root.fill(0); }
  try {
    const view = walletView(session);
    console.log('Check this Starfish fingerprint against your wallet', view.fingerprint);
    if (cmd === 'receive' || cmd === 'scan') {
      await save(out,view);
      console.log('Open the new report in Private → Tacit. Keep balance reports private.');
      return;
    }
    const home = join(homedir(), '.cloak-starfish');
    await mkdir(home, { mode: 0o700, recursive: true });
    const meta = await lstat(home);
    check(meta.isDirectory() && (!process.getuid || (meta.uid === process.getuid() && !(meta.mode & 0o077))),
      'An owner-only Starfish journal directory is required.');
    let result;
    if (cmd === 'prepare') {
      // Persist a reservation before handing a nonce to the prover. A crash can
      // waste a nonce but can never reuse a pending deposit body in this journal.
      result = await prepare(session,proposal,refund,async review => {
        if (!await authorize(review)) return false;
        fresh(snapshot.timestamp);
        if (review.action === 'deposit') {
          const first = await reserveDeposit(home, view.fingerprint);
          session.wallet.restoreCounters(first,0);
        }
        console.log('Proving locally…');
        return true;
      });
      if (result.review.action === 'deposit') {
        // Counter slots may advance past previously landed deposits when
        // restoring an older wallet. Also reserve the exact body on disk.
        await reserve(home, result.body);
      } else {
        const payload = Buffer.from(result.payload.slice(2),'hex');
        for (const i of [3,4]) {
          const nf = payload.subarray(65+i*32,65+(i+1)*32);
          if (nf.some(Boolean)) await reserve(home, nf);
        }
      }
    } else {
      check(snapshot.recovery, 'Missing independent frozen-chain recovery evidence.');
      const {height,frozen,state} = snapshot;
      result = prepareRecovery({wallet:session.wallet, replay:session.replay, destination,
        evidence:{...snapshot.recovery,height,frozen,state}});
      const {calls,...status} = result;
      if (!calls.length) { console.log(JSON.stringify(status)); return; }
      const summary = { ...status, height, state, wallet:view.fingerprint, balances:view.balances,
        calls:calls.map(c => ({chainId:c.chainId,to:c.to,value:c.value,calldataSHA256:sha(Buffer.from(c.data.slice(2),'hex'))})) };
      check(await authorize(summary), 'Cancelled.');
      for (const c of calls) await reserve(home, c.data);
    }
    await save(out,result);
    console.log('Private output saved. Nothing was submitted. Check settlement before any retry.');
  } finally { session.wallet.free(); }
}

function fresh(timestamp) {
  const age = Math.floor(Date.now() / 1000) - timestamp;
  check(Number.isSafeInteger(timestamp) && age >= 0 && age <= 3600,
    'Choose history from a finalized Ethereum block within the last hour.');
}

async function reserveDeposit(home, fingerprint) {
  // Up to three attempts under the protocol payload cap. Never share slots
  // across concurrent invocations. Filenames contain no recipient or amount.
  for (let nonce=0n; nonce<1000000n; nonce+=3n) {
    const path = join(home,sha(fingerprint + '/' + nonce));
    try {
      const f = await open(path, 'wx', 0o600);
      await f.close();
      return nonce;
    } catch (e) { if (e.code !== 'EEXIST') throw e; }
  }
  throw new Error('Reconcile the local deposit journal.');
}

main(process.argv.slice(2)).catch(e => {
  // Avoid stack traces, raw RPC data and paths from malformed input.
  console.error(e instanceof SyntaxError ? 'Invalid Starfish JSON.' : e.code
    ? 'Starfish operation failed (' + e.code + ').' : String(e.message).replace(/[^ -~]/g,' ').slice(0,180));
  process.exitCode = 1;
});
