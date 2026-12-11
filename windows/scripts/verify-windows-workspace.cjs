const assert = require("node:assert/strict");
const { spawn, execFile } = require("node:child_process");
const crypto = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs/promises");
const http = require("node:http");
const path = require("node:path");
const { setTimeout: pause } = require("node:timers/promises");
const { promisify } = require("node:util");
const runProcess = promisify(execFile);

const envelopeFormat = "sh.regents.cloak.library";
const associatedData = Buffer.from(envelopeFormat + "/1", "utf8");

// Decode the installed app’s export independently, without importing application code.
function openArchive(bytes, password) {
  const envelope = JSON.parse(bytes);
  assert.equal(envelope.format, envelopeFormat);
  assert.equal(envelope.version, 1);
  const salt = Buffer.from(envelope.salt, "base64"), nonce = Buffer.from(envelope.nonce, "base64");
  const encrypted = Buffer.from(envelope.ciphertext, "base64");
  assert.equal(salt.length, 16);
  assert.equal(nonce.length, 12);
  assert.ok(encrypted.length > 16);
  const key = crypto.pbkdf2Sync(password, salt, 600000, 32, "sha256");
  const cipher = crypto.createDecipheriv("aes-256-gcm", key, nonce);
  cipher.setAAD(associatedData);
  cipher.setAuthTag(encrypted.subarray(-16));
  return JSON.parse(Buffer.concat([cipher.update(encrypted.subarray(0, -16)), cipher.final()]));
}

function sourceFiles() {
  const marker = "SYNTHETIC-" + crypto.randomUUID();
  return new Map([
    ["Elm.md", "# Elm agreement\n\nThis contract renews automatically. Termination requires 60 days of written notice.\n" + marker + "\n"],
    ["Invoices.txt", "Invoices are billed every seven days. No delivery fee applies.\n"],
    ["records/Quarry.txt", "Quarry agreement\n\nAutomatic renewal applies unless either party gives 31 days of written notice. Billing occurs every 14 days.\n"],
  ]);
}

// Whether each launch of the installed app opened the welcome tour, in order.
const tours = [];

// The first screen and, on the first launch only, the welcome tour arrive together.
async function skipTour(page) {
  await page.locator("nav[aria-label='Cloak sections']").waitFor({ state: "attached" });
  const tour = page.locator("dialog#welcome-tour");
  const shown = await tour.waitFor({ state: "attached", timeout: 4000 }).then(() => true, () => false);
  if (shown) {
    await tour.getByRole("button", { name: /^(Close welcome|Skip)$/ }).click();
    await tour.waitFor({ state: "detached" });
  }
  return shown;
}

async function ensureDisclosureOpen(page, titlePattern) {
  const toggle = page.getByRole("button", { name: titlePattern });
  await toggle.waitFor();
  if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
}

async function launchInstalled(exe) {
  const { chromium } = require("playwright-core");
  const reservation = http.createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const port = reservation.address().port;
  await new Promise(resolve => reservation.close(resolve));
  const app = spawn(exe, [], { cwd: path.dirname(exe), stdio: "ignore", env: {
    ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-address=127.0.0.1 --remote-debugging-port=" + port,
  } });
  let browser, page;
  async function close() {
    if (app.exitCode === null && app.signalCode === null) {
      const exited = once(app, "exit");
      app.kill();
      await exited;
    }
    if (browser) await browser.close().catch(() => {});
  }
  try {
    for (let attempt = 0; attempt < 150; attempt++) {
      if (app.exitCode !== null) throw Error("Installed app exited before its window opened: " + app.exitCode);
      if (!browser) {
        try { browser = await chromium.connectOverCDP("http://127.0.0.1:" + port, { timeout: 1500 }); } catch {}
      }
      if (browser) {
        page = browser.contexts().flatMap(context => context.pages()).find(candidate => {
          try { const url = new URL(candidate.url()); return url.hostname === "tauri.localhost" && !url.search; } catch { return false; }
        });
      }
      if (page) break;
      await pause(400);
    }
    assert.ok(page, "The installed WebView2 workspace window must open");
    page.setDefaultTimeout(35000);
    tours.push(await skipTour(page));
    return { app, browser, page, close };
  } catch (error) {
    await close();
    throw error;
  }
}

