const assert = require("node:assert/strict");
const { execFile } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { promisify } = require("node:util");

const runProcess = promisify(execFile);

const DPAPI_HEADER = Buffer.from("01000000d08c9ddf0115d1118c7a00c04fc297eb", "hex");
const SYSTEM_POWERSHELL = path.join(
  process.env.SystemRoot || "C:\\Windows",
  "System32",
  "WindowsPowerShell",
  "v1.0",
  "powershell.exe"
);
const ALLOWED_WINDOWS_REFUSALS = new Set([
  "DisabledForApplication",
  "DisabledForUser",
  "DisabledByGroupPolicy",
  "DisabledByManifest",
]);
const FORBIDDEN_ACL_SIDS = new Set([
  "S-1-1-0",       // Everyone
  "S-1-5-32-545",  // BUILTIN\Users
  "S-1-5-11",      // Authenticated Users
]);

/**
 * Extracts the verbatim Rust `const SCHEDULE_SCRIPT: &str = "...";` string literal
 * from `windows/src-tauri/src/expiry_care.rs`, resolving Rust `\<newline><indent>`
 * line continuations without altering any PowerShell code.
 */
function extractScheduleScript(rustSource) {
  const match = rustSource.match(/const\s+SCHEDULE_SCRIPT:\s*&str\s*=\s*"([\s\S]*?)";/);
  assert.ok(match, "Could not locate const SCHEDULE_SCRIPT in expiry_care.rs");
  return match[1].replace(/\\\r?\n[ \t]*/g, "");
}

async function runWindowsPowerShell51(script, extraEnv = {}) {
  const { stdout, stderr } = await runProcess(
    SYSTEM_POWERSHELL,
    [
      "-NoLogo",
      "-NoProfile",
      "-NonInteractive",
      "-WindowStyle",
      "Hidden",
      "-Command",
      script,
    ],
    {
      env: { ...process.env, ...extraEnv },
      timeout: 30000,
      windowsHide: true,
    }
  );
  return {
    stdout: String(stdout || "").replace(/^\uFEFF/, "").trim(),
    stderr: String(stderr || "").trim(),
  };
}

async function inspectNtfsOwnerOnlyAcl(filePath) {
  const script = `
$ErrorActionPreference = 'Stop'
$target = $env:CLOAK_ACL_TARGET
$currentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$acl = [System.IO.File]::GetAccessControl($target)
$accessRules = $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])
$rules = @($accessRules | ForEach-Object {
  $sid = $_.IdentityReference.Value
  $identity = $sid
  try { $identity = $_.IdentityReference.Translate([System.Security.Principal.NTAccount]).Value } catch {}
  [ordered]@{
    identity = $identity
    sid = $sid
    rights = [string]$_.FileSystemRights
    controlType = [string]$_.AccessControlType
    isInherited = [bool]$_.IsInherited
  }
})
$icaclsText = [string]::Join([Environment]::NewLine, @(& "$env:SystemRoot\\System32\\icacls.exe" $target))
[ordered]@{
  path = $target
  currentUserSid = $currentSid
  areAccessRulesProtected = [bool]$acl.AreAccessRulesProtected
  rules = $rules
  icacls = $icaclsText.Trim()
} | ConvertTo-Json -Depth 5
`;
  const { stdout } = await runWindowsPowerShell51(script, { CLOAK_ACL_TARGET: filePath });
  const info = JSON.parse(stdout);
  assert.equal(
    info.areAccessRulesProtected,
    true,
    `NTFS DACL on ${filePath} must have inheritance disabled (AreAccessRulesProtected=true): ${info.icacls}`
  );
  assert.ok(
    Array.isArray(info.rules) && info.rules.length >= 1,
    `NTFS DACL on ${filePath} must grant access to the owner: ${info.icacls}`
  );
  const nonOwnerSids = info.rules
    .map((r) => r.sid)
    .filter((sid) => sid !== info.currentUserSid);
  assert.deepEqual(
    nonOwnerSids,
    [],
    `NTFS DACL on ${filePath} granted non-owner SID(s) ${JSON.stringify(nonOwnerSids)}: ${info.icacls}`
  );
  const forbidden = info.rules.filter((r) => FORBIDDEN_ACL_SIDS.has(r.sid));
  assert.deepEqual(
    forbidden,
    [],
    `NTFS DACL on ${filePath} exposed file to broad group: ${info.icacls}`
  );
  return info;
}

