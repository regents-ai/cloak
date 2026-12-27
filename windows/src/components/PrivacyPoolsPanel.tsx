import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, ArrowDownLeft, ArrowUpRight, Clock, Download, Loader2, Lock, Send, Wrench } from "lucide-react";
import { CopySnippet, StatusPill } from "./Controls";
import { IntegrationLogo } from "./ProviderLogos";
import { OutsideLink } from "./Feedback";
import { AlertBanner, CopyButton, FormRow, MetricStrip, PaginatedList, PrivacyExitRiskAck, PrivacyHintsList, RefreshButton, SectionCard, SubtlePanel, TechnicalErrorBanner, useQuoteCountdown } from "./primitives";
import { FreshRecipientButton } from "./WalletPrimitives";
import { PoolExplorerSection } from "./PoolExplorerSection";
import { ShieldedTxStepModal, useKnownPersonas } from "./ShieldedWalletActionModal";
import type {
  PoolStatsResponseDto, PrivacyPoolsExecutedReplyDto, PrivacyPoolsLiveStateDto, PrivacyPoolsOpKind,
  PrivacyPoolsPreparedPlanDto, PrivacyPoolsRouteDto, ShieldedWalletNetwork, TransportMode,
} from "../types/shieldedWallet";
import { classifySettlementStatus, evaluatePrivacyHints, isQuoteExpired, isValidEvmAddress, parseShieldedAmount, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText, formatCountdown, formatDecimalString } from "../lib/format";
import { useAsyncAction, useKeyedAsync, useTauriEvent } from "../lib/hooks";
import { createRefreshLock } from "../lib/stateHelpers";
import { humanizeSlug } from "../lib/uiHelpers";

const OP_META: Record<PrivacyPoolsOpKind, { title: string; verb: string; btn: string; Icon: typeof Send; needsRcpt: boolean; primary?: boolean }> = {
  deposit: { title: "Privacy Pools Deposit", verb: "Deposit", btn: "Deposit", Icon: ArrowDownLeft, needsRcpt: false, primary: true },
  relayed_withdraw: { title: "Private Withdraw", verb: "Withdraw privately", btn: "Withdraw", Icon: ArrowUpRight, needsRcpt: true },
  private_transfer: { title: "Private Transfer", verb: "Transfer privately", btn: "Transfer", Icon: Send, needsRcpt: true },
  ragequit_public_exit: { title: "Emergency Public Exit (Ragequit)", verb: "Confirm public exit", btn: "Ragequit", Icon: AlertTriangle, needsRcpt: false },
};
const PRIMARY_OPS: PrivacyPoolsOpKind[] = ["deposit", "relayed_withdraw", "private_transfer"];
const STATUS_OVERRIDES: Record<string, string> = { asp_screening_pending: "Pending review", in_flight: "In flight", in_flight_submitted: "In flight", settled: "Confirmed" };
const routeSymbol = (r: PrivacyPoolsRouteDto) => r.symbol ?? r.externalSymbol ?? r.external_symbol ?? "ETH";
const routeLabel = (r: PrivacyPoolsRouteDto) => { const s = routeSymbol(r), sh = r.shareSymbol ?? r.share_symbol; return sh ? `${s} (yield-wrapped ${sh})` : `${s} (direct pool)`; };
const formatOpStatus = (raw: string | null | undefined) => (raw && raw.toLowerCase().includes("revert") ? "Reverted" : humanizeSlug(raw, STATUS_OVERRIDES, "Submitted"));
const formatOpKind = (kind: string) => OP_META[kind as PrivacyPoolsOpKind]?.btn ?? humanizeSlug(kind);
const formatTorScope = (scope: string | null | undefined) => (!scope ? "Tor protected" : /(isolated|per_tx|circuit)/i.test(scope) ? "Isolated Tor circuit" : humanizeSlug(scope));

