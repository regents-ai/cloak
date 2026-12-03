import { createHash } from 'node:crypto'
import { copyFile, chmod, mkdir, readFile, readdir, rename, rm, stat, writeFile } from 'node:fs/promises'
import { createReadStream } from 'node:fs'
import { basename, dirname, join, relative, resolve } from 'node:path'
import { homedir } from 'node:os'
import { fileURLToPath } from 'node:url'

const source = dirname(fileURLToPath(import.meta.url))
const [packages, weights, destination = join(homedir(), 'Library/Application Support/Regents Cloak Dev/qvac-media-v1')] = process.argv.slice(2)
if (!packages || !weights) throw new Error('Usage: node stage.mjs <prepared npm project> <verified GGUF folder> [new pack directory]')
if (process.platform !== 'darwin' || process.arch !== 'arm64') throw new Error('This development pack is qualified on Apple Silicon.')
const dest = resolve(destination)
const tmp = dest + '.partial-' + process.pid
const hashes = new Map()
async function copy (file, name) {
  const out = join(tmp, name)
  await mkdir(dirname(out), {recursive:true})
  await copyFile(file, out)
  const hash = createHash('sha256')
  for await (const bytes of createReadStream(out)) hash.update(bytes)
  hashes.set(name, hash.digest('hex'))
}
async function modules (dir) {
  for (const d of await readdir(dir, {withFileTypes:true})) {
    const file = join(dir,d.name)
    const name = relative(packages,file)
    if (d.name.startsWith('.') || (basename(dir)==='prebuilds' && d.name!=='darwin-arm64')) continue
    if (d.isDirectory()) { await modules(file); continue }
    if (!d.isFile()) continue
    if (/\.(js|cjs|mjs|bare|dylib)$/.test(d.name) || d.name==='package.json' || /^(license|notice|copying)/i.test(d.name) || name==='node_modules/bare-runtime-darwin-arm64/bin/bare') await copy(file,name)
  }
}
try {
  if (await stat(dest).catch(()=>null)) throw new Error('The destination already exists. Choose a fresh directory.')
  await modules(join(packages,'node_modules'))
  await copy(join(source,'search.cjs'),'search.cjs')
  for (const name of ['embeddinggemma-2-Q8_0.gguf','mmproj-embeddinggemma-2-Q8_0.gguf']) await copy(join(weights,name),name)
  const manifest = [...hashes.keys()].sort().map(k=>hashes.get(k)+'  '+k+'\n').join('')
  const digest = createHash('sha256').update(manifest).digest('hex')
  const expected = (await readFile(join(source,'pack.sha256'),'utf8')).trim()
  if (digest !== expected) throw new Error('Pack digest mismatch: '+digest)
  await writeFile(join(tmp,'files.sha256'),manifest)
  await chmod(join(tmp,'node_modules/bare-runtime-darwin-arm64/bin/bare'),0o755)
  await rename(tmp,dest)
  console.log('Staged '+dest+' · '+digest)
} finally { await rm(tmp,{recursive:true,force:true}) }