async function scanDirectoryForPlaintext(rootDir, needles) {
  const scannedFiles = [];
  async function walk(dir, depth) {
    if (depth > 3) return;
    let entries;
    try {
      entries = await fs.readdir(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const fullPath = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (/^(models|llama|guest|webview|EBWebView|cache)/i.test(entry.name)) continue;
        await walk(fullPath, depth + 1);
      } else if (entry.isFile()) {
        const stat = await fs.stat(fullPath).catch(() => null);
        if (!stat || stat.size === 0 || stat.size > 20 * 1024 * 1024) continue;
        const bytes = await fs.readFile(fullPath).catch(() => null);
        if (!bytes) continue;
        scannedFiles.push(path.relative(rootDir, fullPath));
        for (const needle of needles) {
          for (const enc of ["utf8", "utf16le"]) {
            assert.ok(
              !bytes.includes(Buffer.from(needle, enc)),
              `Found plaintext secret (${enc}) in ${fullPath}`
            );
          }
        }
      }
    }
  }
  await walk(rootDir, 0);
  return scannedFiles.sort();
}

async function verifyWebView2AndProdGate({ getPage, getBrowser, proofDir, record }) {
  const page = getPage();
  const consoleErrors = [];
  const pageErrors = [];
  const onConsole = (msg) => {
    if (msg.type() === "error") consoleErrors.push(`[main] ${msg.text()}`);
  };
  const onPageError = (err) => pageErrors.push(`[main] ${err?.message || String(err)}`);
  page.on("console", onConsole);
  page.on("pageerror", onPageError);

  const button = (name) => page.getByRole("button", { name, exact: true });
  const summary = {
    prodPrivateFundsBetaGated: false,
    screensWalked: [],
    trayPanelInspected: false,
    trayPanelTextSample: null,
    consoleErrorCount: 0,
    pageErrorCount: 0,
  };

  try {
    // 1. Public beta Cloak Private Funds verification: dev toggle stays off, sidebar exposes Private Funds, mandatory Beta Terms gate blocks wallet use until signed.
    const shieldedDev = await page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("shielded_wallet_dev_status")
    );
    assert.equal(
      shieldedDev.devToggleAvailable,
      false,
      `Expected devToggleAvailable=false in prod build, got ${JSON.stringify(shieldedDev)}`
    );
    assert.equal(
      shieldedDev.enabled,
      true,
      `Expected Cloak Private Funds public-beta enabled=true in 0.9.4 prod build, got ${JSON.stringify(shieldedDev)}`
    );
    const navPrivateFundsBtn = page
      .locator("nav[aria-label='Cloak sections']")
      .getByRole("button", { name: /^Private Funds$/i });
    assert.equal(await navPrivateFundsBtn.count(), 1, "Private Funds missing from sidebar in 0.9.4 prod run");
    await navPrivateFundsBtn.click();
    await page.getByRole("heading", { name: "Cloak Private Funds Beta Terms", exact: true }).waitFor();
    summary.prodPrivateFundsBetaGated = true;
    summary.shieldedDevStatus = shieldedDev;
    summary.screensWalked.push("Private Funds (Cloak Private Funds Beta Terms gate)");

    // 2. Settings (Preferences, Supertonic 3 opt-in, Developer preview absent).
    await page.keyboard.press("Control+,");
    await page.getByRole("heading", { name: "Settings", exact: true }).waitFor();
    const generalText = await page.locator("main").innerText();
    assert.doesNotMatch(
      generalText,
      /Developer preview|CLOAK_SHIELDED_WALLET_DEV/,
      "Developer preview toggle leaked into default prod Settings view"
    );
    // Switch to Cloud allowed via the real UI radio so React state + Rust state stay in sync.
    await page.getByRole("radio", { name: "Cloud allowed", exact: true }).click();
    await page.getByRole("radio", { name: "Cloud allowed", exact: true, checked: true }).waitFor();
    // Row 36: Supertonic 3 offline neural voice must stay strictly opt-in (zero silent download).
    const offlineVoice = await page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("get_offline_voice_status")
    );
    assert.equal(offlineVoice.state, "notDownloaded", `Expected Supertonic 3 notDownloaded by default, got ${JSON.stringify(offlineVoice)}`);
    assert.equal(offlineVoice.downloadedBytes, 0, "Supertonic 3 must not download bytes silently");
    assert.equal(offlineVoice.totalBytes, 398_653_248, "Supertonic 3 manifest size mismatch");
    assert.equal(
      offlineVoice.revision,
      "3cadd1ee6394adea1bd021217a0e650ede09a323",
      "Supertonic 3 pinned Hugging Face revision mismatch"
    );
    assert.equal(offlineVoice.voiceName, "F1");
    assert.equal(offlineVoice.loaded, false);
    const supertonicSwitch = page.getByRole("switch", {
      name: "Use downloaded neural voice (Supertonic 3)",
      exact: true,
    });
    await supertonicSwitch.waitFor();
    assert.equal(
      await supertonicSwitch.isDisabled(),
      true,
      "Supertonic 3 switch must remain disabled until the voice bundle is downloaded"
    );
    await button("Download 398.7 MB").waitFor();
    summary.offlineVoiceStatus = offlineVoice;
    summary.screensWalked.push("Settings (Preferences + Supertonic 3 opt-in + no dev preview)");

    // 3. Local (Models, Inbox & Profile [Private Inbox | AI Profile | Memory & Projects], Files).
    await button("Local").click();
    const localTabs = page.getByRole("radiogroup", { name: "Local section", exact: true });
    await localTabs.getByRole("radio", { name: "Models", exact: true }).click();
    await page.getByRole("heading", { name: "Built-in Models", exact: true }).waitFor();
    await localTabs.getByRole("radio", { name: "Inbox & Profile", exact: true }).click();
    await page.getByRole("radio", { name: "Private Inbox", exact: true }).click();
    await page.getByRole("radio", { name: "AI Profile", exact: true }).click();
    await page.getByRole("heading", { name: "AI Profile", exact: true }).first().waitFor();
    await page.getByRole("radio", { name: "Memory & Projects", exact: true }).click();
    const aiProfileSwitch = page.getByRole("switch", { name: "Portable AI Profile", exact: true });
    await aiProfileSwitch.waitFor();
    const initialChecked = (await aiProfileSwitch.getAttribute("aria-checked")) === "true";
    await aiProfileSwitch.click();
    await page
      .getByRole("switch", { name: "Portable AI Profile", exact: true, checked: !initialChecked })
      .waitFor();
    await aiProfileSwitch.click();
    await page
      .getByRole("switch", { name: "Portable AI Profile", exact: true, checked: initialChecked })
      .waitFor();
    await button("Version History…").click();
    const historyDialog = page.getByRole("dialog");
    await historyDialog.getByRole("heading", { name: "Knowledge Version History", exact: true }).waitFor();
    await page.keyboard.press("Escape");
    await historyDialog.waitFor({ state: "detached" });
    await localTabs.getByRole("radio", { name: "Files", exact: true }).click();
    summary.screensWalked.push("Local (Models | Inbox & Profile [Private Inbox, AI Profile, Memory & Projects, Version History] | Files)");

    // 4. Chat + Surplus route + searchable Surplus model filter.
    await button("Chat").click();
    await page.locator("#chat-composer").waitFor();
    const surplusRouteBtn = page
      .getByRole("group", { name: "Chat execution route", exact: true })
      .getByRole("button", { name: /^Surplus/ });
    await surplusRouteBtn.waitFor();
    await surplusRouteBtn.click();
    const surplusSearch = page.getByRole("searchbox", { name: "Filter Surplus models", exact: true });
    await surplusSearch.waitFor();
    await surplusSearch.fill("deepseek");
    await surplusSearch.fill("");
    await page.screenshot({ path: path.join(proofDir, "chat-surplus-071-win11.png") });
    summary.screensWalked.push("Chat (Surplus route + searchable model filter)");

    // 5. Connected Apps (Secret Firewall Demo 0 bytes sent + Live Activity + Permissions).
    await button("Connected Apps").click();
    await button("Test Secret Block").click();
    const demoStatus = page
      .getByRole("region", { name: "Cloak Firewall", exact: true })
      .getByRole("status")
      .filter({ hasText: /0 bytes sent/i });
    await demoStatus.waitFor({ timeout: 15000 });
    await demoStatus.getByText(/Masked:/i).waitFor();
    await demoStatus.getByText(/Restored:/i).waitFor();
    await page.screenshot({ path: path.join(proofDir, "secret-firewall-demo-win11.png") });
    // Row 42: On-device Smart masking (NewmeanPII) must stay opt-in (zero silent download).
    const neuralPii = await page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("get_neural_pii_status")
    );
    assert.equal(
      neuralPii.status?.state,
      "notDownloaded",
      `Expected Smart masking notDownloaded by default, got ${JSON.stringify(neuralPii)}`
    );
    assert.equal(neuralPii.isInstalledOnDisk, false, "NewmeanPII must not download silently");
    assert.equal(neuralPii.isLoaded, false, "NewmeanPII must not load silently");
    assert.ok(neuralPii.totalBytes > 10_000_000, `Unexpected NewmeanPII size: ${neuralPii.totalBytes}`);
    summary.neuralPiiStatus = neuralPii;
    const appsTabs = page.getByRole("radiogroup", { name: "Connected Apps section", exact: true });
    await appsTabs.getByRole("radio", { name: "Live Activity", exact: true }).click();
    await page.locator("#unified-activity-heading").waitFor();
    await appsTabs.getByRole("radio", { name: "Permissions", exact: true }).click();
    await page.getByText("Read Portable AI Profile", { exact: true }).first().waitFor();
    await appsTabs.getByRole("radio", { name: "Apps & Rules", exact: true }).click();
    summary.screensWalked.push("Connected Apps (Secret Firewall Demo 0 bytes sent + Smart masking opt-in + Live Activity + Permissions)");

    // 6. Cloud & Credits (Wallet Terms gate -> AI Credits + Cloud Spend & Activity + Surplus tab).
    await button("Cloud & Credits").click();
    const walletTermsHeading = page.getByRole("heading", { name: "Wallet Terms", exact: true });
    const spendHeading = page.getByRole("heading", { name: /Cloud Spend & Activity/i }).first();
    await walletTermsHeading.or(spendHeading).waitFor();
    if (await walletTermsHeading.isVisible()) {
      const checks = page.locator("section[aria-labelledby='wallet-terms-heading'] input[type='checkbox']");
      await checks.nth(0).check();
      await checks.nth(1).check();
      await button("Sign & Continue").click();
    }
    await spendHeading.waitFor();
    const spendSection = page.locator("section[aria-labelledby='cloud-spend-activity-heading']");
    await spendSection
      .getByRole("radiogroup", { name: "Spend activity provider filter", exact: true })
      .getByRole("radio", { name: "Surplus", exact: true })
      .click();
    const cloudTabs = page.getByRole("radiogroup", { name: "Cloud & Credits section", exact: true });
    await cloudTabs.getByRole("radio", { name: "Surplus", exact: true }).click();
    await page.getByRole("heading", { name: /Surplus Intelligence/i }).first().waitFor();
    // Zero-network verification of Venice DIEM / account credit / wallet spend separation & tray glance.
    const spendSummary = await page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("get_cloud_spend_summary", { timeframe: "month", providerFilter: "all" })
    );
    assert.equal(typeof spendSummary.diemCreditsMicroUsd, "number");
    assert.equal(typeof spendSummary.accountCreditsUsdMicroUsd, "number");
    assert.equal(typeof spendSummary.walletStablecoinMicroUsd, "number");
    assert.equal(typeof spendSummary.totalComputeMicroUsd, "number");
    assert.ok(Array.isArray(spendSummary.providerBreakdowns), "providerBreakdowns must be an array");
    const trayGlance = await page.evaluate(async () =>
      (await window.__TAURI_INTERNALS__.invoke("get_app_state"))?.trayCreditGlance ?? null
    );
    assert.equal(typeof trayGlance?.kind, "string", `Unexpected tray credit glance: ${JSON.stringify(trayGlance)}`);
    assert.equal(typeof trayGlance?.headline, "string");
    summary.cloudSpendSummary = {
      totalRequests: spendSummary.totalRequests,
      diemCreditsMicroUsd: spendSummary.diemCreditsMicroUsd,
      accountCreditsUsdMicroUsd: spendSummary.accountCreditsUsdMicroUsd,
      walletStablecoinMicroUsd: spendSummary.walletStablecoinMicroUsd,
      trayGlanceKind: trayGlance.kind,
    };
    await page.screenshot({ path: path.join(proofDir, "private-cloud-071-win11.png") });
    summary.screensWalked.push("Private Cloud (Surplus Intelligence + Cloud Spend & Activity + DIEM/Wallet separation)");

    // 8. Live Tray Panel WebView2 window (?window=traypanel) if present in CDP pages.
    const browser = getBrowser && getBrowser();
    if (browser) {
      const trayPage = browser
        .contexts()
        .flatMap((ctx) => ctx.pages())
        .find((candidate) => {
          try {
            const url = new URL(candidate.url());
            return url.hostname === "tauri.localhost" && url.searchParams.get("window") === "traypanel";
          } catch {
            return false;
          }
        });
      if (trayPage) {
        trayPage.on("console", (msg) => {
          if (msg.type() === "error") consoleErrors.push(`[traypanel] ${msg.text()}`);
        });
        trayPage.on("pageerror", (err) => pageErrors.push(`[traypanel] ${err?.message || String(err)}`));
        const trayText = await trayPage.locator("body").innerText().catch(() => "");
        assert.match(
          trayText,
          /Regents Cloak|Ready|Apps paused|Needs attention|Connecting|Private Cloud|Chat/i,
          `Tray panel (?window=traypanel) rendered unexpected text: ${trayText.slice(0, 200)}`
        );
        summary.trayPanelInspected = true;
        summary.trayPanelTextSample = trayText.trim().slice(0, 240);
        // Optional screenshot: hidden Tauri windows on Windows may not composite frames while hidden.
        await trayPage
          .screenshot({ path: path.join(proofDir, "traypanel-win11.png"), timeout: 3000 })
          .catch(() => null);
        summary.screensWalked.push("Tray Panel (?window=traypanel)");
      }
    }

    summary.consoleErrorCount = consoleErrors.length;
    summary.pageErrorCount = pageErrors.length;
    summary.consoleErrors = consoleErrors;
    summary.pageErrors = pageErrors;
    assert.deepEqual(pageErrors, [], `WebView2 pageerror(s) during 0.7.1 walk: ${pageErrors.join("; ")}`);
    assert.deepEqual(consoleErrors, [], `WebView2 console.error(s) during 0.7.1 walk: ${consoleErrors.join("; ")}`);

    record(
      `Real WebView2 walked all 0.9.4 screens (${summary.screensWalked.length} views) with 0 console/page errors and verified Cloak Private Funds Beta Terms gate`
    );
    return summary;
  } finally {
    page.off("console", onConsole);
    page.off("pageerror", onPageError);
  }
}

