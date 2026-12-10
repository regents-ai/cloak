import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { AlertTriangle, ArrowDownLeft, ArrowUpRight, Clock, Download, Loader2, Lock, RefreshCw, Send, ShieldCheck, Wrench } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, FormRow, MetricStrip, PrivacyHintsList, SectionCard, ShowMoreFooter, SubtlePanel, TechnicalErrorBanner, useQuoteCountdown } from "./primitives";
import { PoolExplorerSection } from "./PoolExplorerSection";
import { ShieldedTxStepModal } from "./ShieldedWalletActionModal";
import type {
  PoolStatsResponseDto, PrivacyPoolsExecutedReplyDto, PrivacyPoolsLiveStateDto, PrivacyPoolsOpKind,
  PrivacyPoolsPreparedPlanDto, PrivacyPoolsRouteDto, ShieldedWalletNetwork, TransportMode,
} from "../types/shieldedWallet";
import { evaluatePrivacyHints, isQuoteExpired, parseShieldedAmount, shortShieldedAddress } from "../lib/shieldedWallet";
import { cloakIpc } from "../lib/ipc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText, formatCountdown, formatDecimalString } from "../lib/format";
import { useAsyncAction, useKeyedAsync, useTauriEvent } from "../lib/hooks";
import { createRefreshLock } from "../lib/stateHelpers";

const OP_META: Record<PrivacyPoolsOpKind, { title: string; verb: string; btn: string; Icon: typeof Send; needsRcpt: boolean; primary?: boolean }> = {
  deposit: { title: "Privacy Pools Deposit", verb: "Deposit", btn: "Deposit", Icon: ArrowDownLeft, needsRcpt: false, primary: true },
  relayed_withdraw: { title: "Relayed Withdraw", verb: "Withdraw via relayer", btn: "Withdraw", Icon: ArrowUpRight, needsRcpt: true },
  private_transfer: { title: "Private Transfer", verb: "Transfer privately", btn: "Transfer", Icon: Send, needsRcpt: true },
  ragequit_public_exit: { title: "Ragequit (Public Exit)", verb: "Confirm public Ragequit", btn: "Ragequit", Icon: AlertTriangle, needsRcpt: false },
};
const routeSymbol = (r: PrivacyPoolsRouteDto) => r.symbol ?? r.externalSymbol ?? r.external_symbol ?? "ETH";
const routeLabel = (r: PrivacyPoolsRouteDto) => { const s = routeSymbol(r), sh = r.shareSymbol ?? r.share_symbol; return sh ? `${s} (yield-wrapped ${sh})` : `${s} (direct pool)`; };

