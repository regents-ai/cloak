// Upstream bindings are optional runtime assets. Only execute the bytes we hashed.
import { createHash } from 'node:crypto';
import { readFile, mkdir, writeFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const revision = '7bacc0a480fab812c097dcaa84cba5a650963b77';
const pins = {
  'tacit_wallet_v2.js': 'dcb523a250fa18e5b860eb51142b24cf202bf362eec7686cf3b4efcd11f29a32',
  'tacit_wallet_v2_bg.wasm': '42c4adcb7856d1851af18afd2b4e6b91f453bc01c226e75cb6cdd2610e18ee8e',
  'exodus-local.js': 'ed8913cd4e22867de62e5f5f4a519b1e6cf87ac759ea8fdb1d07dbd627d0e11b',
};
const installed = fileURLToPath(new URL('./sdk/', import.meta.url));
async function verified(dir, file) {
  const path = join(dir, file);
  const info = await stat(path);
  if (!info.isFile() || info.size > 2_100_000) throw new Error('Invalid Starfish SDK file.');
  const bytes = await readFile(path);
  if (createHash('sha256').update(bytes).digest('hex') !== pins[file])
    throw new Error('Starfish SDK checksum mismatch for ' + file);
  return bytes;
}
export async function install(source) {
  const files = await Promise.all(Object.keys(pins).map(async f => [f, await verified(source, f)]));
  await mkdir(installed, { mode: 0o700, recursive: true });
  for (const [file, bytes] of files) {
    try {
      await writeFile(join(installed, file), bytes, { mode: 0o600, flag: 'wx' });
    } catch (e) {
      if (e.code !== 'EEXIST') throw e;
      await verified(installed, file);
    }
  }
}
function moduleOf(bytes) {
  return import('data:text/javascript;base64,' + bytes.toString('base64'));
}
export async function loadReplay(dir = process.env.CLOAK_STARFISH_SDK || installed) {
  return moduleOf(await verified(dir, 'exodus-local.js'));
}
export async function loadBinding(dir = process.env.CLOAK_STARFISH_SDK || installed) {
  const [glue, wasm] = await Promise.all([
    verified(dir, 'tacit_wallet_v2.js'), verified(dir, 'tacit_wallet_v2_bg.wasm'),
  ]);
  const sdk = await moduleOf(glue);
  sdk.initSync({ module: wasm });
  return sdk;
}
