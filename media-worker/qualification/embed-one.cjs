'use strict'
const [pack,scratch]=Bare.argv.slice(2)
const fs=require(pack+'/node_modules/bare-fs')
const path=require(pack+'/node_modules/bare-path')
const Embedder=require(pack+'/node_modules/@qvac/embed-llamacpp')
async function main(){
  const request=JSON.parse(fs.readFileSync(path.join(scratch,'input.json'),'utf8'))
  const model=new Embedder({files:{model:[path.join(pack,'embeddinggemma-2-Q8_0.gguf')],projectionModel:path.join(pack,'mmproj-embeddinggemma-2-Q8_0.gguf')},config:{device:'cpu',gpu_layers:'0',batch_size:'2048',ctx_size:'2048'}})
  await model.load()
  try{
    const input=typeof request.query==='string'?'task: search result | query: '+request.query:['title: none | text: ',{media:fs.readFileSync(path.join(scratch,'0'))}]
    const run=await model.run({inputs:[input]})
    let vector=await run.await()
    while(vector && typeof vector[0]!=='number')vector=vector[0]
    if(vector?.length!==768 || !Array.from(vector).every(Number.isFinite))throw Error('Invalid embedding')
    fs.writeFileSync(path.join(scratch,'embedding.json'),JSON.stringify(Array.from(vector)))
  } finally {await model.unload()}
}
main().catch(e=>{Bare.exitCode=1;console.error(String(e))})
