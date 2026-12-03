import { createHash } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { copyFile, mkdir, readFile, readdir, rename, rm, stat, writeFile } from 'node:fs/promises'
import { basename, dirname, join, relative, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const [dependencies, weights, target] = process.argv.slice(2)
if (!dependencies || !weights || !target) throw Error('Usage: node stage-windows.mjs <locked npm project> <GGUF folder> <new pack directory>')
const destination = resolve(target), staging = destination + '.partial-' + process.pid
const files = new Map()
async function collect (directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (entry.name.startsWith('.') || (basename(directory) === 'prebuilds' && entry.name !== 'win32-x64')) continue
    const path = join(directory, entry.name)
    const name = relative(dependencies, path).split(sep).join('/')
    if (entry.isDirectory()) { await collect(path); continue }
    if (entry.isFile() && (/\.(js|cjs|mjs|bare|dll)$/.test(entry.name) || entry.name === 'package.json' ||
      /^(license|notice|copying)/i.test(entry.name) || name === 'node_modules/bare-runtime-win32-x64/bin/bare.exe')) files.set(name,path)
  }
}
await collect(join(dependencies,'node_modules'))
files.set('search.cjs',join(here,'search.cjs'))
for (const name of ['embeddinggemma-2-Q8_0.gguf','mmproj-embeddinggemma-2-Q8_0.gguf']) files.set(name,join(weights,name))
async function hashFile (path) {
  const hash=createHash('sha256')
  for await (const data of createReadStream(path)) hash.update(data)
  return hash.digest('hex')
}
// Git for Windows may check out the reviewed worker with CRLF line endings.
const worker=Buffer.from((await readFile(files.get('search.cjs'),'utf8')).replaceAll('\r\n','\n'))
const workerHash=createHash('sha256').update(worker).digest('hex')
const paths=[...files.keys()].sort()
const manifest=(await Promise.all(paths.map(async name=>(name==='search.cjs'?workerHash:await hashFile(files.get(name)))+'  '+name+'\n'))).join('')
const digest=createHash('sha256').update(manifest).digest('hex')
const pinned=(await readFile(join(here,'pack-windows.sha256'),'utf8')).trim()
if (digest !== pinned) {
  const known=(await readFile(join(here,'pack-windows.files.sha256'),'utf8')).replaceAll('\r\n','\n')
  const observed=new Set(manifest.trimEnd().split('\n'))
  const changed=known.trimEnd().split('\n').filter(line=>!observed.has(line)).map(line=>line.slice(66))
  throw Error('Unexpected Windows pack digest: '+digest+'; missing or changed: '+changed.slice(0,6).join(', '))
}
if (await stat(destination).catch(()=>null)) throw Error('Select an unused pack folder.')
try {
  for (const [name,path] of files) {
    const to=join(staging,name);await mkdir(dirname(to),{recursive:true})
    if (name==='search.cjs') await writeFile(to,worker)
    else await copyFile(path,to)
  }
  await writeFile(join(staging,'files.sha256'),manifest)
  await rename(staging,destination)
  console.log('Verified Windows media pack '+digest)
} finally {await rm(staging,{recursive:true,force:true})}