async function verifyDpapiAndNtfsAclAcrossRestart({ getPage, restart, record }) {
  const dataDir = path.join(process.env.LOCALAPPDATA, "Regents", "Cloak");
  const credentialsPath = path.join(dataDir, "credentials.enc");
  // Export inside a CloakFriend-owned folder so write_owner_only_atomically's
  // make_owner_only_dir(parent) succeeds as a standard user and never alters C:\CloakBetaTest\proof ACLs.
  const exportDir = path.join(dataDir, "qa-vault-export");
  await fs.mkdir(exportDir, { recursive: true });
  const backupPath = path.join(exportDir, "dpapi-backup.cloakvault");

  // Dynamically assembled synthetic fixtures (never real secret prefixes).
  const syntheticNearKey = ["cloak", "qa", "dpapi", crypto.randomUUID().replace(/-/g, "")].join("-");
  const vaultPassphrase = ["Cloak", "Win11", "DPAPI", "Backup", crypto.randomUUID()].join("-");
  const veniceLabel = "QA DPAPI Venice " + crypto.randomUUID().slice(0, 8);
  const surplusLabel = "QA DPAPI Surplus " + crypto.randomUUID().slice(0, 8);

  const invoke = (cmd, args) =>
    getPage().evaluate(({ c, a }) => window.__TAURI_INTERNALS__.invoke(c, a), { c: cmd, a: args });

  const afterSave = await invoke("set_near_api_key", { apiKey: syntheticNearKey });
  assert.equal(afterSave.hasNearKey, true, "set_near_api_key did not report hasNearKey=true");

  const veniceWallet = await invoke("create_local_wallet", { kind: "venice", label: veniceLabel });
  const surplusWallet = await invoke("create_local_wallet", { kind: "surplus", label: surplusLabel });
  assert.ok(veniceWallet.id && veniceWallet.address, "Venice local wallet missing id/address");
  assert.ok(surplusWallet.id && surplusWallet.address, "Surplus local wallet missing id/address");
  assert.notEqual(
    veniceWallet.address.toLowerCase(),
    surplusWallet.address.toLowerCase(),
    "Venice and Surplus wallets must have distinct isolated Base addresses"
  );

  const exported = await invoke("export_cloakvault", {
    passphrase: vaultPassphrase,
    destinationPath: backupPath,
  });
  assert.ok(exported.entryCount >= 2, `Expected >=2 wallets in .cloakvault export, got ${exported.entryCount}`);

  // Verify credentials.enc has real Windows DPAPI header magic bytes.
  const credBytes = await fs.readFile(credentialsPath);
  assert.ok(
    credBytes.length > DPAPI_HEADER.length &&
      credBytes.subarray(0, DPAPI_HEADER.length).equals(DPAPI_HEADER),
    "credentials.enc does not begin with the Windows DPAPI CryptProtectData header"
  );

  // Verify zero plaintext leakage across %LOCALAPPDATA%\Regents\Cloak and backup .cloakvault.
  const needles = [syntheticNearKey, veniceLabel, surplusLabel, vaultPassphrase];
  const scannedFiles = await scanDirectoryForPlaintext(dataDir, needles);
  const backupBytes = await fs.readFile(backupPath);
  for (const needle of [syntheticNearKey, vaultPassphrase]) {
    for (const enc of ["utf8", "utf16le"]) {
      assert.ok(
        !backupBytes.includes(Buffer.from(needle, enc)),
        `Found plaintext secret (${enc}) inside exported .cloakvault`
      );
    }
  }

  // Verify owner-only protected NTFS DACLs on both credentials.enc and exported .cloakvault.
  const credentialsAcl = await inspectNtfsOwnerOnlyAcl(credentialsPath);
  const backupAcl = await inspectNtfsOwnerOnlyAcl(backupPath);

  // Full cold process kill + relaunch to prove real Windows DPAPI CryptUnprotectData reload.
  await restart();

  const reloadedCreds = await invoke("get_provider_credentials_status");
  assert.equal(
    reloadedCreds.hasNearKey,
    true,
    "Synthetic NEAR key did not survive cold restart via Windows DPAPI"
  );
  const reloadedWallets = await invoke("list_vault_wallets");
  const reloadedVenice = reloadedWallets.find((w) => w.id === veniceWallet.id);
  const reloadedSurplus = reloadedWallets.find((w) => w.id === surplusWallet.id);
  assert.ok(reloadedVenice, "Venice wallet missing after cold restart");
  assert.ok(reloadedSurplus, "Surplus wallet missing after cold restart");
  assert.equal(reloadedVenice.address, veniceWallet.address, "Venice wallet address changed after DPAPI reload");
  assert.equal(reloadedSurplus.address, surplusWallet.address, "Surplus wallet address changed after DPAPI reload");

  const inspected = await invoke("inspect_cloakvault", {
    sourcePath: backupPath,
    passphrase: vaultPassphrase,
  });
  assert.ok(
    inspected.entries.some(
      (e) => e.kind === "venice" && e.address.toLowerCase() === veniceWallet.address.toLowerCase()
    ),
    "Exported .cloakvault missing Venice wallet on inspect"
  );
  assert.ok(
    inspected.entries.some(
      (e) => e.kind === "surplus" && e.address.toLowerCase() === surplusWallet.address.toLowerCase()
    ),
    "Exported .cloakvault missing Surplus wallet on inspect"
  );

  // Clean up synthetic API key so the test account does not keep a fake key stored.
  const cleared = await invoke("set_near_api_key", { apiKey: null });
  assert.equal(cleared.hasNearKey, false, "Failed to clear synthetic NEAR key after DPAPI verification");

  record(
    "Windows DPAPI CryptProtectData/CryptUnprotectData and owner-only protected NTFS DACL verified on credentials.enc and .cloakvault across a full process restart with 0 plaintext leaks"
  );
  return {
    credentialsPath,
    credentialsBytes: credBytes.length,
    dpapiHeaderMatched: true,
    backupPath,
    backupEntryCount: exported.entryCount,
    scannedFileCount: scannedFiles.length,
    credentialsAcl,
    backupAcl,
    reloadedAfterRestart: {
      hasNearKey: reloadedCreds.hasNearKey,
      veniceWalletId: reloadedVenice.id,
      surplusWalletId: reloadedSurplus.id,
      isolatedAddressesDistinct: true,
    },
  };
}

