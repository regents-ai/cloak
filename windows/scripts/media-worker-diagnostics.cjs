// Reproduce an isolated worker failure for the QA account using only the public test assets.
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const {spawn}=require('node:child_process');
const crypto=require('node:crypto');
const probes = `
const [pack,scratch]=Bare.argv.slice(2)
const fs=require(pack+'/node_modules/bare-fs')
const out=scratch+'/probe.json'
const phases=[]
const report=(name)=>{phases.push(name);fs.writeFileSync(out,JSON.stringify(phases))}
async function main(){
  report('bare-fs-ready')
  const Embedder=require(pack+'/node_modules/@qvac/embed-llamacpp')
  report('addon-loaded')
  const model=new Embedder({files:{model:[pack+'/embeddinggemma-2-Q8_0.gguf'],projectionModel:pack+'/mmproj-embeddinggemma-2-Q8_0.gguf'},config:{device:'cpu',gpu_layers:'0',batch_size:'2048',ctx_size:'2048'}})
  await model.load();report('model-loaded')
  const run=await model.run({inputs:['task: search result | query: a colorful donut pie chart']});await run.await();report('query-embedded')
  const img=await model.run({inputs:[['title: none | text: ',{media:fs.readFileSync(scratch+'/0')}]]});await img.await();report('image-embedded')
  await model.unload();report('unloaded')
}
main().catch(e=>{report('failed-'+String(e?.code||e?.name||'unknown').replace(/[^a-zA-Z0-9_-]/g,'').slice(0,50));Bare.exitCode=1})
`;
async function run(ps,env,script) {
  const command=spawn(ps,['-NoProfile','-NonInteractive','-Command',script],{env,windowsHide:true});
  let errors='';
  command.stderr.on('data',b=>{if(errors.length<32768)errors+=b.toString()});command.stdout.resume();
  const watchdog=setTimeout(()=>command.kill(),140000);
  const status=await new Promise((resolve,reject)=>{command.on('error',reject);command.on('close',resolve)}).finally(()=>clearTimeout(watchdog));
  return {status,notes:errors.split(/\r?\n/).filter(x=>/^CloakMedia (phase=|worker-exit=|sandbox=)/.test(x)).slice(0,3)};
}
async function diagnose(assets,proofDir) {
  const pack=path.join(process.env.LOCALAPPDATA,'Regents','Cloak','qvac-media-v1');
  const manifest=await fs.readFile(path.join(pack,'files.sha256'));
  if(crypto.createHash('sha256').update(manifest).digest('hex')!=='c7386e109342cb7dd1788620dade0d824eb3c0a3e364d402e414d08b9bb8c052')throw Error('No verified complete installed Windows pack.');
  const launcher=await fs.readFile(path.join(assets,'media-appcontainer.ps1'),'utf8');
  const scratch=await fs.mkdtemp(path.join(os.tmpdir(),'cloak-qa-media-'));
  const proof={};
  try {
    const names=['asset-a.png','asset-b.png','asset-c.wav'];
    for(const [i,name] of names.entries())await fs.copyFile(path.join(assets,'workspace-media',name),path.join(scratch,String(i)));
    await fs.writeFile(path.join(scratch,'request.json'),JSON.stringify({query:'a colorful donut pie chart',ids:['0','1','2']}));
    const env={CLOAK_MEDIA_PACK:pack,CLOAK_MEDIA_SCRATCH:scratch};
    for(const name of ['SystemRoot','WINDIR','TEMP','TMP','LOCALAPPDATA','USERPROFILE','ProgramFiles','ProgramFiles(x86)','COMSPEC','SystemDrive']){
      if(process.env[name])env[name]=process.env[name];
    }
    const ps=path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
    proof.original=await run(ps,env,launcher);
    if(proof.original.status===0){
      proof.ranking=JSON.parse(await fs.readFile(path.join(scratch,'result.json'),'utf8'));
    }else{
      await fs.writeFile(path.join(scratch,'diagnostic.cjs'),probes);
      const reference=launcher.replace("(Join-Path $pack 'search.cjs')","(Join-Path $scratch 'diagnostic.cjs')");
      if(reference===launcher)throw Error('Could not locate the named worker in the checked launcher.');
      proof.probe=await run(ps,env,reference);
      proof.phases=await fs.readFile(path.join(scratch,'probe.json'),'utf8').then(JSON.parse).catch(()=>[]);
    }
  } finally {
    await fs.writeFile(path.join(proofDir,'media-worker-diagnostic.json'),JSON.stringify(proof,null,2));
    await fs.rm(scratch,{recursive:true,force:true});
  }
}
module.exports={diagnose};