export function PrivacyPoolsPanel({
  network, transportMode, onlineAllowed, sidecarVerified, canSend, ownDepositAddress = null, syncing = false, syncSeq = 0, onSwitchNetwork, onAnnounce,
}: {
  network: ShieldedWalletNetwork; transportMode: TransportMode; onlineAllowed: boolean;
  sidecarVerified: boolean; canSend: boolean; ownDepositAddress?: string | null; syncing?: boolean; syncSeq?: number; onSwitchNetwork: (net: ShieldedWalletNetwork) => void; onAnnounce: (msg: string) => void;
}) {
  const [state, setState] = useState<PrivacyPoolsLiveStateDto | null>(null), [poolStats, setPoolStats] = useState<PoolStatsResponseDto | null>(null);
  const [loading, setLoading] = useState(false), [loadingPoolStats, setLoadingPoolStats] = useState(false);
  const [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [stepLabel, setStepLabel] = useState<string | null>(null), [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [opModal, setOpModal] = useState<{ kind: PrivacyPoolsOpKind; asset?: string; amount?: string; noteCommitment?: string } | null>(null);
  const [form, setForm] = useState({ asset: "ETH", amount: "", recipient: "", preferYield: false, ragequitAck: false, riskAck: false });
  const [allocFresh, setAllocFresh] = useState(false);
  const [knownPersonas, setKnownPersonas] = useState<Array<{ label: string; address: string }>>([]);
  const [plan, setPlan] = useState<PrivacyPoolsPreparedPlanDto | null>(null), [executed, setExecuted] = useState<PrivacyPoolsExecutedReplyDto | null>(null);
  const [notesLimit, setNotesLimit] = useState(50), [inFlightLimit, setInFlightLimit] = useState(50);
  const id = useId(), refreshLockRef = useRef(createRefreshLock()), syncingRef = useRef(syncing);
  syncingRef.current = syncing;
  const { nowUnix, secondsLeft } = useQuoteCountdown(plan?.expiresAtUnix), planExpired = plan ? isQuoteExpired(plan.expiresAtUnix, nowUnix) : false;

  const panelOp = useKeyedAsync(setErrorMsg);
  const prepareAct = useAsyncAction(async () => {
    if (!opModal || allocFresh) return;
    if (!form.amount.trim()) throw new Error("Enter an amount greater than zero.");
    if (OP_META[opModal.kind].needsRcpt && !form.recipient.trim()) throw new Error("Enter a destination address.");
    if (opModal.kind === "relayed_withdraw" && ppNeedsRiskAck && !form.riskAck) throw new Error("Acknowledge the high linkability risk warning (or adjust amount / recipient) before reviewing.");
    setPlan(await shieldedWalletIpc.privacyPoolsPrepare({ kind: opModal.kind, assetSymbol: form.asset, amountDecimal: form.amount.trim(), recipient: form.recipient.trim() || null, noteCommitment: opModal.noteCommitment ?? null, preferYieldRoute: form.preferYield }));
  });
  const execAct = useAsyncAction(async () => {
    if (!plan || planExpired) return;
    if (plan.requiresRagequitAck && !form.ragequitAck) throw new Error("Confirm the public Ragequit disclosure before continuing.");
    setStepLabel("proving");
    try {
      const r = await shieldedWalletIpc.privacyPoolsExecute({ opId: plan.opId, planSha256: plan.planSha256, explicitRagequitAck: plan.requiresRagequitAck ? form.ragequitAck : false });
      setExecuted(r); setState(r.state); onAnnounce(`${OP_META[plan.kind].title} submitted`);
    } finally { setStepLabel(null); }
  });

  const refreshAll = useCallback(async (force = false) => {
    const seq = refreshLockRef.current.beginRefresh(force);
    if (seq === null) return;
    setLoading(true); setLoadingPoolStats(false); setErrorMsg(null);
    try {
      const st = await shieldedWalletIpc.privacyPoolsState();
      if (!refreshLockRef.current.isCurrent(seq)) return;
      setState(st);
      if (st.supportedOnChain && onlineAllowed && !syncingRef.current) {
        setLoadingPoolStats(true);
        void shieldedWalletIpc.poolStats("privacy_pools_v2").then((ps) => { if (refreshLockRef.current.isCurrent(seq) && ps) setPoolStats(ps); }).catch(() => {}).finally(() => { if (refreshLockRef.current.isCurrent(seq)) setLoadingPoolStats(false); });
      }
    } catch (err) {
      if (refreshLockRef.current.isCurrent(seq)) setErrorMsg(errText(err));
    } finally {
      if (refreshLockRef.current.endRefresh(seq)) setLoading(false);
    }
  }, [onlineAllowed]);

  useEffect(() => { setPlan(null); setExecuted(null); setForm((f) => ({ ...f, ragequitAck: false })); prepareAct.clearError(); execAct.clearError(); setOpModal((p) => (execAct.busy ? p : null)); void refreshAll(true); }, [network, refreshAll]);
  useEffect(() => { if (syncSeq > 0) void refreshAll(); }, [syncSeq, refreshAll]);
  useTauriEvent(shieldedWalletIpc.onProgress, (e) => { if (e.kind === "artifact") setArtifactProg({ circuit: e.circuit, done: e.done, total: e.total }); if (e.kind === "step") setStepLabel(e.step); });

  const routes = state?.routes ?? [], routeSymbols = useMemo(() => { const s = Array.from(new Set(routes.map(routeSymbol))); return s.length ? s : ["ETH", "USDC"]; }, [routes]);
  const openOp = (kind: PrivacyPoolsOpKind, o?: { asset?: string; amount?: string; noteCommitment?: string }) => {
    setOpModal({ kind, ...o }); setForm({ asset: o?.asset ?? routeSymbols[0] ?? "ETH", amount: o?.amount ?? "", recipient: "", preferYield: false, ragequitAck: false, riskAck: false });
    setPlan(null); setExecuted(null); setStepLabel(null); prepareAct.clearError(); execAct.clearError();
  };
  useEffect(() => { if (!opModal) return; void cloakIpc.taskmarketAction<{ wallets: Array<{ label: string; address: string }> }>("cloak_base_wallets", {}).then((r) => setKnownPersonas((r.wallets ?? []).filter((w) => w.address).map((w) => ({ label: w.label, address: w.address })))).catch(() => {}); }, [opModal]);
  const ppHints = useMemo(() => {
    if (!opModal) return [];
    const dec = /^USDC|USDT|DAI$/i.test(form.asset) ? 6 : 18, parsed = parseShieldedAmount(form.amount, dec);
    const kind = opModal.kind === "deposit" ? "deposit" : opModal.kind === "private_transfer" ? "send" : "withdraw";
    const availStr = state?.spendableByAsset?.[form.asset], availP = availStr ? parseShieldedAmount(availStr, dec) : null;
    const recentAct = (state?.notes ?? []).map((n) => { const ts = (n as { createdAtUnix?: number }).createdAtUnix; return { id: n.commitment, timestamp: ts && ts > 0 ? new Date(ts * 1000).toISOString() : "", kind: "deposit" as const, token: null, symbol: n.assetSymbol, amountUnits: parseShieldedAmount(n.amountDecimal, /^USDC|USDT|DAI$/i.test(n.assetSymbol) ? 6 : 18).units ?? "0", decimals: /^USDC|USDT|DAI$/i.test(n.assetSymbol) ? 6 : 18, feeUnits: null, status: "confirmed" as const, blockNumber: null, counterparty: null, txHash: n.depositTxHash ?? null, memo: null }; });
    return evaluatePrivacyHints({ kind, symbol: form.asset, decimals: dec, amountUnits: parsed.ok ? parsed.units ?? null : null, transportMode, buckets: (poolStats ?? state?.poolStats)?.buckets ?? [], recentActivity: recentAct, notes: [], recipientAddress: opModal.kind === "relayed_withdraw" ? form.recipient : null, ownDepositAddress, knownPersonas, availableBalanceUnits: kind === "withdraw" && availP?.ok ? availP.units ?? null : null, usesRelayer: opModal.kind !== "ragequit_public_exit", isRagequit: opModal.kind === "ragequit_public_exit", aspLeafCount: state?.aspLeafCount ?? null });
  }, [opModal, form.asset, form.amount, form.recipient, state, poolStats, transportMode, ownDepositAddress, knownPersonas]);
  const ppNeedsRiskAck = ppHints.some((h) => h.requiresAck);
  const runOp = (kind: "prewarm" | "sync" | "reconcile", fn: () => Promise<PrivacyPoolsLiveStateDto>, msg: string) => {
    const seq = refreshLockRef.current.bump();
    return void panelOp.run(kind, async () => {
      setErrorMsg(null); setArtifactProg(null);
      try {
        const next = await fn();
        if (!refreshLockRef.current.isCurrent(seq)) return;
        setState(next); onAnnounce(msg);
        if (kind === "sync") { const ps = await shieldedWalletIpc.poolStats("privacy_pools_v2").catch(() => null); if (refreshLockRef.current.isCurrent(seq) && ps) setPoolStats(ps); }
      } finally { if (refreshLockRef.current.isCurrent(seq)) setArtifactProg(null); }
    });
  };

  if (loading && !state) return <div role="status" className="flex items-center gap-2 py-8 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Privacy Pools v2 state…</span></div>;
  if (state && !state.supportedOnChain) return (
    <SectionCard title="Privacy Pools v2 (0xbow)" subtitle="Available on Base, Ethereum, and Sepolia with per-transaction Tor circuit isolation and bulk-only ASP screening." className="p-5 space-y-4">
      <AlertBanner tone="info" title={`Not deployed on ${state.chainName ?? network}`}><p className="text-sec">Switch your active Cloak Private Funds network to Base or Ethereum to deposit, transfer, or withdraw with Privacy Pools v2.</p></AlertBanner>
      <div className="flex flex-wrap gap-2">{([["base", "Switch to Base", true], ["ethereum", "Switch to Ethereum", false], ["sepolia", "Switch to Sepolia", false]] as const).map(([n, l, p]) => <button key={n} type="button" className={p ? "cloak-btn-primary" : "cloak-btn-secondary"} onClick={() => onSwitchNetwork(n)}>{l}</button>)}</div>
    </SectionCard>
  );

  const assetSyms = Array.from(new Set([...Object.keys(state?.spendableByAsset ?? {}), ...Object.keys(state?.pendingByAsset ?? {})]));
  const notes = state?.notes ?? [], inFlight = state?.inFlightOps ?? [], cached = state?.cachedCircuits?.length ?? 0;
  const canOperate = Boolean(onlineAllowed && sidecarVerified && canSend && state?.workerAvailable);

  return (
    <div className="space-y-4">
      <TechnicalErrorBanner error={errorMsg} />
      <SectionCard title="Privacy Pools v2 (0xbow)" icon={<ShieldCheck aria-hidden="true" className="h-4 w-4" />} className="p-5 space-y-4"
        badge={<StatusPill tone={state?.perTxTorIsolated && transportMode === "tor" ? "green" : "amber"} icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{transportMode === "tor" ? "Per-tx Tor circuit" : "Tor required for isolation"}</StatusPill>}
        subtitle={`${state?.chainName ?? network} · Bulk-only ASP firewall · Groth16 BN254`}
        actions={<>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || panelOp.busy} onClick={() => runOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 ASP state synced")}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${panelOp.isBusy("sync") ? "animate-spin" : ""}`} /><span>{panelOp.isBusy("sync") ? "Syncing ASP…" : "Sync ASP"}</span></button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || panelOp.busy} onClick={() => runOp("prewarm", () => shieldedWalletIpc.privacyPoolsPrewarm(), "Privacy Pools v2 circuits verified & cached")}><Download aria-hidden="true" className="h-3.5 w-3.5" /><span>{panelOp.isBusy("prewarm") ? (artifactProg ? `Circuit ${artifactProg.done}/${artifactProg.total}…` : "Pre-warming…") : state?.artifactsReady ? "Verify circuits" : "Pre-warm circuits"}</span></button>
        </>}>
        {state && !state.workerAvailable && (
          <AlertBanner tone="warn" title="Privacy Pools v2 proving worker not ready on this device" actions={syncing || loading || loadingPoolStats ? <span className="inline-flex items-center gap-1.5 text-[12px] text-sec"><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />{syncing ? "Waiting for sync…" : "Refreshing…"}</span> : <button type="button" className="cloak-btn-secondary" onClick={() => void refreshAll()}>Refresh</button>}>
            <p className="text-sec">{syncing ? "Waiting for the active wallet sync to finish before re-checking the Privacy Pools v2 worker…" : (state.workerHint || "Install the anon_funds_ppv2 runtime pack (or bubblewrap on Linux) to generate Privacy Pools v2 proofs locally.")}</p>
          </AlertBanner>
        )}
        <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
          { label: "ASP synced block", value: state?.syncedBlock ? state.syncedBlock.toLocaleString() : "Not synced" },
          { label: "Approved ASP leaves", value: (state?.aspLeafCount ?? 0).toLocaleString() },
          { label: "Pinned circuits", value: state?.artifactsReady ? "Ready" : `${cached} / ${cached + (state?.missingCircuits?.length ?? 0)}`, tone: state?.artifactsReady ? "ok" : "warn" },
          { label: "Verifier / Relayer", value: state?.verifierCodehashVerified && state?.relayerProcessorVerified ? "Pinned" : "Unverified", tone: state?.verifierCodehashVerified ? "ok" : "neutral" },
        ]} />
        <div className="space-y-2">
          <p className="text-[12.5px] font-semibold">Shielded balances</p>
          {!assetSyms.length ? <p className="text-[12.5px] text-sec">No Privacy Pools v2 notes on {state?.chainName ?? network} yet. Sync ASP or deposit to begin.</p> : (
            <div className="grid gap-2.5 sm:grid-cols-2">{assetSyms.map((sym) => { const pending = state?.pendingByAsset?.[sym]; return <SubtlePanel key={sym} className="min-w-0 p-3 space-y-1"><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{sym} · Spendable</p><p className="text-[18px] font-semibold tabular-nums [overflow-wrap:anywhere]">{formatDecimalString(state?.spendableByAsset?.[sym] ?? "0")} {sym}</p>{pending && pending !== "0" && <div className="flex flex-wrap items-center gap-2 text-[11.5px]"><StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>ASP Pending</StatusPill><span className="tabular-nums text-sec [overflow-wrap:anywhere]">+{formatDecimalString(pending)} {sym}</span></div>}</SubtlePanel>; })}</div>
          )}
        </div>
        {canSend && <div className="flex flex-wrap items-center gap-2 pt-1">{(Object.keys(OP_META) as PrivacyPoolsOpKind[]).map((k) => { const { btn, Icon, primary } = OP_META[k]; return <button key={k} type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={!canOperate} onClick={() => openOp(k)}><Icon aria-hidden="true" className="h-3.5 w-3.5" /><span>{btn}</span></button>; })}</div>}
      </SectionCard>

      {notes.length > 0 && (
        <SectionCard title="Privacy Pools Notes" subtitle="Notes stay locked under ASP Pending until included in a verified bulk ASP root. Ragequit exits publicly to the original depositor address." className="p-5 space-y-3">
          <ul className="divide-y divide-hairline">{notes.slice(0, notesLimit).map((n) => (
            <li key={n.commitment} className="flex flex-wrap items-center justify-between gap-3 py-2.5 text-[12.5px]">
              <div className="space-y-0.5 min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2"><span className="font-semibold tabular-nums [overflow-wrap:anywhere]">{formatDecimalString(n.amountDecimal)} {n.assetSymbol}</span><StatusPill tone={n.spendable ? "green" : n.status === "in_flight" ? "neutral" : "amber"}>{n.spendable ? "ASP Approved" : n.status === "asp_screening_pending" ? "ASP Pending" : n.status === "in_flight" ? "In flight" : n.status}</StatusPill></div>
                <p className="text-[11.5px] text-sec font-mono-cloak truncate" title={n.commitment}>Commitment {n.commitmentPrefix}{n.depositTxHash ? ` · tx ${shortShieldedAddress(n.depositTxHash)}` : ""}</p>
              </div>
              {n.ragequitEligible && canOperate && <button type="button" className="cloak-btn-secondary shrink-0 text-[11.5px]" onClick={() => openOp("ragequit_public_exit", { asset: n.assetSymbol, amount: n.amountDecimal, noteCommitment: n.commitment })}>Ragequit note</button>}
            </li>
          ))}</ul>
          <ShowMoreFooter shown={notesLimit} total={notes.length} onMore={() => setNotesLimit((n) => n + 50)} />
        </SectionCard>
      )}

      {inFlight.length > 0 && (
        <SectionCard title="In-Flight Recovery" icon={<Wrench aria-hidden="true" className="h-4 w-4" />} className="p-5 space-y-2.5"
          actions={<button type="button" className="cloak-btn-secondary" disabled={!onlineAllowed || panelOp.busy} onClick={() => runOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(), "Reconciled in-flight Privacy Pools operations")}>{panelOp.isBusy("reconcile") ? "Reconciling…" : "Reconcile all"}</button>}>
          <ul className="divide-y divide-hairline text-[12px]">{inFlight.slice(0, inFlightLimit).map((row) => (
            <li key={row.opId} className="flex flex-wrap items-center justify-between gap-2 py-2">
              <div className="min-w-0 flex-1 [overflow-wrap:anywhere]"><span className="font-semibold">{row.kind}</span> · <code className="font-mono-cloak text-sec [overflow-wrap:anywhere]">{row.opId}</code>{row.txHash && <> · <code className="font-mono-cloak">{shortShieldedAddress(row.txHash)}</code></>}</div>
              <div className="flex shrink-0 items-center gap-2"><StatusPill tone="amber">{row.status}</StatusPill><button type="button" className="cloak-btn-secondary text-[11px]" disabled={!onlineAllowed || panelOp.busy} onClick={() => runOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(row.opId), `Reconciled ${row.opId}`)}>Reconcile</button></div>
            </li>
          ))}</ul>
          <ShowMoreFooter shown={inFlightLimit} total={inFlight.length} onMore={() => setInFlightLimit((n) => n + 50)} />
        </SectionCard>
      )}

      <PoolExplorerSection title="Privacy Pools v2 Pool Explorer" data={poolStats ?? state?.poolStats ?? null} loading={loading || loadingPoolStats} canSelectAmount={canOperate} onlineAllowed={onlineAllowed} onRefresh={() => void refreshAll()} onSyncNow={() => runOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 ASP state synced")} onSelectAmount={(amt, sym) => openOp("deposit", { asset: sym, amount: amt })} />

      {opModal && (
        <ShieldedTxStepModal open title={OP_META[opModal.kind].title} subtitle={`${state?.chainName ?? network} · Per-tx Tor isolated`} busy={execAct.busy || prepareAct.busy} onClose={() => setOpModal(null)} step={executed ? "done" : plan ? "review" : "form"}
          done={{ title: `Submitted (${executed?.status ?? ""})`, body: <p className="text-sec">Tor circuit scope: <code className="font-mono-cloak">{executed?.torCircuitScope}</code></p>, hashes: executed ? [executed.txHash] : [], onCopyHash: (h) => void shieldedWalletIpc.copySecret(h, true).then(() => onAnnounce("Transaction hash copied")) }}
          review={{
            rows: plan ? [{ label: "Route", value: <span className="font-medium">{plan.routeLabel}</span> }, { label: "Amount", value: <span className="font-semibold">{formatDecimalString(plan.amountDecimal)} {plan.assetSymbol}</span> }, { label: "Recipient", value: plan.recipient ? shortShieldedAddress(plan.recipient) : "", mono: true, show: Boolean(plan.recipient) }, { label: "Fee", value: `${formatDecimalString(plan.feeDecimal)} ${plan.feeSymbol}` }, { label: "Tor isolation", value: plan.torCircuitScope, mono: true }, { label: "Expires", value: <span className={planExpired ? "text-err font-semibold" : "text-sec"}>{planExpired ? "Expired — go Back to re-quote" : `In ${formatCountdown(secondsLeft)}`}</span> }] : [],
            extra: plan && <><AlertBanner tone={plan.requiresRagequitAck ? "warn" : "info"}><p className="text-sec">{plan.privacyImpactSummary}</p></AlertBanner>{plan.requiresRagequitAck && <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={form.ragequitAck} onChange={(e) => setForm((f) => ({ ...f, ragequitAck: e.target.checked }))} /><span>I understand Ragequit is a <strong>public on-chain exit</strong> back to the original depositor address and permanently links this note publicly.</span></label>}</>,
            error: execAct.error, status: stepLabel ?? "Proving & broadcasting…", confirmLabel: plan ? OP_META[plan.kind].verb : "Confirm", busyLabel: "Executing…", disabled: planExpired || Boolean(plan?.requiresRagequitAck && !form.ragequitAck), busy: execAct.busy,
            onBack: () => { setPlan(null); setForm((f) => ({ ...f, ragequitAck: false })); execAct.clearError(); }, onConfirm: () => void execAct.run(),
          }}
          form={{
            error: prepareAct.error, submitLabel: "Review plan", busyLabel: "Preparing quote…", busy: prepareAct.busy, onSubmit: (e) => { e.preventDefault(); if (!prepareAct.busy) void prepareAct.run(); },
            slot: <>
              <FormRow label="Asset" htmlFor={`${id}-asset`}><select id={`${id}-asset`} className="cloak-input w-full" value={form.asset} onChange={(e) => setForm((f) => ({ ...f, asset: e.target.value, riskAck: false }))}>{routeSymbols.map((s) => { const m = routes.find((r) => routeSymbol(r) === s); return <option key={s} value={s}>{m ? routeLabel(m) : s}</option>; })}</select></FormRow>
              <FormRow label={`Amount (${form.asset})`} htmlFor={`${id}-amt`}><input id={`${id}-amt`} type="text" maxLength={32} inputMode="decimal" autoComplete="off" value={form.amount} onChange={(e) => setForm((f) => ({ ...f, amount: e.target.value, riskAck: false }))} placeholder="0.01" className="cloak-input w-full font-mono-cloak tabular-nums" /></FormRow>
              {OP_META[opModal.kind].needsRcpt && <FormRow label="Recipient address" htmlFor={`${id}-rcpt`} actions={opModal.kind === "relayed_withdraw" && <button type="button" disabled={allocFresh} className="text-[12px] font-medium underline underline-offset-2 cursor-pointer text-sec" onClick={() => { setAllocFresh(true); void shieldedWalletIpc.allocateEphemeralRecipient("ppv2_withdraw").then((e) => setForm((f) => ({ ...f, recipient: e.address, riskAck: false }))).catch((err) => setErrorMsg(errText(err))).finally(() => setAllocFresh(false)); }}>{allocFresh ? "Deriving…" : "Fresh address"}</button>}><input id={`${id}-rcpt`} type="text" maxLength={128} autoComplete="off" value={form.recipient} onChange={(e) => setForm((f) => ({ ...f, recipient: e.target.value, riskAck: false }))} placeholder="0x…" className="cloak-input w-full font-mono-cloak text-[12.5px]" /></FormRow>}
              {routes.some((r) => r.kind === "yieldShareWrapped" && routeSymbol(r) === form.asset) && <label className="flex items-center gap-2 text-[12.5px] cursor-pointer"><input type="checkbox" checked={form.preferYield} onChange={(e) => setForm((f) => ({ ...f, preferYield: e.target.checked }))} /><span>Prefer yield-wrapped pool route when available</span></label>}
              <PrivacyHintsList hints={ppHints} title="Privacy Guardrails" symbol={form.asset} onSelectAmount={opModal.kind === "ragequit_public_exit" ? undefined : (a) => setForm((f) => ({ ...f, amount: a, riskAck: false }))} />
              {opModal.kind === "relayed_withdraw" && ppNeedsRiskAck && <label className="flex items-start gap-2 text-[12px] text-err cursor-pointer"><input type="checkbox" className="mt-0.5" checked={form.riskAck} onChange={(e) => setForm((f) => ({ ...f, riskAck: e.target.checked }))} /><span>I understand this exit has high on-chain linkability risk and still want to proceed.</span></label>}
            </>,
          }}
        />
      )}
    </div>
  );
}