async function chooseNative(app, action, filename, expectedTitle, mode = "choose") {
  await Promise.all([action(), runProcess("powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", path.join(__dirname, "workspace-dialog.ps1"),
      "-AppProcessId", String(app.pid), "-ChosenPath", filename, "-ExpectedTitle", expectedTitle, "-Mode", mode], { timeout: 55000 })]);
}

const qaPassphrase = "Cloak workspace synthetic archive passphrase";
const sha256 = data => crypto.createHash("sha256").update(data).digest("hex");

async function prepareInputs(proof) {
  const fixtureDir = path.join(proof, "inputs", "Agreements");
  const files = sourceFiles();
  for (const [relativePath, content] of files) {
    const destination = path.join(fixtureDir, relativePath);
    await fs.mkdir(path.dirname(destination), { recursive: true });
    await fs.writeFile(destination, content, { flag: "wx" });
  }
  // A private-key filename is not eligible for a Library collection, even with harmless text.
  await fs.writeFile(path.join(fixtureDir, "ignored.pem"), "Synthetic exclusion fixture only", { flag: "wx" });
  await fs.writeFile(path.join(fixtureDir, "binary.txt"), Buffer.from([0xff, 0xfe, 0x31]), { flag: "wx" });
  const expected = Object.fromEntries([...files].map(([name, text]) => [name, sha256(text)]));
  await fs.writeFile(path.join(proof, "windows-export.expected.json"), JSON.stringify({ password: qaPassphrase, files: expected }, null, 2));
  const macExpected = JSON.parse(await fs.readFile(path.join(__dirname, "mac-collection.expected.json"), "utf8"));
  const macArchive = path.join(fixtureDir, "mac-collection.cloaklibrary");
  await fs.copyFile(path.join(__dirname, "mac-collection.cloaklibrary"), macArchive);
  const macBytes = await fs.readFile(macArchive);
  checkSourceHashes(openArchive(macBytes, macExpected.password), macExpected.files);
  const corrupt = JSON.parse(macBytes);
  const bytes = Buffer.from(corrupt.ciphertext, "base64");
  bytes[bytes.length - 1] ^= 1;
  corrupt.ciphertext = bytes.toString("base64");
  const changedArchive = path.join(fixtureDir, "modified.cloaklibrary");
  await fs.writeFile(changedArchive, JSON.stringify(corrupt), { flag: "wx" });
  return { fixtureDir, files, expected, macArchive, macExpected, changedArchive };
}

function checkSourceHashes(payload, expected) {
  const files = Object.fromEntries(payload.files.map(file => [file.path, sha256(Buffer.from(file.data, "base64"))]));
  assert.equal(payload.files.length, Object.keys(files).length, "Duplicate archive paths");
  assert.deepEqual(files, expected, "Archive contents differ from the selected source bytes");
}

async function treeHashes(folder, relativeDir = "") {
  const files = {};
  for (const entry of await fs.readdir(path.join(folder, relativeDir), { withFileTypes: true })) {
    const relative = relativeDir ? relativeDir + "/" + entry.name : entry.name;
    assert.ok(entry.isDirectory() || entry.isFile(), "Unexpected restored filesystem entry");
    if (entry.isDirectory()) Object.assign(files, await treeHashes(folder, relative));
    else files[relative] = sha256(await fs.readFile(path.join(folder, relative)));
  }
  return files;
}

async function checkRestored(folder, expected) {
  const children = await fs.readdir(folder, { withFileTypes: true });
  assert.equal(children.length, 1, "Restore must publish one collection");
  assert.ok(children[0].isDirectory());
  assert.deepEqual(await treeHashes(path.join(folder, children[0].name)), expected, "Restored bytes must match the other platform's source bytes");
}

module.exports = { openArchive, sourceFiles, checkSourceHashes, treeHashes, checkRestored };