export function PrivacyPoolsPanel({
  network,
  transportMode,
  onlineAllowed,
  sidecarVerified,
  canSend,
  ownDepositAddress = null,
  syncing = false,
  syncSeq = 0,
  onSwitchNetwork,
  onAnnounce,
}: {
  network: ShieldedWalletNetwork;
  transportMode: TransportMode;
  onlineAllowed: boolean;
  sidecarVerified: boolean; canSend: boolean; ownDepositAddress?: string | null; syncing?: boolean; syncSeq?: number; onSwitchNetwork: (net: ShieldedWalletNetwork) => void; onAnnounce: (msg: string) => void;
}) {
  const [state, setState] = useState<PrivacyPoolsLiveStateDto | null>(null), [poolStats, setPoolStats] = useState<PoolStatsResponseDto | null>(null);
  const [loading, setLoading] = useState(false), [loadingPoolStats, setLoadingPoolStats] = useState(false);
  const [artifactProg, setArtifactProg] = useState<{ circuit: string; done: number; total: number } | null>(null);
  const [stepLabel, setStepLabel] = useState<string | null>(null), [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [opModal, setOpModal] = useState<{ kind: PrivacyPoolsOpKind; asset?: string; amount?: string; noteCommitment?: string } | null>(null);
  const [form, setForm] = useState({ asset: "ETH", amount: "", recipient: "", preferYield: false, ragequitAck: false, riskAck: false });
  const [ensPreview, setEnsPreview] = useState<{ name: string; address: string } | null>(null);
  const knownPersonas = useKnownPersonas(Boolean(opModal));
  const [plan, setPlan] = useState<PrivacyPoolsPreparedPlanDto | null>(null), [executed, setExecuted] = useState<PrivacyPoolsExecutedReplyDto | null>(null);
  const [prewarmVerifiedNotice, setPrewarmVerifiedNotice] = useState(false);
  const id = useId(), refreshLockRef = useRef(createRefreshLock()), syncingRef = useRef(syncing);
  syncingRef.current = syncing;
  const { nowUnix, secondsLeft } = useQuoteCountdown(plan?.expiresAtUnix), planExpired = plan ? isQuoteExpired(plan.expiresAtUnix, nowUnix) : false;

  const panelOp = useKeyedAsync(setErrorMsg);
  const resolveEnsRecipient = async (rawName: string): Promise<string> => {
    const trimmed = rawName.trim();
    const rec = await shieldedWalletIpc.resolveEns(trimmed);
    const addr = rec?.address?.trim() ?? "";
    if (!isValidEvmAddress(addr)) throw new Error(`ENS name ${trimmed} did not resolve to a valid Ethereum address.`);
    setEnsPreview({ name: trimmed, address: addr });
    return addr;
  };
  const prepareAct = useAsyncAction(async () => {
    if (!opModal || panelOp.isBusy("alloc") || panelOp.isBusy("ens")) return;
    if (!form.amount.trim()) throw new Error("Enter an amount greater than zero.");
    let rcpt = form.recipient.trim();
    if (OP_META[opModal.kind].needsRcpt) {
      if (!rcpt) throw new Error("Enter a destination address or .eth name.");
      if (rcpt.toLowerCase().endsWith(".eth")) rcpt = await resolveEnsRecipient(rcpt);
      else if (!isValidEvmAddress(rcpt)) throw new Error("Enter a valid 0x Ethereum address or .eth name.");
    }
    const rcptLower = rcpt.toLowerCase();
    const resolvedCollision = opModal.kind === "relayed_withdraw" && Boolean(rcptLower) && (ownDepositAddress?.trim().toLowerCase() === rcptLower || knownPersonas.some((k) => k.address.trim().toLowerCase() === rcptLower));
    if (opModal.kind === "relayed_withdraw" && (ppNeedsRiskAck || resolvedCollision) && !form.riskAck) throw new Error("Acknowledge the high linkability risk warning (or adjust amount / recipient) before reviewing.");
    setPlan(await shieldedWalletIpc.privacyPoolsPrepare({ kind: opModal.kind, assetSymbol: form.asset, amountDecimal: form.amount.trim(), recipient: rcpt || null, noteCommitment: opModal.noteCommitment ?? null, preferYieldRoute: form.preferYield }));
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

  useLayoutEffect(() => {
    const refreshLock = refreshLockRef.current;
    return () => { refreshLock.bump(); };
  }, []);
  useEffect(() => {
    setPlan(null);
    setExecuted(null);
    setForm((f) => ({ ...f, ragequitAck: false }));
    prepareAct.clearError();
    execAct.clearError();
    setOpModal((p) => (execAct.busy ? p : null));
    void refreshAll(true);
  }, [network, refreshAll]);
  useEffect(() => { if (syncSeq > 0) void refreshAll(); }, [syncSeq, refreshAll]);
  useTauriEvent(shieldedWalletIpc.onProgress, (e) => {
    if (e.kind === "artifact")
      setArtifactProg({ circuit: e.circuit, done: e.done, total: e.total });
    if (e.kind === "step") setStepLabel(e.step);
  });

  const routes = state?.routes ?? [], routeSymbols = useMemo(() => { const s = Array.from(new Set(routes.map(routeSymbol))); return s.length ? s : ["ETH", "USDC"]; }, [routes]);
  const openOp = (kind: PrivacyPoolsOpKind, o?: { asset?: string; amount?: string; noteCommitment?: string }) => {
    setOpModal({ kind, ...o });
    setForm({
      asset: o?.asset ?? routeSymbols[0] ?? "ETH",
      amount: o?.amount ?? "",
      recipient: "",
      preferYield: false,
      ragequitAck: false,
      riskAck: false,
    });
    setEnsPreview(null);
    setPlan(null);
    setExecuted(null);
    setStepLabel(null);
    prepareAct.clearError();
    execAct.clearError();
  };
  const ppHints = useMemo(() => {
    if (!opModal) return [];
    const dec = /^(USDC|USDT)$/i.test(form.asset) ? 6 : 18, parsed = parseShieldedAmount(form.amount, dec);
    const kind = opModal.kind === "deposit" ? "deposit" : opModal.kind === "private_transfer" ? "send" : "withdraw";
    const availStr = state?.spendableByAsset?.[form.asset], availP = availStr ? parseShieldedAmount(availStr, dec) : null;
    const recentAct = (state?.notes ?? []).map((n) => { const ts = (n as { createdAtUnix?: number }).createdAtUnix; const nd = /^(USDC|USDT)$/i.test(n.assetSymbol) ? 6 : 18; return { id: n.commitment, timestamp: ts && ts > 0 ? new Date(ts * 1000).toISOString() : "", kind: "deposit" as const, token: null, symbol: n.assetSymbol, amountUnits: parseShieldedAmount(n.amountDecimal, nd).units ?? "0", decimals: nd, feeUnits: null, status: "confirmed" as const, blockNumber: null, counterparty: null, txHash: n.depositTxHash ?? null, memo: null }; });
    const effRcpt = ensPreview && ensPreview.name.toLowerCase() === form.recipient.trim().toLowerCase() ? ensPreview.address : form.recipient;
    return evaluatePrivacyHints({ kind, symbol: form.asset, decimals: dec, amountUnits: parsed.ok ? parsed.units ?? null : null, transportMode, buckets: (poolStats ?? state?.poolStats)?.buckets ?? [], recentActivity: recentAct, notes: [], recipientAddress: opModal.kind === "relayed_withdraw" ? effRcpt : null, ownDepositAddress, knownPersonas, availableBalanceUnits: kind === "withdraw" && availP?.ok ? availP.units ?? null : null, usesRelayer: opModal.kind !== "ragequit_public_exit", isRagequit: opModal.kind === "ragequit_public_exit", aspLeafCount: state?.aspLeafCount ?? null });
  }, [opModal, form.asset, form.amount, form.recipient, ensPreview, state, poolStats, transportMode, ownDepositAddress, knownPersonas]);
  const ppNeedsRiskAck = ppHints.some((h) => h.requiresAck);
  const runOp = (kind: "prewarm" | "sync" | "reconcile", fn: () => Promise<PrivacyPoolsLiveStateDto>, msg: string) => {
    const seq = refreshLockRef.current.bump();
    return void panelOp.run(kind, async () => {
      setErrorMsg(null); setArtifactProg(null);
      try {
        const next = await fn();
        if (!refreshLockRef.current.isCurrent(seq)) return;
        setState(next); onAnnounce(msg);
        if (kind === "prewarm" && next.artifactsReady) setPrewarmVerifiedNotice(true);
        if (kind === "sync") { const ps = await shieldedWalletIpc.poolStats("privacy_pools_v2").catch(() => null); if (refreshLockRef.current.isCurrent(seq) && ps) setPoolStats(ps); }
      } finally { if (refreshLockRef.current.isCurrent(seq)) setArtifactProg(null); }
    });
  };

  if (loading && !state) return <div role="status" className="flex items-center gap-2 py-8 text-[13px] text-sec"><Loader2 aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Loading Privacy Pools v2 state…</span></div>;
  if (state && !state.supportedOnChain) return (
    <SectionCard title="Privacy Pools v2 (0xbow)" icon={<IntegrationLogo id="privacyPools" className="h-4 w-4 shrink-0" />} subtitle="Available on Base, Ethereum, and Sepolia with per-transaction Tor circuit isolation and bulk-only ASP screening." className="p-5 space-y-4">
      <AlertBanner tone="info" title={`Not deployed on ${state.chainName ?? network}`}><p className="text-sec">Switch your active Cloak Private Funds network to Base or Ethereum to deposit, transfer, or withdraw with Privacy Pools v2.</p></AlertBanner>
      <div className="flex flex-wrap gap-2">{([["base", "Switch to Base", true], ["ethereum", "Switch to Ethereum", false], ["sepolia", "Switch to Sepolia", false]] as const).map(([n, l, p]) => <button key={n} type="button" className={p ? "cloak-btn-primary" : "cloak-btn-secondary"} onClick={() => onSwitchNetwork(n)}>{l}</button>)}</div>
    </SectionCard>
  );

  const assetSyms = Array.from(new Set([...Object.keys(state?.spendableByAsset ?? {}), ...Object.keys(state?.pendingByAsset ?? {})]));
  const notes = state?.notes ?? [], inFlight = state?.inFlightOps ?? [], cached = state?.cachedCircuits?.length ?? 0;
  const canOperate = Boolean(onlineAllowed && sidecarVerified && canSend && state?.workerAvailable);
  const hasSpendable = Object.values(state?.spendableByAsset ?? {}).some((v) => Number(v) > 0);

  return (
    <div className="space-y-4">
      <TechnicalErrorBanner error={errorMsg} />
      <SectionCard title="Privacy Pools v2 (0xbow)" icon={<IntegrationLogo id="privacyPools" className="h-4 w-4 shrink-0" />} className="p-5 space-y-4"
        badge={<StatusPill tone={state?.perTxTorIsolated && transportMode === "tor" ? "green" : "amber"} icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{transportMode === "tor" ? "Private pool · Tor protected" : "Tor required for isolation"}</StatusPill>}
        subtitle={`${state?.chainName ?? network} · Private pool · Tor protected`}
        actions={<>
          <RefreshButton
            busy={panelOp.isBusy("sync")}
            disabled={!onlineAllowed || !sidecarVerified || panelOp.busy}
            label="Sync"
            busyLabel="Syncing…"
            onClick={() =>
              runOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 synced")
            }
          />
          <button
            type="button"
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
            disabled={!onlineAllowed || !sidecarVerified || panelOp.busy}
            onClick={() =>
              runOp(
                "prewarm",
                () => shieldedWalletIpc.privacyPoolsPrewarm(),
                "Privacy files verified and cached"
              )
            }
          >
            <Download aria-hidden="true" className="h-3.5 w-3.5" />
            <span>
              {panelOp.isBusy("prewarm")
                ? artifactProg
                  ? `Preparing ${artifactProg.done}/${artifactProg.total}…`
                  : "Preparing…"
                : state?.artifactsReady
                  ? "Verify Privacy Files"
                  : "Prepare Privacy Files"}
            </span>
          </button>
        </>}>
        {state && !state.workerAvailable && (
          <AlertBanner tone="warn" title="Privacy Pools helper not ready on this device" actions={syncing || loading || loadingPoolStats ? <span className="inline-flex items-center gap-1.5 text-[12px] text-sec"><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />{syncing ? "Waiting for sync…" : "Refreshing…"}</span> : <><OutsideLink href="https://github.com/regents-ai/cloak/releases" label="Download Cloak" /><RefreshButton busy={loading} onClick={() => void refreshAll()} /></>}>
            <p className="text-sec">
              {syncing
                ? "Waiting for wallet sync to finish before re-checking the Privacy Pools helper…"
                : state.workerHint ||
                  "Install the Privacy Pools runtime pack (or bubblewrap on Linux) to generate proofs locally."}
            </p>
            {(!state.workerHint ||
              state.workerHint.toLowerCase().includes("bubblewrap") ||
              state.workerHint.toLowerCase().includes("linux")) && (
              <div className="pt-1.5"><CopySnippet label="Linux bubblewrap install" value="sudo apt install bubblewrap" onCopied={onAnnounce} /></div>
            )}
          </AlertBanner>
        )}
        {prewarmVerifiedNotice && state?.artifactsReady && (
          <AlertBanner tone="ok" title="Privacy files verified & cached" actions={<button type="button" className="cloak-btn-secondary" onClick={() => setPrewarmVerifiedNotice(false)}>Dismiss</button>}>
            <p className="text-sec">All privacy files are verified locally and ready for private transactions.</p>
          </AlertBanner>
        )}
        {state && (!state.artifactsReady || panelOp.isBusy("prewarm")) && (
          <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-sec">
            <span>Verified privacy files source:</span>
            <OutsideLink href="https://github.com/0xbow-io/privacy-pools-v2-monorepo/tree/61fac03acd1fc306164ddc234f7fac4147d04493/packages/circuits" label="0xbow Privacy Pools Circuits" />
          </div>
        )}
        <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
          { label: "Synced block", value: state?.syncedBlock ? state.syncedBlock.toLocaleString() : "Not synced" },
          { label: "Pool deposits", value: (state?.aspLeafCount ?? 0).toLocaleString() },
          { label: "Privacy files", value: state?.artifactsReady ? "Ready" : `${cached} / ${cached + (state?.missingCircuits?.length ?? 0)}`, tone: state?.artifactsReady ? "ok" : "warn" },
          {
            label: "Safety check",
            value: state?.verifierCodehashVerified && state?.relayerProcessorVerified ? "Verified" : "Unverified",
            tone: state?.verifierCodehashVerified ? "ok" : "neutral",
          },
        ]} />
        <div className="space-y-2">
          <p className="text-[12.5px] font-semibold">Shielded balances</p>
          {!assetSyms.length ? <p className="text-[12.5px] text-sec">No Privacy Pools v2 notes on {state?.chainName ?? network} yet. Sync or deposit to begin.</p> : (
            <div className="grid gap-2.5 sm:grid-cols-2">{assetSyms.map((sym) => { const pending = state?.pendingByAsset?.[sym]; return <SubtlePanel key={sym} className="min-w-0 p-3 space-y-1"><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]">{sym} · Spendable</p><p className="text-[18px] font-semibold tabular-nums [overflow-wrap:anywhere]">{formatDecimalString(state?.spendableByAsset?.[sym] ?? "0")} {sym}</p>{pending && pending !== "0" && <div className="flex flex-wrap items-center gap-2 text-[11.5px]"><StatusPill tone="amber" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>Pending review</StatusPill><span className="tabular-nums text-sec [overflow-wrap:anywhere]">+{formatDecimalString(pending)} {sym}</span></div>}</SubtlePanel>; })}</div>
          )}
        </div>
        {canSend && (
          <div className="flex flex-wrap items-center gap-2 pt-1">
            {PRIMARY_OPS.map((k) => {
              const { btn, Icon, primary } = OP_META[k];
              const noNotes =
                k === "relayed_withdraw" || k === "private_transfer" ? !hasSpendable : false;
              return (
                <button
                  key={k}
                  type="button"
                  className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`}
                  disabled={!canOperate || noNotes}
                  title={noNotes ? "No ready private notes yet." : undefined}
                  onClick={() => openOp(k)}
                >
                  <Icon aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>{btn}</span>
                </button>
              );
            })}
          </div>
        )}
      </SectionCard>

      {notes.length > 0 && (
        <SectionCard title="Privacy Pools Notes" subtitle="Notes stay pending briefly until screening clears. Emergency Ragequit returns funds publicly to the original depositor address." className="p-5 space-y-3">
          <PaginatedList items={notes} className="divide-y divide-hairline" renderItem={(n) => (
            <li key={n.commitment} className="flex flex-wrap items-center justify-between gap-3 py-2.5 text-[12.5px]">
              <div className="space-y-0.5 min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-semibold tabular-nums [overflow-wrap:anywhere]">
                    {formatDecimalString(n.amountDecimal)} {n.assetSymbol}
                  </span>
                  <StatusPill
                    tone={n.spendable ? "green" : n.status === "in_flight" ? "neutral" : "amber"}
                  >
                    {n.spendable ? "Ready" : formatOpStatus(n.status)}
                  </StatusPill>
                </div>
                <div className="flex flex-wrap items-center gap-2 text-[11.5px] text-sec">
                  <span className="font-mono-cloak truncate" title={n.commitment}>Commitment {n.commitmentPrefix}{n.depositTxHash ? ` · tx ${shortShieldedAddress(n.depositTxHash)}` : ""}</span>
                  <CopyButton value={n.commitment} label="Copy ID" size="xs" ariaLabel="Copy commitment ID" onAnnounce={onAnnounce} announceMsg="Copied commitment ID" />
                  {n.depositTxHash && <CopyButton value={n.depositTxHash} label="Copy Tx" size="xs" ariaLabel="Copy deposit transaction hash" onAnnounce={onAnnounce} announceMsg="Copied transaction hash" />}
                </div>
              </div>
              {n.ragequitEligible && canOperate && (
                <button
                  type="button"
                  className="cloak-btn-secondary shrink-0 text-[11.5px]"
                  onClick={() =>
                    openOp("ragequit_public_exit", {
                      asset: n.assetSymbol,
                      amount: n.amountDecimal,
                      noteCommitment: n.commitment,
                    })
                  }
                >
                  Ragequit note
                </button>
              )}
            </li>
          )} />
        </SectionCard>
      )}

      {inFlight.length > 0 && (
        <SectionCard title="In-Flight Recovery" icon={<Wrench aria-hidden="true" className="h-4 w-4" />} className="p-5 space-y-2.5"
          actions={<button type="button" className="cloak-btn-secondary" disabled={!onlineAllowed || panelOp.busy} onClick={() => runOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(), "Reconciled in-flight Privacy Pools operations")}>{panelOp.isBusy("reconcile") ? "Reconciling…" : "Reconcile all"}</button>}>
          <PaginatedList items={inFlight} className="divide-y divide-hairline text-[12px]" renderItem={(row) => (
            <li key={row.opId} className="flex flex-wrap items-center justify-between gap-2 py-2">
              <div className="min-w-0 flex-1 flex flex-wrap items-center gap-1.5 [overflow-wrap:anywhere]">
                <span className="font-semibold">{formatOpKind(row.kind)}</span>
                <span className="text-muted">·</span>
                <code className="font-mono-cloak text-sec [overflow-wrap:anywhere]">{row.opId}</code>
                {row.txHash && <><span className="text-muted">·</span><code className="font-mono-cloak">{shortShieldedAddress(row.txHash)}</code><CopyButton value={row.txHash} label="Copy Tx" size="xs" ariaLabel="Copy transaction hash" onAnnounce={onAnnounce} announceMsg="Copied transaction hash" /></>}
              </div>
              <div className="flex shrink-0 items-center gap-2"><StatusPill tone="amber">{formatOpStatus(row.status)}</StatusPill><button type="button" className="cloak-btn-secondary text-[11px]" disabled={!onlineAllowed || panelOp.busy} onClick={() => runOp("reconcile", () => shieldedWalletIpc.privacyPoolsReconcile(row.opId), `Reconciled ${row.opId}`)}>Reconcile</button></div>
            </li>
          )} />
        </SectionCard>
      )}

      <PoolExplorerSection title="Privacy Pools v2 Pool Explorer" data={poolStats ?? state?.poolStats ?? null} loading={loading || loadingPoolStats} canSelectAmount={canOperate} onlineAllowed={onlineAllowed} onRefresh={() => void refreshAll()} onSyncNow={() => runOp("sync", () => shieldedWalletIpc.privacyPoolsSync(), "Privacy Pools v2 synced")} onSelectAmount={(amt, sym) => openOp("deposit", { asset: sym, amount: amt })} />

      {opModal && (() => {
        const { kind: exKind } = classifySettlementStatus(executed?.status);
        const doneTitle =
          exKind === "reverted"
            ? "Reverted on-chain — funds remain in pool"
            : exKind === "pending"
              ? `Submitted (${formatOpStatus(executed?.status)}) — awaiting confirmation`
              : `Confirmed (${formatOpStatus(executed?.status)})`;
        return (
        <ShieldedTxStepModal
          open
          title={OP_META[opModal.kind].title}
          subtitle={`${state?.chainName ?? network} · Tor protected`}
          busy={execAct.busy || prepareAct.busy}
          onClose={() => setOpModal(null)}
          step={executed ? "done" : plan ? "review" : "form"}
          done={{
            title: doneTitle,
            tone: exKind === "reverted" ? "err" : exKind === "pending" ? "warn" : "ok",
            body: (
              <p className="text-sec">
                Privacy route: {formatTorScope(executed?.torCircuitScope)}
              </p>
            ),
            hashes: executed ? [executed.txHash] : [],
            onCopyHash: (h) =>
              void shieldedWalletIpc
                .copySecret(h, true)
                .then(() => onAnnounce("Transaction hash copied")),
          }}
          review={{
            rows: plan ? [{ label: "Route", value: <span className="font-medium">{plan.routeLabel}</span> }, { label: "Amount", value: <span className="font-semibold">{formatDecimalString(plan.amountDecimal)} {plan.assetSymbol}</span> }, { label: "Recipient", value: plan.recipient ? shortShieldedAddress(plan.recipient) : "", mono: true, show: Boolean(plan.recipient) }, { label: "Fee", value: `${formatDecimalString(plan.feeDecimal)} ${plan.feeSymbol}` }, { label: "Privacy route", value: formatTorScope(plan.torCircuitScope) }, { label: "Expires", value: <span className={planExpired ? "text-err font-semibold" : "text-sec"}>{planExpired ? "Expired — go Back to re-quote" : `In ${formatCountdown(secondsLeft)}`}</span> }] : [],
            extra: plan && <><AlertBanner tone={plan.requiresRagequitAck ? "warn" : "info"}><p className="text-sec">{plan.privacyImpactSummary}</p></AlertBanner>{plan.requiresRagequitAck && <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={form.ragequitAck} onChange={(e) => setForm((f) => ({ ...f, ragequitAck: e.target.checked }))} /><span>I understand Ragequit is a <strong>public on-chain exit</strong> back to the original depositor address and permanently links this note publicly.</span></label>}</>,
            error: execAct.error,
            status: stepLabel ?? "Proving & broadcasting…",
            confirmLabel: plan ? OP_META[plan.kind].verb : "Confirm",
            busyLabel: "Executing…",
            disabled: planExpired || Boolean(plan?.requiresRagequitAck && !form.ragequitAck),
            busy: execAct.busy,
            onBack: () => { setPlan(null); setForm((f) => ({ ...f, ragequitAck: false })); execAct.clearError(); }, onConfirm: () => void execAct.run(),
          }}
          form={{
            error: prepareAct.error,
            submitLabel: "Review plan",
            busyLabel: "Preparing quote…",
            busy: prepareAct.busy,
            onSubmit: (e) => {
              e.preventDefault();
              if (!prepareAct.busy) void prepareAct.run();
            },
            slot: <>
              <FormRow label="Asset" htmlFor={`${id}-asset`}>
                <select
                  id={`${id}-asset`}
                  className="cloak-input w-full"
                  value={form.asset}
                  onChange={(e) =>
                    setForm((f) => ({ ...f, asset: e.target.value, riskAck: false }))
                  }
                >
                  {routeSymbols.map((s) => {
                    const m = routes.find((r) => routeSymbol(r) === s);
                    return (
                      <option key={s} value={s}>
                        {m ? routeLabel(m) : s}
                      </option>
                    );
                  })}
                </select>
              </FormRow>
              <FormRow label={`Amount (${form.asset})`} htmlFor={`${id}-amt`}>
                <input
                  id={`${id}-amt`}
                  type="text"
                  maxLength={32}
                  inputMode="decimal"
                  autoComplete="off"
                  value={form.amount}
                  onChange={(e) =>
                    setForm((f) => ({ ...f, amount: e.target.value, riskAck: false }))
                  }
                  placeholder="0.01"
                  className="cloak-input w-full font-mono-cloak tabular-nums"
                />
              </FormRow>
              {OP_META[opModal.kind].needsRcpt && (
                <FormRow
                  label="Recipient address"
                  htmlFor={`${id}-rcpt`}
                  actions={
                    <div className="flex items-center gap-2">
                      {form.recipient.trim().toLowerCase().endsWith(".eth") && (
                        <button
                          type="button"
                          disabled={panelOp.isBusy("ens") || !onlineAllowed}
                          className="text-[12px] font-medium underline underline-offset-2 cursor-pointer text-info disabled:opacity-50"
                          onClick={() => {
                            prepareAct.clearError();
                            void panelOp.run("ens", () => resolveEnsRecipient(form.recipient));
                          }}
                        >
                          {panelOp.isBusy("ens") ? "Resolving…" : "Resolve .eth"}
                        </button>
                      )}
                      {opModal.kind === "relayed_withdraw" && (
                        <FreshRecipientButton
                          busy={panelOp.isBusy("alloc")}
                          onAllocate={() =>
                            panelOp.run("alloc", async () => {
                              setEnsPreview(null);
                              const e =
                                await shieldedWalletIpc.allocateEphemeralRecipient(
                                  "ppv2_withdraw"
                                );
                              setForm((f) => ({ ...f, recipient: e.address, riskAck: false }));
                            })
                          }
                        />
                      )}
                    </div>
                  }
                >
                  <input
                    id={`${id}-rcpt`}
                    type="text"
                    maxLength={128}
                    autoComplete="off"
                    value={form.recipient}
                    onChange={(e) => {
                      setForm((f) => ({ ...f, recipient: e.target.value, riskAck: false }));
                      setEnsPreview(null);
                    }}
                    placeholder="0x… or name.eth"
                    className="cloak-input w-full font-mono-cloak text-[12.5px]"
                  />
                  {ensPreview &&
                    ensPreview.name.toLowerCase() === form.recipient.trim().toLowerCase() && (
                      <p className="mt-1 font-mono-cloak text-[11px] text-ok break-all">
                        {ensPreview.name} → {ensPreview.address}
                      </p>
                    )}
                </FormRow>
              )}
              {routes.some((r) => r.kind === "yieldShareWrapped" && routeSymbol(r) === form.asset) && <label className="flex items-center gap-2 text-[12.5px] cursor-pointer"><input type="checkbox" checked={form.preferYield} onChange={(e) => setForm((f) => ({ ...f, preferYield: e.target.checked }))} /><span>Prefer yield-wrapped pool route when available</span></label>}
              <PrivacyHintsList hints={ppHints} title="Privacy Guardrails" symbol={form.asset} onSelectAmount={opModal.kind === "ragequit_public_exit" ? undefined : (a) => setForm((f) => ({ ...f, amount: a, riskAck: false }))} />
              <PrivacyExitRiskAck needed={opModal.kind === "relayed_withdraw" && ppNeedsRiskAck} checked={form.riskAck} onChange={(riskAck) => setForm((f) => ({ ...f, riskAck }))} />
            </>,
          }}
        />
        );
      })()}
    </div>
  );
}
