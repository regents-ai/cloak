import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { fileURLToPath } from "node:url";
import {
  createHudPromptTracker,
  createInFlightCounter,
  createKeyedBusyTracker,
  createRefreshLock,
  shouldAutoOpenShieldedWallet,
} from "../lib/stateHelpers.ts";

test("createInFlightCounter keeps busy true across overlapping calls until all finish", () => {
  const c = createInFlightCounter();
  assert.equal(c.busy(), false);
  assert.equal(c.enter(), true);
  assert.equal(c.enter(), true);
  assert.equal(c.count(), 2);
  assert.equal(c.leave(), true);
  assert.equal(c.busy(), true);
  assert.equal(c.leave(), false);
  assert.equal(c.busy(), false);
  assert.equal(c.leave(), false);
  assert.equal(c.count(), 0);
});

test("createKeyedBusyTracker tracks concurrent keys independently and refcounts duplicates", () => {
  const t = createKeyedBusyTracker();
  assert.equal(t.size(), 0);
  assert.equal(t.latestKey(), null);

  t.enter("dl:qwen");
  t.enter("pin:app-1");
  assert.equal(t.isBusy("dl:qwen"), true);
  assert.equal(t.isBusy("pin:app-1"), true);
  assert.equal(t.hasPrefix("dl:"), true);
  assert.equal(t.hasPrefix("rm:"), false);
  assert.equal(t.latestKey(), "pin:app-1");

  t.enter("dl:qwen");
  t.leave("dl:qwen");
  assert.equal(t.isBusy("dl:qwen"), true, "duplicate enter requires matching leave");

  t.leave("pin:app-1");
  assert.equal(t.isBusy("pin:app-1"), false);
  assert.equal(t.isBusy("dl:qwen"), true, "finishing pin:app-1 must not clear dl:qwen");
  assert.equal(t.latestKey(), "dl:qwen");

  t.leave("dl:qwen");
  assert.equal(t.size(), 0);
  assert.equal(t.latestKey(), null);
});

test("createHudPromptTracker deduplicates retries, blocks resurrection, and isolates Prompt 1 vs Prompt 2", () => {
  const h = createHudPromptTracker(null, 2);
  assert.equal(h.accept("p1"), true);
  assert.equal(h.accept("p1"), false, "duplicate delivery of active prompt must be ignored");
  assert.equal(h.activeId(), "p1");

  // Begin resolving p1, then p2 arrives before p1 IPC returns.
  assert.equal(h.beginResolve("p1"), true);
  assert.equal(h.beginResolve("p1"), false, "duplicate resolve of p1 must be ignored");
  assert.equal(h.accept("p2"), true);
  assert.equal(h.activeId(), "p2");
  assert.equal(h.accept("p1"), false, "retried delivery of in-flight p1 must not overwrite p2");

  // p1 finishes resolving — must NOT clear p2!
  assert.deepEqual(h.finishResolve("p1", true), { shouldClearActive: false });
  assert.equal(h.activeId(), "p2");
  assert.equal(h.hasResolved("p1"), true);
  assert.equal(h.accept("p1"), false, "resolved prompt must never resurrect");

  // Failed resolve on p2 unlocks retry; successful resolve clears active.
  assert.equal(h.beginResolve("p2"), true);
  assert.deepEqual(h.finishResolve("p2", false), { shouldClearActive: false });
  assert.equal(h.beginResolve("p2"), true, "failed resolve must allow retry");
  assert.deepEqual(h.finishResolve("p2", true), { shouldClearActive: true });
  assert.equal(h.activeId(), null);

  // Bounded resolved history evicts oldest beyond maxResolved=2.
  assert.equal(h.accept("p3"), true);
  assert.equal(h.beginResolve("p3"), true);
  assert.deepEqual(h.finishResolve("p3", true), { shouldClearActive: true });
  assert.equal(h.hasResolved("p1"), false);
  assert.equal(h.hasResolved("p2"), true);
  assert.equal(h.hasResolved("p3"), true);
});

test("shouldAutoOpenShieldedWallet refuses locked wallets even when forceOpen is true", () => {
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: true, isOpen: false, sidecarVerified: true }, true), false);
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: true, isOpen: false, sidecarVerified: true }, false), false);
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: false, isOpen: false, sidecarVerified: true }, false), true);
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: false, isOpen: true, sidecarVerified: true }, false), false);
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: false, isOpen: true, sidecarVerified: true }, true), true);
  assert.equal(shouldAutoOpenShieldedWallet({ hasWallet: true, locked: false, isOpen: false, sidecarVerified: false }, true), false);
});