async function qualifyRecipePolicy(page, record) {
  const button = name => page.getByRole("button", {name, exact:true});
  // The Settings page can show its own "Settings" link, so the rail button is found by its place.
  const openSettings = () => page.locator("aside[aria-label='Primary navigation']").getByRole("button", {name:"Settings", exact:true}).click();
  const brief = "Find annual renewal dates for example@example.test.";
  const review = () => button("Review outgoing message").click();
  async function openBrief() {
    await button("Local").click();
    await page.getByRole("radio", { name: "Files", exact: true }).click();
    await page.getByRole("radio", { name: "Files & Search", exact: true }).click();
    await ensureDisclosureOpen(page, /Recipes & Offline Readiness/i);
    const details = page.locator("details").filter({ hasText: "Draft a recipe with NEAR" });
    if (!(await details.evaluate((el) => el.open))) await page.getByText("Draft a recipe with NEAR", { exact: true }).click();
    await page.getByLabel("Recipe brief", { exact: true }).fill(brief);
  }
  for (const mode of ["Local PC only", "zkAPI only"]) {
    await openSettings();
    await page.getByRole("radio", {name:mode, exact:true}).click();
    await openBrief();
    await review();
    await page.getByText(mode + " blocks cloud recipe drafting through NEAR.",{exact:true}).waitFor();
    assert.equal(await button("Send reviewed message").count(),0);
  }
  record("Both restricted privacy modes blocked cloud recipe drafting before send");
  await openSettings();
  await page.getByRole("radio", {name:"Cloud allowed",exact:true}).click();
  await button("Connected Apps").click();
  await page.getByLabel("Default route for Connected Apps").selectOption("local");
  await openBrief(); await review();
  await page.getByText("Select NEAR as the default route to draft a recipe.",{exact:true}).waitFor();
  await button("Connected Apps").click();
  await page.getByLabel("Default route for Connected Apps").selectOption("near");
  await openBrief(); await review();
  const outgoing = page.getByRole("region",{name:"Outgoing recipe request"});
  await outgoing.waitFor();
  const message = await outgoing.locator("pre").innerText();
  assert.match(message,/Find annual renewal dates/);
  assert.doesNotMatch(message,/Quarry|Elm agreement|example@example\.test/);
  await page.getByLabel("Recipe brief").fill("A changed synthetic brief");
  assert.equal(await button("Send reviewed message").count(),0);
  record("Cloud mode showed the protected outgoing brief, omitted Library sources and discarded approval after editing");
  const stale = await page.evaluate(async () => {
    const {invoke} = window.__TAURI_INTERNALS__;
    const brief = "Review a fictional renewal date";
    const preview = await invoke("recipe_review",{brief});
    await invoke("set_security_profile",{profile:"localOnly"});
    try { await invoke("recipe_send",{id:preview.id,brief}); return "accepted"; }
    catch (error) { return String(error); }
  });
  assert.match(stale,/review|block/i);
  record("Changing privacy mode invalidated the previously reviewed NEAR request");
}
const MAC_070_RECEIPT_FIXTURE = `{
  "build" : {
    "appleCDHash" : "abc123",
    "appleTeamID" : "367G3Z7G3J",
    "binarySHA256" : "deadbeef",
    "release" : "0.7.0",
    "securityProfile" : "Cloud allowed"
  },
  "bundleSHA256" : "2db0683a896e48311602406fff6d4df46ddf8c52a378da7a77e24459278122d1",
  "entries" : [
    {
      "destination" : "Venice AI · llama-3.3-70b",
      "modelName" : "llama-3.3-70b",
      "outgoingTextSHA256" : "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "priorTurnCount" : 2,
      "providerName" : "Venice AI",
      "receiptID" : "11111111-2222-4333-8444-55555555AAAA",
      "replacedKinds" : [
        "PERSON"
      ],
      "replacementCount" : 1,
      "restoredPlaceholderCount" : 1,
      "rewrittenLocally" : true,
      "sentAt" : "2026-12-06T16:25:00Z",
      "spendingDetail" : "0.014 DIEM",
      "spendingMethod" : "Venice API key",
      "transport" : "Tor · Venice AI",
      "usage" : {
        "computeValueMicroUSD" : 14500,
        "costSource" : "reported",
        "diemCreditsMicroUSD" : 14000,
        "fundingKind" : "account_credit",
        "note" : "Reported by Venice API key.",
        "railLabel" : "Venice account — DIEM / credits",
        "status" : "settled",
        "usdCreditsMicroUSD" : 500
      }
    }
  ],
  "exportedAt" : "2026-12-06T16:30:00Z",
  "redactionPolicy" : "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.",
  "schemaVersion" : 1
}`;

