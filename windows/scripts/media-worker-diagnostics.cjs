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
  if(crypto.createHash('sha256').update(manifest).digest('hex')!=='987d072b742e0b1de0f9eff0be1e600216faa75f3bf2c1b04984b54c7e85dda8')throw Error('No verified complete installed Windows pack.');
  const launcher=await fs.readFile(path.join(assets,'media-appcontainer.ps1'),'utf8');
  const scratch=await fs.mkdtemp(path.join(os.tmpdir(),'cloak-qa-media-'));
  const proof={};
  try {
    const names=['asset-a.png','asset-b.png','asset-c.wav'];
    for(const [i,name] of names.entries())await fs.copyFile(path.join(assets,'workspace-media',name),path.join(scratch,String(i)));
    await fs.writeFile(path.join(scratch,'request.json'),JSON.stringify({query:'a colorful donut pie chart',ids:['0','1','2'],cached:{},retain:[]}));
    const env={CLOAK_MEDIA_PACK:pack,CLOAK_MEDIA_SCRATCH:scratch};
    for(const name of ['SystemRoot','WINDIR','TEMP','TMP','LOCALAPPDATA','USERPROFILE','ProgramFiles','ProgramFiles(x86)','COMSPEC','SystemDrive']){
      if(process.env[name])env[name]=process.env[name];
    }
    const ps=path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
    const capture=launcher.replace('CreateFileW("NUL",0x40000000,3,ref sa,3,0x80,zero)','CreateFileW(System.IO.Path.Combine(scratch,"bare-diagnostic.log"),0x40000000,3,ref sa,2,0x80,zero)');
    if(capture===launcher) throw Error('The diagnostic output handle could not be configured.');
    // The dedicated synthetic account has no private files. Probe only explicit
    // pack paths, public fixtures and their immediate folder ancestors.
    const nativeSource=path.join(assets,'media-file-access.exe');
    const withNative=await fs.stat(nativeSource).then(s=>s.isFile()).catch(()=>false);
    if(withNative) await fs.copyFile(nativeSource,path.join(scratch,'media-file-access.exe'));
    const aclSnapshot=String.raw`
$targets=[ordered]@{entry=(Join-Path $pack 'search.cjs');dependency=(Join-Path $pack 'node_modules/bare-fs/package.json');request=(Join-Path $scratch 'request.json');fixture=(Join-Path $scratch '0');pack=$pack;scratch=$scratch;cloak=(Split-Path $pack);temp=(Split-Path $scratch);profile=$env:USERPROFILE}
$observed=[ordered]@{}
foreach($name in $targets.Keys){
  $rules=(Get-Acl -LiteralPath $targets[$name]).GetAccessRules($true,$true,[System.Security.Principal.SecurityIdentifier])
  $observed[$name]=@($rules | Where-Object {$_.IdentityReference -eq $sid} | ForEach-Object { "$($_.AccessControlType) $($_.FileSystemRights) $($_.InheritanceFlags) inherited=$($_.IsInherited)" })
}
$observed | ConvertTo-Json | Set-Content (Join-Path $scratch 'acl-qa.json') -Encoding UTF8
`;
    const storageSetup=String.raw`
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class CloakMediaQAStorage {
  [DllImport("userenv.dll",CharSet=CharSet.Unicode)]
  static extern int GetAppContainerFolderPath(string sid,out IntPtr value);
  public static string PathFor(string sid){
    IntPtr value; Marshal.ThrowExceptionForHR(GetAppContainerFolderPath(sid,out value));
    try{return Marshal.PtrToStringUni(value);}finally{Marshal.FreeCoTaskMem(value);}
  }
}
'@
$localState=Join-Path ([CloakMediaQAStorage]::PathFor($sid.Value)) 'LocalState'
[IO.Directory]::CreateDirectory($localState) | Out-Null
$fixture=Join-Path $localState ('media-qa-'+[guid]::NewGuid().ToString()+'.cjs')
[IO.File]::WriteAllText($fixture,"console.log('public AppContainer storage fixture')")
$env:CLOAK_MEDIA_QA_CONTAINER_SOURCE=$fixture
`;
    const underStorage=(source,native)=>{
      const line="$exitCode=[CloakMediaProcess]::Run($bare, (Join-Path $pack 'search.cjs'), $pack, $scratch)";
      const invoke=native?"$exitCode=[CloakMediaProcess]::Run((Join-Path $scratch 'media-file-access.exe'), $fixture, $pack, $scratch)":"$exitCode=[CloakMediaProcess]::Run($bare, $fixture, $pack, $scratch)";
      if(!source.includes(line))throw Error('Checked worker launch signature changed.');
      return source.replace(line,()=>storageSetup+"\ntry{"+invoke+"}finally{[IO.File]::Delete($fixture)}");
    };
    const beforeLaunch=(source,setup)=>source.replace("$phase='launch'",()=>setup+"\n$phase='launch'");
    async function childLog(){
      const raw=await fs.readFile(path.join(scratch,'bare-diagnostic.log'),'utf8').catch(()=>'');
      // These files and the QA account are synthetic. Expose only failure text with local paths removed.
      let cleaned=raw;
      for(const [local,display] of [[pack,'<tested pack>'],[scratch,'<test inputs>'],[os.homedir(),'<QA account>']]){
        cleaned=cleaned.replaceAll(local,display).replaceAll(local.split(path.sep).join('/'),display);
      }
      return cleaned.split(/\r?\n/).filter(x=>/fatal|error|uncaught|assert|failed|denied|not found|module|invalid/i.test(x)).slice(0,12).map(l=>l.slice(0,650));
    }
    proof.original=await run(ps,env,withNative?beforeLaunch(capture,aclSnapshot):capture);
    proof.original.workerLog=await childLog();
    if(withNative){
      proof.initialRules=JSON.parse((await fs.readFile(path.join(scratch,'acl-qa.json'),'utf8')).replace(/^\uFEFF/,''));
      proof.native=await run(ps,env,underStorage(capture,true));
      proof.native.results=(await fs.readFile(path.join(scratch,'bare-diagnostic.log'),'utf8')).split(/\r?\n/).filter(s=>/^probe [a-zA-Z0-9= -]+$/.test(s));
    }
    if(proof.original.status===0){
      proof.ranking=JSON.parse(await fs.readFile(path.join(scratch,'result.json'),'utf8'));
    }else{
      await fs.writeFile(path.join(scratch,'diagnostic.cjs'),probes);
      const reference=capture.replace("(Join-Path $pack 'search.cjs')","(Join-Path $scratch 'diagnostic.cjs')");
      if(reference===capture)throw Error('Could not locate the named worker in the checked launcher.');
      proof.probe=await run(ps,env,reference);
      proof.probe.workerLog=await childLog();
      proof.phases=await fs.readFile(path.join(scratch,'probe.json'),'utf8').then(JSON.parse).catch(()=>[]);
      if(withNative){
        proof.appContainerStorage=await run(ps,env,underStorage(capture,false));
        proof.appContainerStorage.workerLog=await childLog();
      }
      // Change only the worker's writable environment, after host-side Add-Type and ACL setup.
      const scoped=reference.replace("$phase='launch'","$phase='launch'\n$env:TEMP=$env:TMP=$env:HOME=$env:USERPROFILE=$env:LOCALAPPDATA=$env:APPDATA=$scratch");
      proof.scopedEnvironment=await run(ps,env,scoped);
      proof.scopedEnvironment.workerLog=await childLog();
      proof.scopedEnvironment.phases=await fs.readFile(path.join(scratch,'probe.json'),'utf8').then(JSON.parse).catch(()=>[]);
    }
  } finally {
    await fs.writeFile(path.join(proofDir,'media-worker-diagnostic.json'),JSON.stringify(proof,null,2));
    await fs.rm(scratch,{recursive:true,force:true});
  }
}
module.exports={diagnose};


if(require.main===module){(async()=>{
  const [assets,proof]=process.argv.slice(2);
  const installed=path.join(process.env.LOCALAPPDATA,'Regents','Cloak','qvac-media-v1');
  await fs.mkdir(path.dirname(installed),{recursive:true});
  await fs.cp(path.join(assets,'qvac-media-v1'),installed,{recursive:true});
  await diagnose(assets,proof);
  const result=JSON.parse(await fs.readFile(path.join(proof,'media-worker-diagnostic.json'),'utf8'));
  if(result.original.status!==0 || result.ranking?.[0]?.id!=='0') throw Error('The confined Windows runtime did not rank the expected source first.');
})().catch(e=>{console.error(e.message);process.exitCode=1;});}
