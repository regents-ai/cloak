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
    const explicitMembers=String.raw`
foreach($dir in @($pack,$scratch)){
  $rights=if($dir -eq $pack){'ReadAndExecute'}else{'Modify'}
  foreach($item in Get-ChildItem -LiteralPath $dir -Recurse -Force){
    $acl=Get-Acl -LiteralPath $item.FullName
    $rule=[Security.AccessControl.FileSystemAccessRule]::new($sid,$rights,'None','None','Allow')
    $rules=$acl.GetAccessRules($true,$true,[System.Security.Principal.SecurityIdentifier])
    if(-not ($rules | Where-Object {$_.IdentityReference -eq $sid -and $_.AccessControlType -eq 'Allow' -and ($_.FileSystemRights -band $rule.FileSystemRights) -eq $rule.FileSystemRights})){
      $acl.AddAccessRule($rule); Set-Acl -LiteralPath $item.FullName -AclObject $acl
    }
  }
}
`;
    const exactAncestorAttributes=String.raw`
$dirs=@((Split-Path $pack),(Split-Path (Split-Path $pack)),(Split-Path $scratch),$env:LOCALAPPDATA,(Split-Path $env:LOCALAPPDATA),$env:USERPROFILE)
foreach($dir in $dirs | Select-Object -Unique){
  $acl=Get-Acl -LiteralPath $dir
  $rule=[Security.AccessControl.FileSystemAccessRule]::new($sid,'Traverse,ReadAttributes','None','None','Allow')
  $acl.AddAccessRule($rule); Set-Acl -LiteralPath $dir -AclObject $acl
}
`;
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
      const native=capture.replace("$exitCode=[CloakMediaProcess]::Run($bare,",()=>"$exitCode=[CloakMediaProcess]::Run((Join-Path $scratch 'media-file-access.exe'),");
      if(native===capture) throw Error('Could not locate the confined file API probe entry point.');
      proof.native=await run(ps,env,native);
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
        for(const [name,setup] of [['explicitMemberAccess',explicitMembers],['ancestorAttributes',exactAncestorAttributes]]){
          proof[name]=await run(ps,env,beforeLaunch(capture,setup));
          proof[name].workerLog=await childLog();
          if(proof[name].status===0){
            proof[name].ranking=JSON.parse(await fs.readFile(path.join(scratch,'result.json'),'utf8'));
            break;
          }
        }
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
