import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { LOCAL_WORK_TABS, resolveScreenRoute } from "../src/lib/navigation.ts";
import {
  BIO_AGENT_WORKFLOWS,
  RIGHTS_NOT_COMPUTED,
  SCIENCE_TEMPLATES,
  buildBibtexEntry,
  createScienceEpochGate,
  evaluateAirlockBlockReason,
  filterScienceItems,
  formatCorpusHit,
  honestEngineSummary,
  isActionableScienceOp,
  isLegalHandoffOp,
  singleLine,
} from "../src/lib/science.ts";

test("Bio & Molecule Windows/Linux navigation and route parity", () => {
  assert.ok(LOCAL_WORK_TABS.includes("bio"));
  assert.deepEqual(resolveScreenRoute("bio"), { sphere: "localWork", localWorkTab: "bio" });
  assert.deepEqual(resolveScreenRoute("molecule"), { sphere: "localWork", localWorkTab: "bio" });
});

test("createScienceEpochGate enforces monotonic (generation, revision) commits", () => {
  const gate = createScienceEpochGate();
  const t1 = gate.begin("snapshot");
  const t2 = gate.begin("snapshot");
  assert.equal(gate.isCurrent("snapshot", t1), false);
  assert.equal(gate.commit("snapshot", t1), false);
  assert.equal(gate.isCurrent("snapshot", t2), true);
  assert.equal(gate.commit("snapshot", t2), true);
  // Re-committing same token must be rejected because revision already advanced.
  assert.equal(gate.commit("snapshot", t2), false);

  const lab1 = gate.begin("lab");
  gate.invalidateAll();
  assert.equal(gate.isCurrent("lab", lab1), false);
});

test("honestEngineSummary distinguishes Apple Silicon BioEmu2-MLX from Windows and Linux hosts", () => {
  const mac = honestEngineSummary("macos");
  const win = honestEngineSummary("windows");
  const lin = honestEngineSummary("linux");
  assert.equal(mac.bioemu2MlxAvailable, true);
  assert.equal(win.bioemu2MlxAvailable, false);
  assert.equal(lin.bioemu2MlxAvailable, false);
  assert.match(win.detail, /Apple Silicon/i);
  assert.match(lin.detail, /marimo/i);
});