async function verifyWinRtToastScheduleScript({ record, outRef }) {
  const expiryCarePath = path.join(__dirname, "expiry_care.rs");
  const rustSource = await fs.readFile(expiryCarePath, "utf8");
  const scheduleScript = extractScheduleScript(rustSource);
  const diag = {
    powershellPath: SYSTEM_POWERSHELL,
    scriptSha256: crypto.createHash("sha256").update(scheduleScript).digest("hex"),
  };
  if (outRef) outRef.winrtToastSchedule = diag;

  const nowSec = Math.floor(Date.now() / 1000);
  const queryWinRtState = async () => {
    const q = `
$ErrorActionPreference = 'Stop';
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null;
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null;
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak');
$all = @($notifier.GetScheduledToastNotifications());
$expiryCount = @($all | Where-Object { $null -ne $_ -and $_.Group -eq 'expiry' }).Count;
$veniceCount = @($all | Where-Object { $null -ne $_ -and $_.Group -eq 'venice-key-expiry' }).Count;
$getSettingErr = $null;
$getSettingVal = $null;
try { $getSettingVal = [string]$notifier.get_Setting() } catch { $getSettingErr = $_.Exception.ToString() }
$psAppId = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe';
$psSetting = $null;
$psErr = $null;
try {
  $psNotifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($psAppId);
  $psSetting = [string]$psNotifier.Setting;
} catch { $psErr = $_.Exception.Message }
$regKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\\Classes\\AppUserModelId\\sh.regents.cloak');
$regAumidExists = ($null -ne $regKey);
if ($null -ne $regKey) { $regKey.Close() }
$startMenuDir = [System.IO.Path]::Combine($env:APPDATA, 'Microsoft', 'Windows', 'Start Menu', 'Programs');
$startMenuLinks = @();
if ([System.IO.Directory]::Exists($startMenuDir)) {
  $startMenuLinks = @([System.IO.Directory]::GetFiles($startMenuDir, '*Cloak*', [System.IO.SearchOption]::AllDirectories));
}
$directAddResult = $null;
try {
  $xml = New-Object Windows.Data.Xml.Dom.XmlDocument;
  $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text>Probe</text><text>Probe</text></binding></visual></toast>');
  $probeToast = [Windows.UI.Notifications.ScheduledToastNotification]::new($xml, [DateTimeOffset]::UtcNow.AddDays(30));
  $probeToast.Tag = 'qa-probe';
  $probeToast.Group = 'qa-probe';
  $notifier.AddToSchedule($probeToast);
  $probeScheduled = @($notifier.GetScheduledToastNotifications() | Where-Object { $null -ne $_ -and $_.Group -eq 'qa-probe' });
  $directAddResult = 'added:' + [string]$probeScheduled.Count;
  foreach ($p in $probeScheduled) { $notifier.RemoveFromSchedule($p) }
} catch { $directAddResult = 'error:' + $_.Exception.Message }
[ordered]@{
  notifierIsNull = ($null -eq $notifier)
  notifierType = if ($null -ne $notifier) { $notifier.GetType().FullName } else { 'null' }
  setting = [string]$notifier.Setting
  settingType = if ($null -ne $notifier.Setting) { $notifier.Setting.GetType().FullName } else { 'null' }
  getSettingVal = $getSettingVal
  getSettingErr = $getSettingErr
  psAppIdSetting = $psSetting
  psAppIdErr = $psErr
  regAumidExists = $regAumidExists
  startMenuLinks = $startMenuLinks
  directAddResult = $directAddResult
  totalScheduled = $all.Count
  expiryGroupCount = $expiryCount
  veniceGroupCount = $veniceCount
} | ConvertTo-Json -Depth 4 -Compress
`;
    const res = await runWindowsPowerShell51(q);
    return { parsed: JSON.parse(res.stdout), raw: res };
  };

  const runSchedule = async (group, reminders) => {
    const payload = JSON.stringify({ group, reminders });
    const res = await runWindowsPowerShell51(scheduleScript, { CLOAK_NOTICES: payload });
    return res;
  };

  const beforeQuery = await queryWinRtState();
  const beforeState = beforeQuery.parsed;
  diag.beforeState = beforeState;

  const zkapiRes = await runSchedule("expiry", [
    {
      tag: "expiry-14d",
      at: nowSec + 14 * 86400,
      title: "Cloak QA zkAPI reminder (14d)",
      body: "Synthetic scheduled WinRT toast check.",
    },
    {
      tag: "expiry-10d",
      at: nowSec + 10 * 86400,
      title: "Cloak QA zkAPI reminder (10d)",
      body: "Synthetic scheduled WinRT toast check.",
    },
  ]);
  diag.zkapiSchedule = zkapiRes;

  const veniceRes = await runSchedule("venice-key-expiry", [
    {
      tag: "venice-key-7d",
      at: nowSec + 7 * 86400,
      title: "Cloak QA Venice key reminder (7d)",
      body: "Synthetic scheduled WinRT toast check.",
    },
    {
      tag: "venice-key-1d",
      at: nowSec + 1 * 86400,
      title: "Cloak QA Venice key reminder (1d)",
      body: "Synthetic scheduled WinRT toast check.",
    },
  ]);
  diag.veniceSchedule = veniceRes;

  const afterScheduleState = (await queryWinRtState()).parsed;
  diag.afterScheduleState = afterScheduleState;

  const zkapiOut = zkapiRes.stdout;
  const veniceOut = veniceRes.stdout;
  assert.ok(
    !zkapiOut.startsWith("Error:"),
    `expiry_care SCHEDULE_SCRIPT returned WinRT/PowerShell error for group=expiry: ${zkapiOut}`
  );
  assert.ok(
    !veniceOut.startsWith("Error:"),
    `expiry_care SCHEDULE_SCRIPT returned WinRT/PowerShell error for group=venice-key-expiry: ${veniceOut}`
  );

  const validateOutcome = (label, output, expectedCount, observedCount) => {
    if (output === `Scheduled:${expectedCount}`) {
      assert.ok(
        observedCount >= expectedCount,
        `${label} reported ${output} but WinRT GetScheduledToastNotifications() returned ${observedCount}`
      );
      return "scheduled";
    }
    if (ALLOWED_WINDOWS_REFUSALS.has(output)) {
      return "refused:" + output;
    }
    throw new Error(`${label} returned unexpected SCHEDULE_SCRIPT output: ${JSON.stringify(output)} (setting=${JSON.stringify(beforeState.setting)})`);
  };

  diag.zkapiVerdict = validateOutcome("zkAPI expiry", zkapiOut, 2, afterScheduleState.expiryGroupCount);
  diag.veniceVerdict = validateOutcome(
    "Venice key expiry",
    veniceOut,
    2,
    afterScheduleState.veniceGroupCount
  );

  // Teardown: verify both groups clear cleanly and independently.
  const clearZkapiRes = await runSchedule("expiry", []);
  const clearVeniceRes = await runSchedule("venice-key-expiry", []);
  diag.clearOutputs = { expiry: clearZkapiRes.stdout, veniceKeyExpiry: clearVeniceRes.stdout };
  assert.equal(clearZkapiRes.stdout, "Cleared", `Clearing expiry group returned ${JSON.stringify(clearZkapiRes.stdout)}`);
  assert.equal(
    clearVeniceRes.stdout,
    "Cleared",
    `Clearing venice-key-expiry group returned ${JSON.stringify(clearVeniceRes.stdout)}`
  );

  const afterClearState = (await queryWinRtState()).parsed;
  diag.afterClearState = afterClearState;
  assert.equal(afterClearState.expiryGroupCount, 0, "expiry group toasts remained after Cleared");
  assert.equal(
    afterClearState.veniceGroupCount,
    0,
    "venice-key-expiry group toasts remained after Cleared"
  );

  record(
    `Verbatim expiry_care.rs WinRT ToastNotificationManager SCHEDULE_SCRIPT ran on Windows PowerShell 5.1 with 0 errors (setting=${beforeState.setting}, expiry=${zkapiOut}, venice=${veniceOut}, clear=Cleared)`
  );
  return diag;
}