async function verifyTrustProofsAndCli({ page, cloak, proofDir, record }) {
  await page().keyboard.press("Control+,");
  await page().getByRole("heading", { name: "Settings", exact: true }).waitFor();
  await page().getByRole("radio", { name: "Status & Proofs", exact: true }).click();
  const aboutCard = page().locator("section").filter({ hasText: "Trust & Proofs" });
  await aboutCard.getByRole("button", { name: "Open…", exact: true }).click();
  const dialog = page().getByRole("dialog");
  await dialog.getByRole("heading", { name: "Trust & Proofs", exact: true }).waitFor();
  await dialog.getByText("Checking…", { exact: true }).waitFor({ state: "detached", timeout: 30000 });
  const text = await dialog.innerText();
  assert.match(text, /19 models \(89 configs\)/, "Trust & Proofs formal model count did not match main");
  assert.match(text, /6 VM checks · 0 undecided/, "Trust & Proofs Z3 count did not match main");
  assert.match(text, /needs no Regents account/i, "Trust & Proofs missing honest accountless posture");
  assert.match(text, /(Signed|Unsigned|Altered|Untrusted|Unchecked)/, "Trust & Proofs Release card missing Windows signature status");
  assert.match(text, /[0-9a-f]{12}/i, "Trust & Proofs Release card missing executable SHA-256 fingerprint");
  const testAlertBtn = dialog.getByRole("button", { name: "Test Alert", exact: true });
  await testAlertBtn.click();
  await testAlertBtn.waitFor({ timeout: 30000 });
  const afterAlert = await dialog.innerText();
  assert.match(
    afterAlert,
    /Windows accepted the test alert|Alerts from Cloak are off|Alerts are off|organization turned off|doesn't allow alerts|didn't show the test alert|Windows PowerShell/i,
    "Test Alert did not return an honest Windows notification result"
  );
  await page().screenshot({ path: path.join(proofDir, "trust-proofs.png") });
  await dialog.getByRole("button", { name: "Done", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  record("Trust & Proofs ran Windows PowerShell signature/alert checks and reported 19 formal models and 6 decisive VM checks");

  const trustStatus = JSON.parse((await runProcess(cloak, ["trust", "status", "--json"])).stdout);
  assert.match(trustStatus.executableSha256 || "", /^[0-9a-f]{64}$/, "cloak trust status missing 64-hex binary SHA-256");
  assert.equal(trustStatus.regentsAccountConnected, false);
  assert.match(trustStatus.regentsAccountSummary || "", /needs no Regents account/i);
  assert.equal(trustStatus.formalVerification.tlaModelCount, 19);
  assert.equal(trustStatus.formalVerification.tlaConfigCount, 89);
  assert.equal(trustStatus.formalVerification.z3EvaluatedCount, 6);
  assert.equal(trustStatus.formalVerification.z3UnsupportedCount, 0);

  const validReceipt = path.join(proofDir, "mac-070-receipt.json");
  const tamperedReceipt = path.join(proofDir, "mac-070-receipt-tampered.json");
  await fs.writeFile(validReceipt, MAC_070_RECEIPT_FIXTURE, "utf8");
  await fs.writeFile(
    tamperedReceipt,
    MAC_070_RECEIPT_FIXTURE.replace('"diemCreditsMicroUSD" : 14000', '"diemCreditsMicroUSD" : 14001'),
    "utf8"
  );
  const okVerify = JSON.parse((await runProcess(cloak, ["trust", "verify", validReceipt, "--json"])).stdout);
  assert.equal(okVerify.outcome, "intact");
  assert.equal(okVerify.usageTotals.usageEntryCount, 1);
  assert.equal(okVerify.usageTotals.totalDiemMicroUsd, 14000);
  const badVerify = await runProcess(cloak, ["trust", "verify", tamperedReceipt, "--json"]).catch(error => error);
  assert.equal(badVerify.code, 2, "Tampered Mac 0.7.0 receipt did not exit 2");
  assert.equal(JSON.parse(badVerify.stdout).outcome, "altered");
  record("Installed cloak trust status and trust verify proved cross-platform Mac 0.7.0 Entry.usage integrity on Windows");
}

async function run(exe, proofDir) {
  const proof = { passed: false, checks: [], driverArchitecture: process.arch };
  const resultFile = path.join(proofDir, "workspace-results.json");
  let input;
  let current;
  const page = () => current.page;
  const button = name => page().getByRole("button", { name, exact: true });
  function record(check) { proof.checks.push(check); }
  async function openFilesSearch() {
    await button("Local").click();
    await page().getByRole("radio", { name: "Files", exact: true }).click();
    await page().getByRole("radio", { name: "Files & Search", exact: true }).click();
    await page().getByRole("textbox", { name: "Search question", exact: true }).waitFor();
  }
  async function openBackupRestore() {
    await button("Local").click();
    await page().getByRole("radio", { name: "Offline Packs", exact: true }).click();
    await page().getByRole("radio", { name: "Backup & Restore", exact: true }).click();
  }
  async function launchLibrary() {
    current = await launchInstalled(exe);
    await openFilesSearch();
  }
  async function search(query) {
    await page().getByRole("textbox", { name: "Search question", exact: true }).fill(query);
    await button("Search").click();
  }
  async function setPassphrase(passphrase) { await page().getByLabel("Archive passphrase", { exact: true }).fill(passphrase); }
  async function openRestore(archive) {
    await chooseNative(current.app, () => button("Restore collection…").click(), archive, "Open encrypted collection");
  }
  async function completeRestore(archive, parent) {
    await fs.mkdir(parent, { recursive: false });
    // The save destination dialog follows decryption, after the source dialog closes.
    await openRestore(archive);
    await chooseNative(current.app, async () => {}, parent, "Choose restore destination");
    await page().getByRole("status").filter({hasText: /^Restored Cloak Library /}).waitFor();
  }
  const registeredCollections = () => page().getByRole("combobox", {name: "Collection", exact: true}).locator("option").allTextContents();
  async function restoreOutputs() {
    const entries = await fs.readdir(proofDir, { recursive: true, withFileTypes: true });
    return entries.filter(entry => entry.isDirectory() && /^(Cloak Library |\.cloak-restore-)/.test(entry.name))
      .map(entry => path.join(entry.parentPath, entry.name)).sort();
  }
  async function rejectedArchive(archive, password, stage) {
    const before = await registeredCollections();
    const diskBefore = await restoreOutputs();
    await setPassphrase(password);
    await openRestore(archive);
    await page().getByRole("alert").filter({ hasText: /passphrase|authentication|archive.*changed|decrypt|damaged/i }).waitFor();
    assert.deepEqual(await registeredCollections(), before, "An unsuccessful restore registered a collection");
    assert.deepEqual(await restoreOutputs(), diskBefore, "An unsuccessful restore wrote collection output");
    record(stage);
  }
  try {
    input = await prepareInputs(proofDir);
    // The `cloak` command is installed beside the app and talks to it only while it is open.
    const cloak = path.join(path.dirname(exe), "cli", "cloak.exe");
    const closed = await runProcess(cloak, ["status", "--json"]).catch(error => error);
    assert.equal(closed.code, 1, "The cloak command did not exit 1 while the app was closed.");
    assert.equal(JSON.parse(closed.stdout).error, "not_running", "The cloak command did not report a closed app.");
    await launchLibrary();
    record("Installed Tauri Library opened");
    const open = JSON.parse((await runProcess(cloak, ["status", "--json"])).stdout);
    assert.equal(open.status.state, "paused", "A freshly opened app did not report Paused to the cloak command.");
    record("The installed cloak command reported a closed app, then read the open app's status");
    await chooseNative(current.app, () => button("Add folder").click(), input.fixtureDir, "Select local folder or Obsidian vault");
    const collection = page().getByRole("combobox", { name: "Collection", exact: true });
    const fixtureOption = collection.getByRole("option", { name: /Agreements/i });
    await fixtureOption.waitFor({ state: "attached" });
    await collection.selectOption(await fixtureOption.getAttribute("value"));
    await search("written notice");
    const elm = page().getByRole("button", { name: /Elm\.md/i }).first();
    await elm.waitFor();
    await elm.click();
    const original = page().getByRole("region", { name: "Original passage", exact: true });
    await original.getByText(/60 days of written notice/i).waitFor();
    await original.getByText(/Elm\.md/i).waitFor();
    record("Search found a cited passage, and the citation opened the expected agreement");
    await page().screenshot({ path: path.join(proofDir, "library-answer.png") });
    await button("Close passage").click();
    await button("Renewal report").click();
    const articleFor = name => page().getByRole("article").filter({has: page().getByRole("heading", { name, exact: true })});
    await articleFor("records/Quarry.txt").getByText(/31 days of written notice/i).waitFor();
    await articleFor("Elm.md").getByText(/60 days of written notice/i).waitFor();
    await articleFor("Invoices.txt").getByText(/no matching clause/i).waitFor();
    const report = await page().locator("main").innerText();
    assert.match(report, /Elm\.md/i);
    assert.match(report, /Quarry\.txt/i);
    record("Built-in renewal report found both notice periods and distinguished an invoice with no renewal clause");
    await fs.writeFile(path.join(proofDir, "renewal-report.txt"), report);
    await ensureDisclosureOpen(page(), /Recipes & Offline Readiness/i);
    await button("Check selected jobs").click();
    await page().getByRole("listitem").filter({hasText: /^Document search ready.*Opened the matching original passage/}).waitFor();
    await page().getByRole("listitem").filter({hasText: /^Renewal review ready.*3 sources.*Opened a cited clause/}).waitFor();
    await page().getByRole("checkbox", {name: "Renewal review", exact: true}).uncheck();
    await page().getByRole("textbox", {name: "Search question", exact: true}).fill("Huckleberry");
    await button("Check selected jobs").click();
    await page().getByRole("listitem").filter({hasText: /^Document search needs attention.*No source matched/}).waitFor();
    assert.equal(await page().getByRole("listitem").filter({hasText: /^Renewal review/}).count(), 0);

    record("Offline readiness opened a real search result and renewal clause, reported a missing match, and skipped the unselected job");
    await openBackupRestore();
    const exported = path.join(proofDir, "windows-export.cloaklibrary");
    await setPassphrase(qaPassphrase);
    const originalArchives = new Set((await fs.readdir(input.fixtureDir)).filter(name => name.endsWith(".cloaklibrary")));
    await chooseNative(current.app, () => button("Export collection…").click(), "Collection.cloaklibrary", "Export encrypted collection", "accept-default");
    await page().getByRole("status").filter({hasText: /^Encrypted collection saved\./}).waitFor();
    const created = (await fs.readdir(input.fixtureDir)).filter(name => name.endsWith(".cloaklibrary") && !originalArchives.has(name));
    assert.deepEqual(created, ["Collection.cloaklibrary"], "Saving with the displayed filename must create just that archive");
    await fs.copyFile(path.join(input.fixtureDir, created[0]), exported);
    const bytes = await fs.readFile(exported);
    checkSourceHashes(openArchive(bytes, qaPassphrase), input.expected);
    assert.throws(() => openArchive(bytes, qaPassphrase + "-incorrect"));
    for (const [name, content] of input.files) {
      assert.ok(!bytes.includes(Buffer.from(name)) && !bytes.includes(Buffer.from(content)), "Plain names or bodies in export");
    }
    proof.exportSha256 = sha256(bytes);
    record("Independent reader decrypted the Windows archive; every eligible source byte matched");
    await rejectedArchive(input.macArchive, qaPassphrase + "-incorrect", "Wrong passphrase rejected");
    await rejectedArchive(input.changedArchive, input.macExpected.password, "Modified authentication tag rejected");
    const restoreParent = path.join(proofDir, "mac-restore");
    await setPassphrase(input.macExpected.password);
    const beforeCancel = await registeredCollections();
    const diskBeforeCancel = await restoreOutputs();
    await openRestore(input.macArchive);
    await chooseNative(current.app, async () => {}, "unused", "Choose restore destination", "cancel");
    await button("Restore collection…").waitFor();
    assert.deepEqual(await registeredCollections(), beforeCancel, "Cancelled restore registered a collection");
    assert.deepEqual(await restoreOutputs(), diskBeforeCancel, "Cancelling created collection output");
    record("Cancelled a valid restore at its native destination picker without adding a collection");
    await completeRestore(input.macArchive, restoreParent);
    await checkRestored(restoreParent, input.macExpected.files);
    assert.equal((await registeredCollections()).length, beforeCancel.length + 1, "Exactly one collection was restored");
    const selection = page().locator("select option:checked").filter({hasText: /^Cloak Library /});
    await selection.waitFor({state: "attached"});
    await openFilesSearch();
    await search("written notice");
    await page().getByRole("button", {name: /Elm\.txt/i}).click();
    await page().getByRole("region", {name: "Original passage"}).getByText(/41 days/i).waitFor();
    await search("Quarry");
    await page().getByRole("status").filter({hasText: /^No matching passages/}).waitFor();
    record("Imported Mac passages were searchable; a term unique to another approved folder produced no results");
    record("Windows restored the macOS-produced archive with identical nested paths and file contents");
    await current.close();
    current = undefined;
    await launchLibrary();
    await page().getByRole("combobox", { name: "Collection", exact: true }).getByRole("option", { name: /Agreements/i }).waitFor({ state: "attached" });
    record("Approved collection remained available after a cold launch");
    // The Windows folder watcher holds a handle while the app is running. Exercise
    // a folder changed between launches, then reopen the stored registration.
    await current.close();
    current = undefined;
    const parent = path.dirname(input.fixtureDir);
    const originalParent = path.join(proofDir, "unchanged-synthetic-sources");
    async function moveClosedFolder(from, to) {
      for (let attempt = 0; ; attempt++) {
        try { await fs.rename(from, to); return; }
        catch (error) {
          if (attempt === 15 || !["EBUSY", "EPERM", "EACCES"].includes(error.code)) throw error;
          await pause(250);
        }
      }
    }
    await moveClosedFolder(parent, originalParent);
    try {
      await fs.symlink(originalParent, parent, "junction");
      try {
        await launchLibrary();
        const storedCollection = page().getByRole("combobox", {name: "Collection", exact: true});
        await storedCollection.selectOption({label: "Agreements"});
        await search("written notice");
        await page().getByRole("alert").filter({hasText: /approved folder changed/i}).waitFor();
        assert.equal(await page().getByRole("article").count(), 0);
        record("A junction pointing to the same synthetic sources was rejected before search returned any passage");
      } finally {
        if (current) { await current.close(); current = undefined; }
        await fs.unlink(parent);
      }
    } finally {
      await moveClosedFolder(originalParent, parent);
    }
    await launchLibrary();
    const chooseAgreements = async () => {
      const selected = page().getByRole("combobox", {name:"Collection",exact:true});
      await selected.selectOption({label:"Agreements"});
      await page().getByRole("textbox",{name:"Search question",exact:true}).fill("Elm termination notice");
    };
    await chooseAgreements();
    const stopped = Date.now();
    await button("Ask local model").click();
    await page().getByRole("alert").filter({hasText:"Start an installed model"}).waitFor({timeout:5000});
    proof.stoppedModelMilliseconds = Date.now() - stopped;
    record("The installed app reported a stopped local model within five seconds");
    await qualifyRecipePolicy(page(), record);
    let toolsError;
    try { await require("./verify-workspace-tools.cjs").runTools({page:page(),app:current.app,proofDir,record,chooseNative}); }
    catch (error) { toolsError = error; }
    const starterModel = "SmolLM2 360M Instruct";
    async function ensureLocalModel() {
      await button("Local").click();
      await page().getByRole("radio", { name: "Models", exact: true }).click();
      const start = button("Start " + starterModel);
      const serving = page().getByText("Serving", {exact:true}).first();
      await start.or(serving).first().waitFor();
      if (await start.isVisible()) await start.click();
      await serving.waitFor({timeout:120000});
    }
    await ensureLocalModel();
    await openFilesSearch();
    await chooseAgreements();
    await button("Ask local model").click();
    await page().getByRole("status").filter({hasText:"SmolLM2 uses Library text search. Showing matching passages."}).waitFor();
    await page().getByRole("button",{name:/Elm\.md/i}).first().waitFor();
    record("The starter model showed ordinary Library text matches and identified how to enable model selection");
    await require("./verify-win11-history.cjs").verifyHistory({
      getPage: page, proofDir, ensureLocalModel,
      restart: async () => { await current.close(); current = await launchInstalled(exe); },
    });
    record("Chat kept several saved chats across restarts, protected by Windows, and recovered a failed turn");
    assert.deepEqual(tours.map(Number), [1, ...Array(tours.length - 1).fill(0)], "The welcome tour must open on the first launch and on no later one");
    record("The welcome tour opened by itself on the first launch only, across " + tours.length + " launches");
    await page().keyboard.press("Control+,");
    await page().getByRole("heading", { name: "Settings", exact: true }).waitFor();
    await page().keyboard.press("Control+/");
    await page().locator("dialog#welcome-tour").getByRole("button", { name: /^(Close welcome|Skip)$/ }).waitFor();
    await page().keyboard.press("Escape");
    await page().locator("dialog#welcome-tour").waitFor({ state: "detached" });
    await page().keyboard.press("Control+1");
    await page().locator("#chat-composer").waitFor();
    record("Ctrl+, opened Settings, Ctrl+/ opened the welcome tour, Escape closed it and Ctrl+1 opened Chat");
    await button("Local").click();
    await page().getByRole("radio", { name: "Models", exact: true }).click();
    await button("Stop Model").click();
    await button("Stop Model").waitFor({state:"hidden"});
    await button("Download Qwen3 4B").click();
    await button("Start Qwen3 4B").waitFor({timeout:480000});
    await button("Start Qwen3 4B").click();
    await page().getByText("Serving",{exact:true}).waitFor({timeout:180000});
    await openFilesSearch();
    await chooseAgreements();
    await button("Ask local model").click();
    await page().getByRole("status").filter({hasText:"The local model selected these original passages."}).waitFor({timeout:150000});
    await page().getByRole("button",{name:/Elm\.md/i}).first().click();
    await page().getByRole("region",{name:"Original passage"}).getByText(/60 days of written notice/).waitFor();
    record("The installed Nanocode helper selected the original Elm agreement using the downloaded Qwen3 4B model and bundled engine");
    await require("./verify-win11-history.cjs").verifySettings({
      getPage: page, record,
      restart: async () => { await current.close(); current = await launchInstalled(exe); },
    });
    await verifyTrustProofsAndCli({ page, cloak, proofDir, record });
    await require("./verify-win11-runtime-subsystems.cjs").verifyRuntimeSubsystems({
      getPage: page,
      getBrowser: () => current.browser,
      restart: async () => { await current.close(); current = await launchInstalled(exe); },
      proofDir,
      record,
    });
    // `cloak start` opens a closed Cloak in the tray and returns its answer. Under Local PC only that
    // answer is a refusal, so nothing else starts.
    await page().evaluate(() => window.__TAURI_INTERNALS__.invoke("set_security_profile", { profile: "localOnly" }));
    await current.close();
    current = undefined;
    const started = await runProcess(cloak, ["start", "--json"]).catch(error => error);
    try {
      assert.equal(started.code, 1, "cloak start was not refused under Local PC only: " + started.stdout);
      const answer = JSON.parse(started.stdout);
      assert.equal(answer.refusal, "local_only", "cloak start did not open Cloak and return its refusal: " + started.stdout);
      const opened = JSON.parse((await runProcess(cloak, ["status", "--json"])).stdout);
      assert.equal(opened.status.state, "paused", "The Cloak that cloak start opened did not stay open.");
    } finally {
      // Cloak was closed before `cloak start`, so every Cloak running now is the one it opened.
      const running = (await runProcess("tasklist", ["/FI", "IMAGENAME eq regents-cloak.exe", "/FO", "CSV", "/NH"])).stdout;
      for (const [, pid] of running.matchAll(/^"regents-cloak\.exe","(\d+)"/gm)) {
        await runProcess("taskkill", ["/PID", pid, "/T", "/F"]);
      }
    }
    record("cloak start opened a closed Cloak in the tray, returned its answer and left it open");
    if (toolsError) throw toolsError;
    proof.passed = true;
  } catch (error) {
    proof.error = error.message;
    if (current) {
      await fs.writeFile(path.join(proofDir, "workspace-failure-screen.txt"), await page().locator("body").innerText().catch(() => ""));
      await page().screenshot({ path: path.join(proofDir, "workspace-failure.png"), timeout: 3000 }).catch(() => {});
    }
    throw error;
  } finally {
    if (current) await current.close();
    await fs.writeFile(resultFile, JSON.stringify(proof, null, 2));
  }
}

if (require.main === module) {
  run(process.argv[2], process.argv[3]).catch(error => { console.error(error); process.exitCode = 1; });
}