test("evaluateAirlockBlockReason, BibTeX escaping, filters, and op predicates", () => {
  assert.equal(
    evaluateAirlockBlockReason({
      stagedPassed: false,
      isLocalWritableLab: true,
      visibility: "localConfidential",
      envelopeVerified: false,
    }).kind,
    "scan",
  );
  assert.equal(
    evaluateAirlockBlockReason({
      stagedPassed: true,
      isLocalWritableLab: false,
      visibility: "localConfidential",
      envelopeVerified: false,
    }).kind,
    "readOnlyLab",
  );
  assert.equal(
    evaluateAirlockBlockReason({
      stagedPassed: true,
      isLocalWritableLab: true,
      visibility: "privateEncryptedLocally",
      envelopeVerified: false,
    }).kind,
    "envelope",
  );
  assert.equal(
    evaluateAirlockBlockReason({
      stagedPassed: true,
      isLocalWritableLab: true,
      visibility: "localConfidential",
      envelopeVerified: false,
    }).kind,
    null,
  );

  const bib = buildBibtexEntry("bio-res/01", "Study {A}", "Dr. {Kim}", ["DOI:10.1/x{1}"]);
  assert.match(bib, /^@misc\{bio_res_01,/);
  assert.match(bib, /title = \{Study \(A\)\}/);
  assert.equal(singleLine("Line 1\n\t Line 2", "fallback"), "Line 1 Line 2");
  assert.equal(
    formatCorpusHit({ sourceLabel: "Memo", matchedWords: 8, snippet: "cohort" }),
    "Memo (8w): cohort",
  );
  assert.equal(
    filterScienceItems([{ n: "VitaDAO" }, { n: "CryoDAO" }], "vita", (x) => [x.n]).length,
    1,
  );
  assert.equal(SCIENCE_TEMPLATES.length, 4);
  assert.equal(BIO_AGENT_WORKFLOWS.length, 3);
  assert.equal(RIGHTS_NOT_COMPUTED, "Rights interpretation: Not computed by Cloak");
  assert.equal(
    isActionableScienceOp({
      opId: "1",
      phase: "prepared",
      payloadSha256: "a",
      summary: "s",
      exactEffect: "e",
    }),
    true,
  );
  assert.equal(
    isLegalHandoffOp({
      opId: "2",
      kind: "moleculeTokenizationProposal",
      phase: "prepared",
      payloadSha256: "a",
      summary: "s",
      exactEffect: "e",
    }),
    true,
  );
});

test("Tauri science backend and BioView enforce main-window, owner auth, non-ZK honesty, and zero pagination footers", () => {
  const winRoot = path.resolve(import.meta.dirname, "..");
  const scienceRs = fs.readFileSync(path.join(winRoot, "src-tauri/src/science.rs"), "utf8");
  const libRs = fs.readFileSync(path.join(winRoot, "src-tauri/src/lib.rs"), "utf8");
  const bioView = fs.readFileSync(path.join(winRoot, "src/views/BioView.tsx"), "utf8");

  assert.match(scienceRs, /window\.label\(\)\s*!=\s*"main"/);
  assert.match(scienceRs, /crate::funds::require_owner/);
  assert.match(scienceRs, /allow_param_gate:\s*false/);
  assert.match(scienceRs, /allow_param_corpus:\s*false/);
  assert.match(scienceRs, /unix_socks_path/);
  assert.match(scienceRs, /cloak:\/\/science-updated/);
  assert.match(libRs, /science::science_action/);
  assert.match(libRs, /science::notebooks_action/);
  assert.doesNotMatch(bioView, /ShowMoreFooter/);
  assert.doesNotMatch(bioView, /fail[- ]?closed/i);
  assert.match(bioView, /not zero-knowledge/i);
  assert.match(bioView, /RIGHTS_NOT_COMPUTED/);
});

test("Watchdog r2 P1-1 & P1-2: no update_config event loop, tokenTor sync, invalidation, and inFlightCount", () => {
  const winRoot = path.resolve(import.meta.dirname, "..");
  const scienceRs = fs.readFileSync(path.join(winRoot, "src-tauri/src/science.rs"), "utf8");
  const bioView = fs.readFileSync(path.join(winRoot, "src/views/BioView.tsx"), "utf8");

  // P1-1: science.update_config must be excluded from cloak://science-updated emission.
  const emitFn = scienceRs.match(/fn should_emit_science_updated[\s\S]*?^\}/m)?.[0] ?? "";
  assert.ok(emitFn.length > 0, "should_emit_science_updated helper must exist");
  assert.match(emitFn, /"science\.update_config"/);
  assert.match(emitFn, /"science\.snapshot"/);
  assert.match(emitFn, /"science\.local_env"/);
  assert.match(scienceRs, /if should_emit_science_updated\(&op\)/);

  // P1-1: onScienceUpdated calls side-effect-free refreshAll() (defaults to science.snapshot, no local_env).
  assert.match(bioView, /syncConfig\s*=\s*false/);
  assert.match(bioView, /includeEnv\s*=\s*false/);
  assert.match(bioView, /syncConfig\s*\?\s*"science\.update_config"\s*:\s*"science\.snapshot"/);
  const subBlock = bioView.match(/useTauriEvent\(\s*cloakIpc\.onScienceUpdated,[\s\S]*?\);\r?\n/)?.[0] ?? "";
  assert.ok(subBlock.length > 0, "onScienceUpdated subscription must exist");
  assert.doesNotMatch(subBlock, /syncConfig|science\.update_config|includeEnv/);

  // P1-2: posture effect tracks tokenTor, clears sensitive/stale drafts when restricted, tracks inFlightCount,
  // verifies activeLabRef on stage commit, lazy-inits gate, hides Start Tor offline, and switches tabs only on ok.
  assert.match(bioView, /state\.firewallSnapshot\.tokenTor/);
  assert.match(bioView, /setEditingIdent\(null\)/);
  assert.match(bioView, /setIdentSecret\(""\)/);
  assert.match(bioView, /const \[inFlightCount, setInFlightCount\] = useState\(0\)/);
  assert.match(bioView, /const \[gate\] = useState\(createScienceEpochGate\)/);
  assert.match(bioView, /stillCurrent\?: \(\) => boolean/);
  assert.match(bioView, /activeLabRef\.current === targetLab/);
  assert.match(bioView, /!state\.offlineSessionEnforced\s*&&\s*state\.securityProfile !== "localOnly"/);
  assert.match(bioView, /\.then\(\(ok\) => \{\s*if \(ok\) setSubTab\("labs"\);/);
});