async function verifyRuntimeSubsystems({ getPage, getBrowser, restart, proofDir, record }) {
  const result = {
    passed: false,
    webview2: null,
    dpapiAndAcl: null,
    winrtToastSchedule: null,
    errors: [],
  };
  const outPath = path.join(proofDir, "win11-runtime-subsystems.json");
  try {
    try {
      result.webview2 = await verifyWebView2AndProdGate({ getPage, getBrowser, proofDir, record });
    } catch (error) {
      result.errors.push({ subsystem: "webview2", error: error && error.stack ? error.stack : String(error) });
    }
    try {
      result.dpapiAndAcl = await verifyDpapiAndNtfsAclAcrossRestart({ getPage, restart, record });
    } catch (error) {
      result.errors.push({ subsystem: "dpapiAndAcl", error: error && error.stack ? error.stack : String(error) });
    }
    try {
      result.winrtToastSchedule = await verifyWinRtToastScheduleScript({ record, outRef: result });
    } catch (error) {
      result.errors.push({ subsystem: "winrtToastSchedule", error: error && error.stack ? error.stack : String(error) });
    }
    if (result.errors.length > 0) {
      result.error = result.errors.map((e) => `[${e.subsystem}] ${e.error}`).join("\n\n");
      throw new Error(result.error);
    }
    result.passed = true;
    return result;
  } finally {
    await fs.writeFile(outPath, JSON.stringify(result, null, 2));
  }
}

module.exports = { extractScheduleScript, verifyRuntimeSubsystems };
