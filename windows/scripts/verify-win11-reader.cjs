const { chromium } = require("playwright-core");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs/promises");
const http = require("node:http");
const path = require("node:path");
const { randomUUID } = require("node:crypto");
const { setTimeout: pause } = require("node:timers/promises");

async function run(exe, proof) {
  const marker = randomUUID();
  const site = http.createServer((_req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end('<html><head><title>Friend beta guide</title></head><body><main><h1>Friend beta guide</h1><p>' + marker + '</p></main></body></html>');
  });
  site.listen(0, "127.0.0.1");
  await once(site, "listening");
  const source = 'http://127.0.0.1:' + site.address().port + '/';
  let app, page, browser;
  async function launch() {
    const unused = http.createServer();
    unused.listen(0, '127.0.0.1');
    await once(unused, 'listening');
    const port = unused.address().port;
    await new Promise(resolve => unused.close(resolve));
    app = spawn(exe, [], { cwd: path.dirname(exe), stdio: 'ignore', env: { ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-address=127.0.0.1 --remote-debugging-port=' + port } });
    for (let attempt = 0; attempt < 70; attempt++) {
      if (app.exitCode !== null) throw new Error('Cloak exited ' + app.exitCode);
      try { browser = await chromium.connectOverCDP('http://127.0.0.1:' + port, {timeout:2000}); break; }
      catch { await pause(500); }
    }
    if (!browser) throw new Error('Installed WebView2 did not open.');
    for (let attempt = 0; attempt < 40; attempt++) {
      page = browser.contexts().flatMap(ctx => ctx.pages()).find(p => {
        try { const u = new URL(p.url()); return u.hostname === 'tauri.localhost' && !u.search; } catch { return false; }
      });
      if (page) break;
      await pause(500);
    }
    if (!page) throw new Error('Could not find the main Cloak window.');
    page.setDefaultTimeout(45000);
    await page.getByRole('button', { name:'Websites', exact:true }).click();
  }
  async function closeApp() {
    if (app && app.exitCode === null) {
      const stopped = once(app,'exit');
      app.kill();
      await stopped;
    }
    if (browser) await browser.close().catch(() => {});
    browser = page = app = undefined;
  }
  try {
    await launch();
    await page.getByRole('textbox', {name:'Website address'}).fill(source);
    await page.getByRole('button', {name:'Preview page'}).click();
    await page.getByText(marker, {exact:true}).waitFor();
    await page.getByRole('button', {name:'Save website'}).click();
    await page.getByText('Saved 1 page for offline reading.', {exact:true}).waitFor();
    await closeApp();
    await new Promise(resolve => site.close(resolve));
    await launch();
    await page.getByRole('button', {name:/Friend beta guide/}).click();
    await page.getByText(marker, {exact:true}).waitFor();
    await page.screenshot({path:path.join(proof,'offline-reader.png')});
    await page.getByRole('button', {name:'Private Cloud',exact:true}).click();
    const start = page.getByRole('button', {name:'Start Sealed VM',exact:true});
    await start.waitFor();
    const vmTitle = 'Windows HCS / Hyper-V Sealed MicroVM';
    const vm = page.getByText(vmTitle, {exact:true}).locator('../../..');
    await vm.getByRole('listitem').first().waitFor();
    const summary = page.getByText(vmTitle, {exact:true}).locator('..').locator('p').nth(1);
    const before = await summary.innerText();
    if (process.env.CLOAK_QA_TEST_HYPERV_GROUP === '1') {
      await start.click();
      const guestReply = /^Linux guest running \(Hyper-V runtime ID ([\da-f-]{36})\): cloak-sender returned TURN on port 8020\.$/i;
      const reply = vm.getByText(guestReply);
      const error = vm.getByRole('alert').first();
      await reply.or(error).first().waitFor({timeout:240000});
      if (await error.isVisible()) throw new Error('Hyper-V Administrators account could not boot the guest: ' + await error.innerText());
      const message = await reply.innerText();
      await page.screenshot({path:path.join(proof,'guest-running.png')});
      await vm.getByRole('button', {name:'Stop VM', exact:true}).click();
      const stopped = vm.getByText('Hyper-V MicroVM stopped (ready to start)', {exact:true});
      await stopped.waitFor({timeout:60000});
      await start.waitFor();
      await fs.writeFile(path.join(proof,'guest-boot.json'), JSON.stringify({
        runningSummary:message, runtimeId:guestReply.exec(message)[1], stopSummary:await stopped.innerText()
      },null,2));
    } else if (await start.isEnabled()) {
      await start.click();
      await Promise.race([
        vm.getByRole('alert').first().waitFor(),
        vm.getByRole('button', {name:'Stop VM',exact:true}).waitFor(),
        page.waitForFunction(({title,previous}) => {
          const label = Array.from(document.querySelectorAll('p')).find(p=>p.textContent.trim()===title);
          const summary = label?.nextElementSibling?.textContent.trim();
          return Boolean(summary && summary !== previous);
        },{title:vmTitle,previous:before})
      ]);
      if (process.env.CLOAK_QA_DESKTOP_FEATURES === '1') {
        await vm.getByRole('alert').filter({hasText:'add your account to Hyper-V Administrators, then sign out and back in.'}).waitFor();
      }
    } else {
      await fs.writeFile(path.join(proof,'vm-control.txt'),'Start Sealed VM disabled after preflight.');
    }
    await fs.writeFile(path.join(proof,'vm-screen.txt'), await page.locator('main').innerText());
    await page.screenshot({path:path.join(proof,'vm-screen.png')});
    await fs.writeFile(path.join(proof,'offline-read.json'),JSON.stringify({marker, sourceStopped:true, coldLaunch:true, readFromInstalledApp:true},null,2));
    if (process.env.CLOAK_QA_DESKTOP_FEATURES === '1') {
      const context = {
        getPage: () => page,
        restart: async () => { await closeApp(); await launch(); return page; },
        proofDir: proof, exe
      };
      const {verifyEngine} = require('./verify-win11-engine.cjs');
      const {verifyHistory} = require('./verify-win11-history.cjs');
      const ensureLocalModel = await verifyEngine(context);
      await verifyHistory({...context, ensureLocalModel});
    }
  } catch (err) {
    if (page) await fs.writeFile(path.join(proof,'failure-screen.txt'),await page.locator('body').innerText().catch(()=>''));
    throw err;
  } finally { if (site.listening) site.close(); await closeApp(); }
}
run(process.argv[2],process.argv[3]).catch(error => { console.error(error); process.exitCode=1; });
