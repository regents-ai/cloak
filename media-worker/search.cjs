'use strict'
const fs = require('bare-fs')
const path = require('bare-path')
const Embedder = require('@qvac/embed-llamacpp')
const [pack, scratch] = Bare.argv.slice(2)

async function main () {
  const {query, ids, cached, retain} = JSON.parse(fs.readFileSync(path.join(scratch, 'request.json'), 'utf8'))
  const retained = new Set(retain)
  const model = new Embedder({
    files: {model: [path.join(pack, 'embeddinggemma-2-Q8_0.gguf')], projectionModel: path.join(pack, 'mmproj-embeddinggemma-2-Q8_0.gguf')},
    config: {device: 'cpu', gpu_layers: '0', batch_size: '2048', ctx_size: '2048'}
  })
  await model.load()
  try {
    async function embed (input) {
      const run = await model.run({inputs: [input]})
      let vector = await run.await()
      while (vector && typeof vector[0] !== 'number') vector = vector[0]
      if (vector?.length !== 768 || !Array.from(vector).every(Number.isFinite)) throw new Error('Incomplete embedding')
      return vector
    }
    const q = await embed('task: search result | query: ' + query)
    const ranked = []
    const embedded = {}
    for (const id of ids) {
      if (!/^[0-9]+$/.test(id)) throw new Error('Invalid source')
      let v = cached[id]
      if (!v) {
        const data = fs.readFileSync(path.join(scratch, id))
        v = Array.from(await embed(['title: none | text: ', {media: data}]))
        if (retained.has(id)) embedded[id] = v
      }
      if (v.length !== 768 || !v.every(Number.isFinite)) throw new Error('Invalid cached embedding')
      let dot = 0, qq = 0, vv = 0
      for (let i = 0; i < v.length; i++) { dot += q[i] * v[i]; qq += q[i] * q[i]; vv += v[i] * v[i] }
      const score = dot / Math.sqrt(qq * vv)
      if (!Number.isFinite(score)) throw new Error('Invalid score')
      ranked.push({id, score})
    }
    ranked.sort((a,b) => b.score-a.score)
    fs.writeFileSync(path.join(scratch, 'result.json'), JSON.stringify({ranked, embedded}))
  } finally { await model.unload() }
}
main().catch(() => { Bare.exitCode = 1 })
