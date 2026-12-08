const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const {execFile} = require('node:child_process');
const runProcess = require('node:util').promisify(execFile);

// Run in the installed app opened by the Windows standard-user acceptance harness.
async function runTools({page, app, proofDir, record, chooseNative, assets = __dirname}) {
  const result={checks:[],limitations:[],errors:[]};
  const button = name=>page.getByRole('button',{name,exact:true});
  const tools = async ()=>{await button('Local').click();await page.getByRole('radio',{name:'Voice & Media',exact:true}).click();};
  async function expectResult(success, section, timeout) {
    const error=page.getByRole('region',{name:section,exact:true}).getByRole('alert');
    await success.or(error).first().waitFor({timeout});
    if(await error.isVisible()) throw Error(await error.innerText());
  }
  async function check(name,fn,diagnose){
    try{
      const outcome=await fn();
      if(outcome.limitation) result.limitations.push(outcome.limitation);
      else {result.checks.push({name,...outcome});record(name);}
    }
    catch(err){
      result.errors.push({name,error:String(err)});
      if(diagnose) {try {await diagnose();}catch(e){result.errors.push({name:'Worker diagnostic',error:String(e)});}}
    }
    await fs.writeFile(path.join(proofDir,'workspace-tools.json'),JSON.stringify(result,null,2));
  }
  const inbox=()=>page.getByRole('region',{name:'Voice Inbox',exact:true});
  const noteTitle='synthetic-voice-input';
  const note=()=>inbox().getByRole('article',{name:noteTitle,exact:true});
  const openInbox=async()=>{await tools();await button('Voice Inbox').click();};
  await check('Windows transcribed a synthetic local English speech WAV into a sealed voice note that survived a reload',async()=>{
    await openInbox();
    const wav=path.join(proofDir,noteTitle+'.wav');
    const ps="$ErrorActionPreference='Stop';Add-Type -AssemblyName System.Speech;$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;$s.SetOutputToWaveFile($env:CLOAK_TEST_WAV);$s.Speak('The blue bicycle is outside the library.');$s.Dispose()";
    await runProcess('powershell.exe',['-NoProfile','-NonInteractive','-Command',ps],{env:{...process.env,CLOAK_TEST_WAV:wav},timeout:45000});
    await page.getByLabel('Audio or video recording',{exact:true}).setInputFiles(wav);
    const environment = await runProcess('powershell.exe',['-NoProfile','-NonInteractive','-Command',[
      "$ErrorActionPreference='Stop';Add-Type -AssemblyName System.Speech;",
      "$langs=@([System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() | ForEach-Object {$_.Culture.Name});",
      "@{recognizerCultures=$langs;architecture=$env:PROCESSOR_ARCHITECTURE} | ConvertTo-Json -Compress"
    ].join('')],{timeout:20000});
    await fs.writeFile(path.join(proofDir,'installed-speech-environment.json'),environment.stdout.trim());
    // Record an independent synthetic WAV through the shipped recognition script as the same standard user.
    // A successful diagnostic never substitutes for the installed UI check below.
    const reference = await new Promise(resolve=>{
      const wavInput = require('node:fs').createReadStream(wav);
      const job=require('node:child_process').spawn('powershell.exe',['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',path.join(assets,'voice-transcribe.ps1')]);
      let returned=''; job.stdout.on('data',b=>{returned+=b.toString();}); job.stderr.resume();
      const watchdog=setTimeout(()=>job.kill(),45000);
      wavInput.on('error',()=>job.kill()); job.stdin.on('error',()=>{}); wavInput.pipe(job.stdin);
      job.on('error',err=>{clearTimeout(watchdog);resolve({error:err.message});});
      job.on('close',code=>{clearTimeout(watchdog);resolve({exit:code,transcript:returned.trim()});});
    });
    await fs.writeFile(path.join(proofDir,'speech-engine-reference.json'),JSON.stringify(reference,null,2));
    await expectResult(note(),'Voice Inbox',240000);
    const transcript=()=>note().getByRole('region',{name:'Transcript',exact:true}).locator('p').innerText();
    const heard=(await transcript()).trim();
    assert.ok(['blue','bicycle','outside','library'].filter(word=>heard.toLowerCase().includes(word)).length>=2,'Recognizer returned: '+heard);
    await note().getByText(/Imported Audio/).waitFor();
    const storage=await fs.readFile(path.join(process.env.LOCALAPPDATA,'Regents','Cloak','voice-inbox.sqlite3'));
    assert.equal(storage.subarray(0,15).toString(),'SQLite format 3');
    for(const encoding of ['utf8','utf16le']) assert.ok(!storage.includes(Buffer.from(heard,encoding)));
    await page.reload();await openInbox();
    assert.equal((await transcript()).trim(),heard);
    return {heard,storedAsPlaintext:false};
  });
  await check('Installed model translated an English request into French on the managed loopback runtime',async()=>{
    await button('Local').click();
    await page.getByRole('radio',{name:'Models',exact:true}).click();
    const name='SmolLM2 360M Instruct';
    const download=button('Download '+name), start=button('Start '+name);
    await page.getByText(name,{exact:true}).first().waitFor({timeout:35000});
    if(await download.isVisible()){await download.click();await start.waitFor({timeout:480000});}
    if(await start.isVisible()) await start.click();
    await page.getByText('Serving',{exact:true}).first().waitFor({timeout:120000});
    await tools();await button('Translate').click();
    await page.getByLabel('Text to translate').fill('Good morning. Thank you.');
    await button('Translate offline').click();
    const out=page.getByRole('region',{name:'Translation',exact:true});await expectResult(out,'Offline translation',180000);
    const translated=await out.innerText();assert.match(translated,/bonjour|bon matin/i);assert.match(translated,/merci/i);
    return {from:'English',to:'French',model:name,translated};
  });
  await check('Installed model summarized the voice note on the managed loopback runtime and the summary survived a reload',async()=>{
    await openInbox();
    await note().waitFor({timeout:15000});
    await note().getByRole('button',{name:'Summarize Locally',exact:true}).click();
    const again=()=>note().getByRole('button',{name:'Re-summarize',exact:true});
    await expectResult(again(),'Voice Inbox',180000);
    const summary=()=>note().getByRole('region',{name:'Local Summary',exact:true}).locator('p').first().innerText();
    const summarized=(await summary()).trim();
    assert.ok(summarized.length>0);
    await page.reload();await openInbox();
    await again().waitFor({timeout:15000});
    assert.equal((await summary()).trim(),summarized);
    return {model:'SmolLM2 360M Instruct',summarized};
  });
  await check('QVAC ranked a screenshot and a recording from an approved collection and reopened both original files',async()=>{
    await button('Local').click();
    await page.getByRole('radio',{name:'Files',exact:true}).click();
    await page.getByRole('radio',{name:'Files & Search',exact:true}).click();
    const issue=await fs.readFile(path.join(assets,'media-staging-error.json'),'utf8').catch(err=>{if(err.code==='ENOENT')return null;throw err;});
    assert.equal(issue,null,'Optional pack staging failed: '+(issue??''));
    const fixtures=path.join(assets,'workspace-media');
    await chooseNative(app,()=>button('Add folder').click(),fixtures,'Select local folder or Obsidian vault');
    await tools();await button('Media Search').click();
    await chooseNative(app,()=>button('Choose offline media pack').click(),path.join(assets,'qvac-media-v1'),'Choose the Windows offline media pack');
    await expectResult(page.getByText('Offline media pack verified.',{exact:true}),'Media search',120000);
    await page.getByRole('combobox',{name:'Media collection'}).selectOption({label:'workspace-media'});
    const queries=[['a colorful donut pie chart','asset-a.png'],['a clock ticking rhythmically','asset-c.wav']];
    const matches=[];
    for(const [query,name] of queries){
      await page.getByLabel('Describe the screenshot or sound').fill(query);
      await button('Search media').click();
      try {
        await expectResult(page.getByText('3 ranked sources. 0 skipped.',{exact:true}),'Media search',480000);
      }catch(error){
        const known='Offline media search stopped on this Windows Server. Open the collection in Cloak on Windows 11, or use Library here to search indexed text.';
        if(error.message!==known || matches.length)throw error;
        const edition=await runProcess('powershell.exe',['-NoProfile','-NonInteractive','-Command',
          "Get-ItemPropertyValue -LiteralPath 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion' -Name InstallationType"],{timeout:15000});
        assert.match(edition.stdout.trim(),/^Server/i);
        await require('./media-worker-diagnostics.cjs').diagnose(assets,proofDir);
        const diagnostic=JSON.parse(await fs.readFile(path.join(proofDir,'media-worker-diagnostic.json'),'utf8'));
        assert.equal(diagnostic.original.status,36);
        assert.ok(diagnostic.original.notes.includes('CloakMedia sandbox=AppContainer capabilities=0'));
        assert.ok(diagnostic.original.workerLog.some(line=>line.includes('CANNOT_RESOLVE:') && line.includes('search.cjs')));
        assert.ok(diagnostic.original.workerLog.some(line=>line.includes('operation not permitted')));
        return {limitation:{name:'QVAC media search on Windows Server',userMessage:known,
          observed:'Verified offline pack. The isolated Bare runtime could not resolve its own script.',rankedSources:0}};
      }
      const ranking=await page.getByRole('listitem').allTextContents();assert.equal(ranking[0],name);
      await button(name).click();
      if(name.endsWith('.png')){
        await page.waitForFunction(n=>Array.from(document.images).some(img=>img.alt===n && img.complete && img.naturalWidth===640 && img.naturalHeight===420),name);
      }
      else await page.getByText('Playing '+name,{exact:true}).waitFor();
      matches.push({query,ranking});
    }
    await require('./media-worker-diagnostics.cjs').diagnose(assets,proofDir);
    return {matches};
  },()=>require('./media-worker-diagnostics.cjs').diagnose(assets,proofDir));
  if(result.errors.length) throw Error('Installed workspace checks failed: '+JSON.stringify(result.errors));
}
module.exports={runTools};