test("createRefreshLock never permanently wedges when bump() runs mid-refresh", () => {
  const lock = createRefreshLock();
  const t1 = lock.beginRefresh(false);
  assert.notEqual(t1, null);
  assert.equal(lock.isRefreshing(), true);
  assert.equal(lock.beginRefresh(false), null, "concurrent non-forced refresh is skipped");

  // Simulate runOp bumping seq while refreshAll(t1) is in flight.
  const opSeq = lock.bump();
  assert.notEqual(opSeq, t1);
  assert.equal(lock.isCurrent(t1), false, "t1 snapshot is stale and will not overwrite state");
  assert.equal(lock.endRefresh(t1), true, "endRefresh must STILL release activeRefreshSeq");
  assert.equal(lock.isRefreshing(), false, "lock must not be permanently wedged");

  // Forced refresh supersedes prior refresh cleanly.
  const t2 = lock.beginRefresh(false);
  const t3 = lock.beginRefresh(true);
  assert.notEqual(t2, null);
  assert.notEqual(t3, null);
  assert.equal(lock.endRefresh(t2), false, "stale token must not release newer forced refresh");
  assert.equal(lock.isRefreshing(), true);
  assert.equal(lock.endRefresh(t3), true);
  assert.equal(lock.isRefreshing(), false);
});

const readSrc = (rel) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const stripBlock = (ts) => stripTypeScriptTypes(ts).replace(/\bexport\s+/g, "");

test("LocalWorkView W3 encodes ::wsl vs ::host tool choices distinctly and validates finite holdout numeric bounds", () => {
  const src = readSrc("../components/TaskmarketWorkbench.tsx");
  const toolBlock = src.slice(src.indexOf("const toolChoiceKey"), src.indexOf("const safeHttpsUrl"));
  const { toolChoiceKey, findToolByChoice } = new Function(
    `${stripBlock(toolBlock)}\nreturn { toolChoiceKey, findToolByChoice };`,
  )();

  const tools = [
    { id: "claude-code", name: "Claude Code", wsl: false },
    { id: "claude-code", name: "Claude Code", wsl: true },
  ];
  assert.equal(toolChoiceKey(tools[0]), "claude-code::host");
  assert.equal(toolChoiceKey(tools[1]), "claude-code::wsl");
  assert.equal(findToolByChoice(tools, "claude-code::host")?.wsl, false);
  assert.equal(findToolByChoice(tools, "claude-code::wsl")?.wsl, true);
  assert.equal(findToolByChoice(tools, "claude-code")?.wsl, false);
  assert.equal(findToolByChoice(tools, null), undefined);

  // Extract real handleAddHoldout validation directly from LocalWorkView.tsx.
  const holdStart = src.indexOf("const handleAddHoldout = () => {");
  const holdEnd = src.indexOf("const toWireHoldout =");
  const holdFnBody = stripBlock(src.slice(holdStart, holdEnd));
  const runHoldout = (kind, expVal, maxVal) => {
    let err = null;
    const added = [];
    new Function(
      "holdoutKind", "holdoutExpected", "holdoutMax", "holdoutLabel", "holdoutTarget", "holdoutGlob", "holdoutItems",
      "setError", "setHoldoutItems", "setHoldoutLabel", "setHoldoutExpected", "setHoldoutMax",
      `${holdFnBody}\nhandleAddHoldout();`,
    )(kind, expVal, maxVal, "", "/metrics/score", "*.json", added, (e) => { err = e; }, (fn) => added.push(...fn([])), () => {}, () => {}, () => {});
    return { err, added };
  };

  for (const [lo, hi] of [["abc", "10"], ["0", "NaN"], ["Infinity", "100"], ["-Infinity", "1"], ["0", "1e999"]]) {
    const r = runHoldout("jsonNumericRange", lo, hi);
    assert.match(r.err ?? "", /valid finite numbers/i, `expected finite error for [${lo}, ${hi}]`);
    assert.equal(r.added.length, 0);
  }
  assert.match(runHoldout("jsonNumericRange", "10", "5").err ?? "", /cannot exceed maximum/i);
  assert.match(runHoldout("jsonNumericRange", "", "").err ?? "", /expected value or range bound/i);
  for (const [lo, hi] of [["0", "100"], ["0.5", ""], ["", "0.05"], ["-10.5", "0"]]) {
    const r = runHoldout("jsonNumericRange", lo, hi);
    assert.equal(r.err, null, `expected valid bounds [${lo}, ${hi}], got ${r.err}`);
    assert.equal(r.added.length, 1);
  }

  // Verify SendToPrivateModal exact integer floor math never rounds 1,239,999 micro-USDC up to 1.24 / 0.62.
  const modalSrc = readSrc("../components/SendToPrivateModal.tsx");
  const floorBlock = modalSrc.slice(modalSrc.indexOf("const formatMicroFloor"), modalSrc.indexOf("const savedRail"));
  const formatMicroFloor = new Function(`${stripBlock(floorBlock)}\nreturn formatMicroFloor;`)();
  assert.equal(formatMicroFloor(1_239_999), "1.239999");
  assert.equal(formatMicroFloor(Math.floor(1_239_999 / 2)), "0.619999");
  assert.equal(formatMicroFloor(5_000_000), "5.00");
});
