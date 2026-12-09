import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  AlertTriangle, ArrowDownLeft, ArrowUpRight, CheckCircle2, Clock, Copy, Download,
  Loader2, Lock, RefreshCw, Send, ShieldCheck, Wrench,
} from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, FormRow, MetricStrip, SectionCard, SubtlePanel, TechnicalErrorBanner, useQuoteCountdown } from "./primitives";
import { PoolExplorerSection } from "./PoolExplorerSection";
import type {
  PoolStatsResponseDto, PrivacyPoolsExecutedReplyDto, PrivacyPoolsLiveStateDto, PrivacyPoolsOpKind,
  PrivacyPoolsPreparedPlanDto, PrivacyPoolsRouteDto, ShieldedWalletNetwork, TransportMode,
} from "../types/shieldedWallet";
import { isQuoteExpired, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";

const OP_LABELS: Record<PrivacyPoolsOpKind, { title: string; verb: string; needsRecipient: boolean }> = {
  deposit: { title: "Privacy Pools Deposit", verb: "Deposit", needsRecipient: false },
  relayed_withdraw: { title: "Relayed Withdraw", verb: "Withdraw via relayer", needsRecipient: true },
  private_transfer: { title: "Private Transfer", verb: "Transfer privately", needsRecipient: true },
  ragequit_public_exit: { title: "Ragequit (Public Exit)", verb: "Confirm public Ragequit", needsRecipient: false },
};
const routeSymbol = (r: PrivacyPoolsRouteDto) => r.symbol ?? r.externalSymbol ?? r.external_symbol ?? "ETH";
const routeLabel = (r: PrivacyPoolsRouteDto) => {
  const sym = routeSymbol(r);
  const share = r.shareSymbol ?? r.share_symbol;
  return share ? `${sym} (yield-wrapped ${share})` : `${sym} (direct pool)`;
};

export function PrivacyPoolsPanel({
  network, transportMode, onlineAllowed, sidecarVerified, canSend, syncing = false, syncSeq = 0, onSwitchNetwork, onAnnounce,
}: {
  network: ShieldedWalletNetwork; transportMode: TransportMode; onlineAllowed: boolean;
  sidecarVerified: boolean; canSend: boolean; syncing?: boolean; syncSeq?: number; onSwitchNetwork: (net: ShieldedWalletNetwork) => void; onAnnounce: (msg: string) => void;
}) {
  const [state, setState] = useState<PrivacyPoolsLiveStateDto | null>(null);
  const [poolStats, setPoolStats] = useState<PoolStatsResponseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingPoolStats, setLoadingPoolStats] = useState(false);
  const [busyOp, setBusyOp] = useState<null | "prewarm" | "sync" | "reconcile">(null);
  const [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [stepLabel, setStepLabel] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const [opModal, setOpModal] = useState<{ kind: PrivacyPoolsOpKind; asset?: string; amount?: string; noteCommitment?: string } | null>(null);
  const [asset, setAsset] = useState("ETH");
  const [amount, setAmount] = useState("");
  const [recipient, setRecipient] = useState("");
  const [preferYield, setPreferYield] = useState(false);
  const [ragequitAck, setRagequitAck] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [plan, setPlan] = useState<PrivacyPoolsPreparedPlanDto | null>(null);
  const [executed, setExecuted] = useState<PrivacyPoolsExecutedReplyDto | null>(null);
  const [modalErr, setModalErr] = useState<string | null>(null);
  const idPrefix = useId(), refreshSeqRef = useRef(0), refreshingRef = useRef(false);
  const syncingRef = useRef(syncing);
  syncingRef.current = syncing;
  const { nowUnix, secondsLeft } = useQuoteCountdown(plan?.expiresAtUnix);
  const planExpired = plan ? isQuoteExpired(plan.expiresAtUnix, nowUnix) : false;

  const refreshAll = useCallback(async (force = false) => {
    if (refreshingRef.current && !force) return;
    refreshingRef.current = true;
    const seq = ++refreshSeqRef.current;
    setLoading(true); setLoadingPoolStats(false); setErrorMsg(null);
    try {
      const st = await shieldedWalletIpc.privacyPoolsState();
      if (refreshSeqRef.current !== seq) return;
      setState(st);
      setLoading(false);
      refreshingRef.current = false;
      if (st.supportedOnChain && onlineAllowed && !syncingRef.current) {
        setLoadingPoolStats(true);
        void shieldedWalletIpc.poolStats("privacy_pools_v2").then((ps) => {
          if (refreshSeqRef.current === seq && ps) setPoolStats(ps);
        }).catch(() => {}).finally(() => {
          if (refreshSeqRef.current === seq) setLoadingPoolStats(false);
        });
      }
    } catch (err) {
      if (refreshSeqRef.current === seq) { setErrorMsg(errText(err)); setLoading(false); refreshingRef.current = false; }
    }
  }, [onlineAllowed]);

  useEffect(() => {
    setPlan(null); setExecuted(null); setRagequitAck(false); setModalErr(null);
    setOpModal((prev) => (executing ? prev : null));
    void refreshAll(true);
  }, [network, refreshAll]);
  useEffect(() => {
    if (syncSeq > 0) void refreshAll();
  }, [syncSeq, refreshAll]);
  useTauriEvent(shieldedWalletIpc.onProgress, (evt) => {
    if (evt.kind === "artifact") setArtifactProg({ circuit: evt.circuit, done: evt.done, total: evt.total });
    if (evt.kind === "step") setStepLabel(evt.step);
  });

  const routes = state?.routes ?? [];
  const routeSymbols = useMemo(() => {
    const syms = Array.from(new Set(routes.map(routeSymbol)));
    return syms.length > 0 ? syms : ["ETH", "USDC"];
  }, [routes]);

  const openOperation = (kind: PrivacyPoolsOpKind, opts?: { asset?: string; amount?: string; noteCommitment?: string }) => {
    setOpModal({ kind, ...opts });
    setAsset(opts?.asset ?? routeSymbols[0] ?? "ETH");
    setAmount(opts?.amount ?? "");
    setRecipient("");
    setPreferYield(false);
    setRagequitAck(false);
    setPlan(null);
    setExecuted(null);
    setModalErr(null);
    setStepLabel(null);
  };

  const runPanelOp = async (kind: "prewarm" | "sync" | "reconcile", fn: () => Promise<PrivacyPoolsLiveStateDto>, msg: string) => {
    const seq = ++refreshSeqRef.current;
    setBusyOp(kind); setErrorMsg(null); setArtifactProg(null);
    try {
      const next = await fn();
      if (refreshSeqRef.current !== seq) return;
      setState(next);
      onAnnounce(msg);
      if (kind === "sync") {
        const ps = await shieldedWalletIpc.poolStats("privacy_pools_v2").catch(() => null);
        if (refreshSeqRef.current === seq && ps) setPoolStats(ps);
      }
    } catch (err) { if (refreshSeqRef.current === seq) setErrorMsg(errText(err)); }
    finally { if (refreshSeqRef.current === seq) { setBusyOp(null); setArtifactProg(null); } }
  };

  const handlePrepare = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!opModal || preparing) return;
    setModalErr(null);
    if (!amount.trim()) return setModalErr("Enter an amount greater than zero.");
    if (OP_LABELS[opModal.kind].needsRecipient && !recipient.trim()) return setModalErr("Enter a destination address.");
    setPreparing(true);
    try {
      const nextPlan = await shieldedWalletIpc.privacyPoolsPrepare({
        kind: opModal.kind, assetSymbol: asset, amountDecimal: amount.trim(),
        recipient: recipient.trim() || null, noteCommitment: opModal.noteCommitment ?? null, preferYieldRoute: preferYield,
      });
      setPlan(nextPlan);
    } catch (err) { setModalErr(errText(err)); } finally { setPreparing(false); }
  };

  const handleExecute = async () => {
    if (!plan || executing || planExpired) return;
    if (plan.requiresRagequitAck && !ragequitAck) return setModalErr("Confirm the public Ragequit disclosure before continuing.");
    setModalErr(null); setExecuting(true); setStepLabel("proving");
    try {
      const reply = await shieldedWalletIpc.privacyPoolsExecute({
        opId: plan.opId, planSha256: plan.planSha256, explicitRagequitAck: plan.requiresRagequitAck ? ragequitAck : false,
      });
      setExecuted(reply);
      setState(reply.state);
      onAnnounce(`${OP_LABELS[plan.kind].title} submitted`);
    } catch (err) { setModalErr(errText(err)); } finally { setExecuting(false); setStepLabel(null); }
  };

  if (loading && !state) {
    return <div role="status" className="flex items-center gap-2 py-8 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Privacy Pools v2 state…</span></div>;
  }

  if (state && !state.supportedOnChain) {
    return (
      <SectionCard title="Privacy Pools v2 (0xbow)" subtitle="Available on Base, Ethereum, and Sepolia with per-transaction Tor circuit isolation and bulk-only ASP screening." className="p-5 space-y-4">
        <AlertBanner tone="info" title={`Not deployed on ${state.chainName ?? network}`}>
          <p className="text-sec">Switch your active Cloak Private Funds network to Base or Ethereum to deposit, transfer, or withdraw with Privacy Pools v2.</p>
        </AlertBanner>
        <div className="flex flex-wrap gap-2">
          <button type="button" className="cloak-btn-primary" onClick={() => onSwitchNetwork("base")}>Switch to Base</button>
          <button type="button" className="cloak-btn-secondary" onClick={() => onSwitchNetwork("ethereum")}>Switch to Ethereum</button>
          <button type="button" className="cloak-btn-secondary" onClick={() => onSwitchNetwork("sepolia")}>Switch to Sepolia</button>
        </div>
      </SectionCard>
    );
  }

  const spendableEntries = Object.entries(state?.spendableByAsset ?? {});
  const pendingEntries = Object.entries(state?.pendingByAsset ?? {});
  const notes = state?.notes ?? [];
  const inFlight = state?.inFlightOps ?? [];
  const missingCircuits = state?.missingCircuits ?? [];
  const canOperate = Boolean(onlineAllowed && sidecarVerified && canSend && state?.workerAvailable);

  return (
    <div className="space-y-4">
      <TechnicalErrorBanner error={errorMsg} />

      <SectionCard title="Privacy Pools v2 (0xbow)" icon={<ShieldCheck aria-hidden="true" className="h-4 w-4" />}
        badge={<StatusPill tone={state?.perTxTorIsolated && transportMode === "tor" ? "green" : "amber"} icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{transportMode === "tor" ? "Per-tx Tor circuit" : "Tor required for isolation"}</StatusPill>}
        subtitle={`${state?.chainName ?? network} · Bulk-only ASP firewall · Groth16 BN254`}
        actions={<>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || busyOp !== null}
            onClick={() => void runPanelOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 ASP state synced")}>
            <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busyOp === "sync" ? "animate-spin" : ""}`} />
            <span>{busyOp === "sync" ? "Syncing ASP…" : "Sync ASP"}</span>
          </button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || busyOp !== null}
            onClick={() => void runPanelOp("prewarm", () => shieldedWalletIpc.privacyPoolsPrewarm(), "Privacy Pools v2 circuits verified & cached")}>
            <Download aria-hidden="true" className="h-3.5 w-3.5" />
            <span>{busyOp === "prewarm" ? (artifactProg ? `Circuit ${artifactProg.done}/${artifactProg.total}…` : "Pre-warming…") : state?.artifactsReady ? "Verify circuits" : "Pre-warm circuits"}</span>
          </button>
        </>}
        className="p-5 space-y-4">

        {state && !state.workerAvailable && (
          <AlertBanner tone="warn" title="Privacy Pools v2 proving worker not ready on this device" actions={
            syncing || loading || loadingPoolStats ? (
              <span className="inline-flex items-center gap-1.5 text-[12px] text-sec"><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />{syncing ? "Waiting for sync…" : "Refreshing…"}</span>
            ) : (
              <button type="button" className="cloak-btn-secondary" onClick={() => void refreshAll()}>Refresh</button>
            )
          }>
            <p className="text-sec">{syncing ? "Waiting for the active wallet sync to finish before re-checking the Privacy Pools v2 worker…" : (state.workerHint || "Install the anon_funds_ppv2 runtime pack (or bubblewrap on Linux) to generate Privacy Pools v2 proofs locally.")}</p>
          </AlertBanner>
        )}

        <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
          { label: "ASP synced block", value: state?.syncedBlock ? state.syncedBlock.toLocaleString() : "Not synced" },
          { label: "Approved ASP leaves", value: (state?.aspLeafCount ?? 0).toLocaleString() },
          { label: "Pinned circuits", value: state?.artifactsReady ? "Ready" : `${(state?.cachedCircuits?.length ?? 0)} / ${(state?.cachedCircuits?.length ?? 0) + missingCircuits.length}`, tone: state?.artifactsReady ? "ok" : "warn" },
          { label: "Verifier / Relayer", value: state?.verifierCodehashVerified && state?.relayerProcessorVerified ? "Pinned" : "Unverified", tone: state?.verifierCodehashVerified ? "ok" : "neutral" },
        ]} />

        <div className="space-y-2">
          <p className="text-[12.5px] font-semibold">Shielded balances</p>
          {spendableEntries.length === 0 && pendingEntries.length === 0 ? (
            <p className="text-[12.5px] text-sec">No Privacy Pools v2 notes on {state?.chainName ?? network} yet. Sync ASP or deposit to begin.</p>
          ) : (
            <div className="grid gap-2.5 sm:grid-cols-2">
              {Array.from(new Set([...spendableEntries.map(([k]) => k), ...pendingEntries.map(([k]) => k)])).map((sym) => {
                const spendable = state?.spendableByAsset?.[sym] ?? "0";
                const pending = state?.pendingByAsset?.[sym];
                return (
                  <SubtlePanel key={sym} className="p-3 space-y-1">
                    <p className="text-[11.5px] text-sec">{sym} · Spendable</p>
                    <p className="text-[18px] font-semibold tabular-nums">{spendable} {sym}</p>
                    {pending && pending !== "0" && (
                      <div className="flex items-center gap-2 text-[11.5px]"><StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>ASP Pending</StatusPill><span className="tabular-nums text-sec">+{pending} {sym}</span></div>
                    )}
                  </SubtlePanel>
                );
              })}
            </div>
          )}
        </div>

        {canSend && (
          <div className="flex flex-wrap items-center gap-2 pt-1">
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!canOperate} onClick={() => openOperation("deposit")}><ArrowDownLeft aria-hidden="true" className="h-3.5 w-3.5" /><span>Deposit</span></button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!canOperate} onClick={() => openOperation("relayed_withdraw")}><ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" /><span>Withdraw</span></button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!canOperate} onClick={() => openOperation("private_transfer")}><Send aria-hidden="true" className="h-3.5 w-3.5" /><span>Transfer</span></button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={!canOperate} onClick={() => openOperation("ragequit_public_exit")}><AlertTriangle aria-hidden="true" className="h-3.5 w-3.5" /><span>Ragequit</span></button>
          </div>
        )}
      </SectionCard>

      {notes.length > 0 && (
        <SectionCard title="Privacy Pools Notes" subtitle="Notes stay locked under ASP Pending until included in a verified bulk ASP root. Ragequit exits publicly to the original depositor address." className="p-5 space-y-3">
          <ul className="divide-y divide-hairline">
            {notes.map((n) => (
              <li key={n.commitment} className="flex flex-wrap items-center justify-between gap-3 py-2.5 text-[12.5px]">
                <div className="space-y-0.5 min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-semibold tabular-nums">{n.amountDecimal} {n.assetSymbol}</span>
                    <StatusPill tone={n.spendable ? "green" : n.status === "in_flight" ? "neutral" : "amber"}>
                      {n.spendable ? "ASP Approved" : n.status === "asp_screening_pending" ? "ASP Pending" : n.status === "in_flight" ? "In flight" : n.status}
                    </StatusPill>
                  </div>
                  <p className="text-[11.5px] text-sec font-mono-cloak truncate">Commitment {n.commitmentPrefix}{n.depositTxHash ? ` · tx ${shortShieldedAddress(n.depositTxHash)}` : ""}</p>
                </div>
                {n.ragequitEligible && canOperate && (
                  <button type="button" className="cloak-btn-secondary text-[11.5px]"
                    onClick={() => openOperation("ragequit_public_exit", { asset: n.assetSymbol, amount: n.amountDecimal, noteCommitment: n.commitment })}>
                    Ragequit note
                  </button>
                )}
              </li>
            ))}
          </ul>
        </SectionCard>
      )}

      {inFlight.length > 0 && (
        <SectionCard title="In-Flight Recovery" icon={<Wrench aria-hidden="true" className="h-4 w-4" />}
          actions={<button type="button" className="cloak-btn-secondary" disabled={!onlineAllowed || busyOp !== null}
            onClick={() => void runPanelOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(), "Reconciled in-flight Privacy Pools operations")}>{busyOp === "reconcile" ? "Reconciling…" : "Reconcile all"}</button>}
          className="p-5 space-y-2.5">
          <ul className="divide-y divide-hairline text-[12px]">
            {inFlight.map((row) => (
              <li key={row.opId} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <div><span className="font-semibold">{row.kind}</span> · <code className="font-mono-cloak text-sec">{row.opId}</code>{row.txHash && <> · <code className="font-mono-cloak">{shortShieldedAddress(row.txHash)}</code></>}</div>
                <div className="flex items-center gap-2">
                  <StatusPill tone="amber">{row.status}</StatusPill>
                  <button type="button" className="cloak-btn-secondary text-[11px]" disabled={!onlineAllowed || busyOp !== null}
                    onClick={() => void runPanelOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(row.opId), `Reconciled ${row.opId}`)}>Reconcile</button>
                </div>
              </li>
            ))}
          </ul>
        </SectionCard>
      )}

      <PoolExplorerSection title="Privacy Pools v2 Pool Explorer" data={poolStats ?? state?.poolStats ?? null} loading={loading || loadingPoolStats}
        canSelectAmount={canOperate} onlineAllowed={onlineAllowed} onRefresh={() => void refreshAll()}
        onSyncNow={() => void runPanelOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 ASP state synced")}
        onSelectAmount={(amt, sym) => openOperation("deposit", { asset: sym, amount: amt })} />

      {opModal && (
        <Modal open={true} onClose={() => { if (!executing && !preparing) setOpModal(null); }} title={OP_LABELS[opModal.kind].title} subtitle={`${state?.chainName ?? network} · Per-tx Tor isolated`} maxWidth="max-w-lg">
          {executed ? (
            <div className="space-y-4">
              <AlertBanner tone="ok" icon={<CheckCircle2 aria-hidden="true" className="h-4 w-4" />} title={`Submitted (${executed.status})`}>
                <p className="text-sec">Tor circuit scope: <code className="font-mono-cloak">{executed.torCircuitScope}</code></p>
              </AlertBanner>
              <SubtlePanel className="flex items-center justify-between gap-2">
                <code className="font-mono-cloak text-[12px] truncate" title={executed.txHash}>{shortShieldedAddress(executed.txHash)}</code>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" onClick={async () => { await shieldedWalletIpc.copySecret(executed.txHash, true); onAnnounce("Transaction hash copied"); }}><Copy aria-hidden="true" className="h-3 w-3" />Copy</button>
              </SubtlePanel>
              <div className="flex justify-end"><button type="button" className="cloak-btn-primary" onClick={() => setOpModal(null)}>Done</button></div>
            </div>
          ) : plan ? (
            <div className="space-y-4">
              <dl className="divide-y divide-hairline rounded-[8px] bg-subtle border border-hairline text-[12.5px]">
                <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Route</dt><dd className="font-medium">{plan.routeLabel}</dd></div>
                <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Amount</dt><dd className="font-semibold tabular-nums">{plan.amountDecimal} {plan.assetSymbol}</dd></div>
                {plan.recipient && <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Recipient</dt><dd className="font-mono-cloak">{shortShieldedAddress(plan.recipient)}</dd></div>}
                <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Fee</dt><dd className="tabular-nums">{plan.feeDecimal} {plan.feeSymbol}</dd></div>
                <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Tor isolation</dt><dd className="font-mono-cloak">{plan.torCircuitScope}</dd></div>
                <div className="flex justify-between gap-2 px-3 py-2"><dt className="text-sec">Expires</dt><dd className={`tabular-nums ${planExpired ? "text-err font-semibold" : "text-sec"}`}>{planExpired ? "Expired — go Back to re-quote" : `In ${secondsLeft}s`}</dd></div>
              </dl>
              <AlertBanner tone={plan.requiresRagequitAck ? "warn" : "info"}><p className="text-sec">{plan.privacyImpactSummary}</p></AlertBanner>
              {plan.requiresRagequitAck && (
                <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
                  <input type="checkbox" className="mt-0.5" checked={ragequitAck} onChange={(e) => setRagequitAck(e.target.checked)} />
                  <span>I understand Ragequit is a <strong>public on-chain exit</strong> back to the original depositor address and permanently links this note publicly.</span>
                </label>
              )}
              <TechnicalErrorBanner error={modalErr} />
              <div className="flex items-center justify-between gap-2 pt-1">
                <div className="text-[12px] text-sec flex items-center gap-1.5">{executing && <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>{stepLabel ?? "Proving & broadcasting…"}</span></>}</div>
                <div className="flex gap-2">
                  <button type="button" className="cloak-btn-secondary" disabled={executing} onClick={() => { setPlan(null); setRagequitAck(false); setModalErr(null); }}>Back</button>
                  <button type="button" className="cloak-btn-primary" disabled={executing || planExpired || (plan.requiresRagequitAck && !ragequitAck)} onClick={() => void handleExecute()}>
                    {executing ? "Executing…" : OP_LABELS[plan.kind].verb}
                  </button>
                </div>
              </div>
            </div>
          ) : (
            <form onSubmit={(e) => void handlePrepare(e)} className="space-y-4" noValidate>
              <FormRow label="Asset" htmlFor={`${idPrefix}-asset`}>
                <select id={`${idPrefix}-asset`} className="cloak-input w-full" value={asset} onChange={(e) => setAsset(e.target.value)}>
                  {routeSymbols.map((s) => {
                    const matched = routes.find((r) => routeSymbol(r) === s);
                    return <option key={s} value={s}>{matched ? routeLabel(matched) : s}</option>;
                  })}
                </select>
              </FormRow>
              <FormRow label={`Amount (${asset})`} htmlFor={`${idPrefix}-amt`}>
                <input id={`${idPrefix}-amt`} type="text" inputMode="decimal" autoComplete="off" value={amount} onChange={(e) => setAmount(e.target.value)} placeholder="0.01" className="cloak-input w-full font-mono-cloak tabular-nums" />
              </FormRow>
              {OP_LABELS[opModal.kind].needsRecipient && (
                <FormRow label="Recipient address" htmlFor={`${idPrefix}-rcpt`}>
                  <input id={`${idPrefix}-rcpt`} type="text" autoComplete="off" value={recipient} onChange={(e) => setRecipient(e.target.value)} placeholder="0x…" className="cloak-input w-full font-mono-cloak text-[12.5px]" />
                </FormRow>
              )}
              {routes.some((r) => r.kind === "yieldShareWrapped" && routeSymbol(r) === asset) && (
                <label className="flex items-center gap-2 text-[12.5px] cursor-pointer">
                  <input type="checkbox" checked={preferYield} onChange={(e) => setPreferYield(e.target.checked)} />
                  <span>Prefer yield-wrapped pool route when available</span>
                </label>
              )}
              <TechnicalErrorBanner error={modalErr} />
              <div className="flex justify-end gap-2">
                <button type="button" className="cloak-btn-secondary" disabled={preparing} onClick={() => setOpModal(null)}>Cancel</button>
                <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={preparing}>
                  {preparing && <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />}
                  <span>{preparing ? "Preparing quote…" : "Review plan"}</span>
                </button>
              </div>
            </form>
          )}
        </Modal>
      )}
    </div>
  );
}
