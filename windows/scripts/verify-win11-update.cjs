// Exercises the installed Windows settings screen using a loopback feed and a disposable signing key.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { execFile, spawn } = require("node:child_process");
const { once } = require("node:events");
const { createReadStream } = require("node:fs");
const fs = require("node:fs/promises");
const http = require("node:http");
const path = require("node:path");
const { setTimeout: pause } = require("node:timers/promises");
const { promisify } = require("node:util");
const run = promisify(execFile);

async function sha256(file) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}

async function eventually(read, timeout = 60000) {
  const deadline = Date.now() + timeout;
  let lastError;
  while (Date.now() < deadline) {
    try { const value = await read(); if (value) return value; } catch (e) { lastError = e; }
    await pause(350);
  }
  throw new Error("Timed out waiting for the installed Windows update", { cause: lastError });
}

async function verify(exe, installer, kit, proof) {
  const target = JSON.parse(await fs.readFile(path.join(kit, "target.json"), "utf8"));
  const signature = (await fs.readFile(path.join(kit, "candidate.sig"), "utf8")).trim();
  assert.equal(await sha256(installer), target.installerSha256);
  const before = await sha256(exe);
  const url = "http://127.0.0.1:18747";
  const receipt = { result: "failed", target, bootstrapSha256: before, downloads: [] };
  let scenario = "tampered";
  const feed = http.createServer((req, res) => {
    if (req.url === "/latest.json") {
      const platform = { url: url + "/setup.exe", signature };
      res.writeHead(200, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      res.end(JSON.stringify({ version: scenario === "relabeled" ? "99.0.0" : target.version,
        platforms: { "windows-x86_64-nsis": platform } }));
    } else if (req.url === "/setup.exe") {
      receipt.downloads.push(scenario);
      res.writeHead(200, { "Content-Type": "application/octet-stream", "Cache-Control": "no-store" });
      if (scenario === "tampered") res.end("Damaged download");
      else createReadStream(installer).on("error", err => res.destroy(err)).pipe(res);
    } else { res.writeHead(404); res.end(); }
  });
  let app, browser, page;
  try {
    feed.listen(18747, "127.0.0.1");
    await once(feed, "listening");
    // Windows assigns a fresh port on this isolated test runner.
    const portProbe = http.createServer().listen(0, "127.0.0.1");
    await once(portProbe, "listening");
    const port = portProbe.address().port;
    await new Promise(resolve => portProbe.close(resolve));
    const connect = () => chromium.connectOverCDP("http://127.0.0.1:" + port, { timeout: 1500 });
    const launch = () => spawn(exe, [], { cwd: path.dirname(exe), stdio: "ignore", env: {
      ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        "--remote-debugging-address=127.0.0.1 --remote-debugging-port=" + port,
    } });
    async function settings() {
      if (!browser || !browser.isConnected()) browser = await eventually(connect);
      page = await eventually(() => browser.contexts().flatMap(c => c.pages()).find(p => {
        try { const u = new URL(p.url()); return u.hostname === "tauri.localhost" && !u.search; }
        catch { return false; }
      }));
      // The first screen and, on the first launch only, the welcome tour arrive together.
      await page.locator("nav[aria-label='Cloak sections']").waitFor({ state: "attached" });
      const tour = page.locator("dialog#welcome-tour");
      if (await tour.count()) {
        await tour.getByRole("button", { name: "Skip", exact: true }).click();
        await tour.waitFor({ state: "detached" });
      }
      await page.getByRole("button", { name: "General", exact: true }).click();
    }
    app = launch();
    await settings();
    await page.getByText("Installed version 0.0.1", { exact: true }).waitFor();
    async function install() {
      await page.getByRole("button", { name: "Check for updates", exact: true }).click();
      await page.getByRole("button", { name: "Install and restart", exact: true }).click();
    }
    for (scenario of ["tampered", "relabeled"]) {
      await install();
      await page.getByText("Cloak couldn’t verify or install the update. You can check again.", { exact: true }).waitFor({ timeout: 120000 });
      assert.equal(await sha256(exe), before);
      assert(receipt.downloads.includes(scenario));
      receipt[scenario + "Refused"] = true;
    }
    scenario = "valid";
    await install();
    await eventually(async () => (await sha256(exe)) === target.executableSha256, 240000);
    // Prove the installer reopened the app under this account before any test relaunch.
    receipt.restartedProcessId = await eventually(async () => {
      const { stdout } = await run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
        "Get-Process -Name regents-cloak -ErrorAction SilentlyContinue | Where-Object { $_.Id -ne [int]$env:CLOAK_BOOTSTRAP_PID -and $_.Path -eq $env:CLOAK_TEST_EXE } | Select-Object -First 1 -ExpandProperty Id"
      ], { env: { ...process.env, CLOAK_BOOTSTRAP_PID: String(app.pid), CLOAK_TEST_EXE: exe } });
      return Number(stdout.trim()) || false;
    }, 120000);
    if (browser.isConnected()) await browser.close().catch(() => {});
    try { browser = await eventually(connect, 10000); }
    catch {
      // A restarted WebView can omit the test debugging flags. Reopen to read Settings.
      process.kill(receipt.restartedProcessId);
      // A second launch hands over to a copy that is still running, so wait until it is gone.
      await eventually(() => { try { process.kill(receipt.restartedProcessId, 0); return false; } catch { return true; } }, 15000);
      app = launch(); browser = await eventually(connect);
    }
    await settings();
    await page.getByText("Installed version " + target.version, { exact: true }).waitFor();
    await page.screenshot({ path: path.join(proof, "updated-settings.png") });
    receipt.installedSha256 = await sha256(exe);
    receipt.result = "passed";
  } catch (error) {
    receipt.error = error.message;
    if (page && !page.isClosed()) {
      await fs.writeFile(path.join(proof, "updater-screen.txt"), await page.locator("body").innerText({ timeout: 3000 }).catch(() => ""));
    }
    throw error;
  } finally {
    await fs.writeFile(path.join(proof, "signed-update.json"), JSON.stringify(receipt, null, 2));
    if (browser) await browser.close().catch(() => {});
    if (app && app.exitCode === null) app.kill();
    feed.closeAllConnections();
    feed.close();
  }
}
verify(...process.argv.slice(2)).catch(err => { console.error(err); process.exitCode = 1; });
