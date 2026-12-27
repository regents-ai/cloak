import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { ArrowLeftRight, Info, Loader2, Lock, Sparkles } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, MetricStrip, PresetChips, PrivacyHintsList, RefreshButton, SectionCard, ShieldedQuoteReviewCard, SubtlePanel, TechDetailsDisclosure, TechnicalErrorBanner, useQuoteCountdown } from "./primitives";
import { AmountPresetRow } from "./WalletPrimitives";
import { useAsyncAction, useGuardedAsync } from "../lib/hooks";
import type {
  PrivateAiFundExecuteResponseDto, PrivateAiFundingTarget, PrivateAiFundQuoteResponseDto,
  PrivateSwapExecuteResponseDto, PrivateSwapQuoteResponseDto, ShieldedBridgeRail, ShieldedChainId,
  SupportedChainInfoDto, TransportMode,
} from "../types/shieldedWallet";
import { chainDisplayName, evaluatePhase3SwapHints, formatBpsPercent, isQuoteExpired, railBadgeLabel, shortShieldedAddress } from "../lib/shieldedWallet";
import { formatCountdown, formatDecimalString } from "../lib/format";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

interface SharedQuoteProps {
  chains: SupportedChainInfoDto[]; activeChainId: ShieldedChainId; transportMode: TransportMode;
  onlineAllowed: boolean; sidecarVerified: boolean; canSend: boolean; onCompleted?: () => void; onAnnounce: (msg: string) => void;
}
type QuoteEnv<Q> = { status: string; reason?: string | null; quote?: Q | null; verification?: { approved: boolean; oracleDeviationBps?: number | null; reasons: Array<{ code: string; message: string }> } | null };

const SelectRow = ({ id, label, value, disabled, onChange, options }: { id: string; label: string; value: string | number; disabled: boolean; onChange: (v: string) => void; options: Array<{ value: string | number; label: string }> }) => (
  <FormRow label={label} htmlFor={id}><select id={id} className="cloak-input w-full" disabled={disabled} value={value} onChange={(e) => onChange(e.target.value)}>{options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}</select></FormRow>
);

function useQuoteFlow<Q extends { expiresAtUnix: number }, R>(
  chains: SupportedChainInfoDto[], activeChainId: ShieldedChainId, canSend: boolean,
  fetchQuote: (src: ShieldedChainId) => Promise<QuoteEnv<Q>>, execQuote: (q: Q) => Promise<R>,
  announceQuote: (ok: boolean, q: Q | null) => string, announceExec: (r: R) => string, onCompleted?: () => void, onAnnounce?: (msg: string) => void,
) {
  const sourceChains = useMemo(() => chains.filter((c) => c.hasNativeRailgunPool && c.enabled), [chains]);
  const [sourceChainId, setSourceChainId] = useState<ShieldedChainId>(() => sourceChains.some((c) => c.chainId === activeChainId) ? activeChainId : (sourceChains[0]?.chainId ?? 1));
  const [quoteResp, setQuoteResp] = useState<QuoteEnv<Q> | null>(null), [receipt, setReceipt] = useState<R | null>(null), [confirmed, setConfirmed] = useState(false), [invalidated, setInvalidated] = useState(false);
  const prevActiveRef = useRef(activeChainId), quote = quoteResp?.quote ?? null, verification = quoteResp?.verification ?? null;
  const { nowUnix, secondsLeft } = useQuoteCountdown(quote?.expiresAtUnix), expired = quote ? isQuoteExpired(quote.expiresAtUnix, nowUnix) : false;

  const rawQuoteAct = useGuardedAsync(async (isCurrent) => {
    setReceipt(null); setConfirmed(false); setQuoteResp(null);
    const resp = await fetchQuote(sourceChainId);
    if (!isCurrent()) return;
    setQuoteResp(resp);
    if (resp.verification) onAnnounce?.(announceQuote(resp.verification.approved, resp.quote ?? null));
  });
  const quoteAct = { busy: rawQuoteAct.busy && !invalidated, error: rawQuoteAct.error, clearError: rawQuoteAct.clearError, run: () => { setInvalidated(false); return rawQuoteAct.run(); } };
  const execAct = useAsyncAction(async () => {
    if (!quote || !verification?.approved || expired || !confirmed) return;
    const res = await execQuote(quote); setQuoteResp(null); setReceipt(res); setConfirmed(false); onCompleted?.(); onAnnounce?.(announceExec(res));
  });
  const invalidate = () => { rawQuoteAct.invalidate(); rawQuoteAct.clearError(); setInvalidated(true); setQuoteResp(null); setReceipt(null); setConfirmed(false); execAct.clearError(); };
  useEffect(() => {
    if (prevActiveRef.current === activeChainId) return;
    prevActiveRef.current = activeChainId;
    if (sourceChains.some((c) => c.chainId === activeChainId)) { setSourceChainId(activeChainId); invalidate(); }
  }, [activeChainId, sourceChains]);
  return { sourceChains, sourceChainId, setSourceChainId, quoteResp, quote, verification, receipt, confirmed, setConfirmed, nowUnix, secondsLeft, expired, quoteAct, execAct, invalidate, error: execAct.error ?? quoteAct.error, canCheck: Boolean(verification?.approved && !expired && canSend) };
}

function QuoteResults<Q extends { expiresAtUnix: number }, R>({ flow, onlineAllowed, sidecarVerified, previewOnly = false, unavailableFallback, review, receipt }: {
  flow: ReturnType<typeof useQuoteFlow<Q, R>>; onlineAllowed: boolean; sidecarVerified: boolean; previewOnly?: boolean; unavailableFallback: string;
  review: (q: Q, v: NonNullable<QuoteEnv<Q>["verification"]>) => { ariaLabel: string; titles: { expired: string; approved: string; blocked: string }; approvedDetail: ReactNode; confirmLabel: ReactNode; busyLabel: string; actionLabel: string; body: ReactNode };
  receipt: (r: R) => { title: string; detail: string; status: string };
}) {
  const rev = flow.quote && flow.verification ? review(flow.quote, flow.verification) : null, rec = flow.receipt ? receipt(flow.receipt) : null;
  const recTone = rec ? (rec.status === "confirmed" ? "ok" : rec.status === "failed" ? "err" : "warn") : "warn";
  return <>
    <TechnicalErrorBanner error={flow.error} />
    {flow.quoteResp?.status === "unavailable" && <section role="status" className="cloak-card p-4 flex items-start gap-2.5 text-[12.5px] text-sec"><Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" /><p>{flow.quoteResp.reason ?? unavailableFallback}</p></section>}
    {rev && flow.verification && (
      <ShieldedQuoteReviewCard ariaLabel={rev.ariaLabel} approved={flow.verification.approved} expired={flow.expired} secondsLeft={flow.secondsLeft} titles={rev.titles} approvedDetail={rev.approvedDetail} reasons={flow.verification.reasons} confirmLabel={rev.confirmLabel} confirmed={previewOnly ? false : flow.confirmed} onConfirmedChange={flow.setConfirmed} canCheck={!previewOnly && flow.canCheck} canConfirm={Boolean(!previewOnly && flow.canCheck && flow.confirmed && onlineAllowed && sidecarVerified && !flow.execAct.busy)} executing={flow.execAct.busy} busyLabel={rev.busyLabel} actionLabel={previewOnly ? "Preview Only (Mainnet Gated)" : rev.actionLabel} onExecute={() => { if (!previewOnly) void flow.execAct.run(); }}>{rev.body}</ShieldedQuoteReviewCard>
    )}
    {rec && <AlertBanner tone={recTone} role="status" title={rec.title}><p className="font-mono-cloak text-[11.5px] text-sec">{rec.detail}</p></AlertBanner>}
  </>;
}

const SLIPPAGE_PRESETS = [30, 50, 100, 200] as const;
const RAIL_OPTIONS = [{ value: "auto", label: "Auto (CoW / Across)" }, { value: "cow", label: "CoW Protocol" }, { value: "across", label: "Across Protocol" }, { value: "cctp", label: "Circle CCTP" }];

export function ShieldedPrivateSwapPanel({ chains, activeChainId, transportMode, onlineAllowed, sidecarVerified, canSend, onCompleted, onAnnounce }: SharedQuoteProps) {
  const destChains = useMemo(() => chains.filter((c) => c.enabled), [chains]);
  const [f, setF] = useState({ destChainId: 8453 as ShieldedChainId, sellToken: "USDC", buyToken: "ETH", sellAmount: "100", maxSlippageBps: 50, preferredRail: "auto" as ShieldedBridgeRail | "auto", recipient: "" });
  const id = useId();
  const flow = useQuoteFlow<NonNullable<PrivateSwapQuoteResponseDto["quote"]>, PrivateSwapExecuteResponseDto>(
    chains, activeChainId, canSend,
    (src) => shieldedWalletIpc.privateSwapQuote({ sourceChainId: src, destinationChainId: f.destChainId, sellTokenSymbol: f.sellToken, sellTokenAddress: null, buyTokenSymbol: f.buyToken, buyTokenAddress: null, sellAmountDecimal: f.sellAmount.trim(), maxSlippageBps: f.maxSlippageBps, preferredRail: f.preferredRail === "auto" ? null : f.preferredRail, recipientAddress: f.recipient.trim() || null }),
    (q) => shieldedWalletIpc.privateSwapExecute({ quoteId: q.quoteId, exactQuoteSha256: q.exactQuoteSha256, isolatedTorCircuitId: q.isolatedTorCircuitId }),
    (ok) => ok ? "Verified private swap quote ready for review" : "Swap quote blocked by local verifier", (r) => `Private swap submitted (${r.status})`, onCompleted, onAnnounce,
  );
  const patch = (p: Partial<typeof f>) => { setF((c) => ({ ...c, ...p })); flow.invalidate(); };
  const srcTokens = chains.find((c) => c.chainId === flow.sourceChainId)?.supportedTokens ?? ["USDC", "ETH", "WETH"];
  const dstTokens = chains.find((c) => c.chainId === f.destChainId)?.supportedTokens ?? ["ETH", "USDC", "USDC.e"];
  const swapHints = useMemo(() => (flow.quote ? evaluatePhase3SwapHints({ sellAmountDecimal: flow.quote.sellAmountDecimal, sellSymbol: flow.quote.sellTokenSymbol, sourceChainId: flow.quote.sourceChainId, destinationChainId: flow.quote.destinationChainId, transportMode, hasIsolatedTorCircuit: transportMode === "tor" && Boolean(flow.quote.isolatedTorCircuitId), priceImpactBps: flow.quote.priceImpactBps }) : []), [flow.quote, transportMode]);

  const isSameChain = flow.sourceChainId === f.destChainId;
  const isSameTokenSameChain = isSameChain && f.sellToken === f.buyToken;
  const availRailOptions = useMemo(() => RAIL_OPTIONS.filter((o) => (isSameChain ? o.value !== "across" : o.value !== "cow")), [isSameChain]);
  useEffect(() => {
    if ((isSameChain && f.preferredRail === "across") || (!isSameChain && f.preferredRail === "cow")) {
      setF((c) => ({ ...c, preferredRail: "auto" }));
    }
  }, [isSameChain, f.preferredRail]);
  const isTestnet = activeChainId === 31337 || activeChainId === 11155111;
  return (
    <div className="space-y-4">
      {!isTestnet && <AlertBanner tone="info" title="Preview only on mainnet"><p className="text-sec">Preview only on mainnet until gasless relaying launches, so your public wallet is never exposed. For live private exits today, use Privacy Pools v2 Withdraw.</p></AlertBanner>}
      <SectionCard title="Verified Private Swaps" className="p-5 space-y-4" actions={<StatusPill tone="neutral" icon={<ArrowLeftRight aria-hidden="true" className="h-3 w-3" />}>CoW · Across · CCTP</StatusPill>}
        subtitle="Swap or bridge from your private pool via CoW Protocol, Across, or Circle CCTP. Every quote is independently checked against price feeds, slippage limits, and Tor isolation before signing.">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!flow.quoteAct.busy && !flow.execAct.busy) void flow.quoteAct.run();
          }}
          className="space-y-3.5"
        >
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <SelectRow id={`${id}-src`} label="Source shielded pool" value={flow.sourceChainId} disabled={flow.execAct.busy} onChange={(v) => { flow.setSourceChainId(Number(v) as ShieldedChainId); flow.invalidate(); }} options={flow.sourceChains.map((c) => ({ value: c.chainId, label: `${c.name} (Native RAILGUN)` }))} />
            <SelectRow
              id={`${id}-dst`}
              label="Destination chain"
              value={f.destChainId}
              disabled={flow.execAct.busy}
              onChange={(v) => patch({ destChainId: Number(v) as ShieldedChainId })}
              options={destChains.map((c) => ({
                value: c.chainId,
                label: `${c.name} (${c.availableRails.map(railBadgeLabel).join(", ")})`,
              }))}
            />
            <SelectRow id={`${id}-sell`} label="Sell asset" value={f.sellToken} disabled={flow.execAct.busy} onChange={(v) => patch({ sellToken: v })} options={srcTokens.map((s) => ({ value: s, label: s }))} />
            <SelectRow id={`${id}-buy`} label="Receive asset" value={f.buyToken} disabled={flow.execAct.busy} onChange={(v) => patch({ buyToken: v })} options={dstTokens.map((s) => ({ value: s, label: s }))} />
            <FormRow label={`Amount to swap (${f.sellToken})`} htmlFor={`${id}-amt`}><input id={`${id}-amt`} type="text" inputMode="decimal" autoComplete="off" spellCheck={false} disabled={flow.execAct.busy} value={f.sellAmount} onChange={(e) => patch({ sellAmount: e.target.value })} placeholder="100" className="cloak-input w-full font-mono-cloak tabular-nums" /></FormRow>
            <SelectRow id={`${id}-rail`} label="Preferred settlement rail" value={f.preferredRail} disabled={flow.execAct.busy} onChange={(v) => patch({ preferredRail: v as ShieldedBridgeRail | "auto" })} options={availRailOptions} />
          </div>
          {isSameTokenSameChain && <p className="text-[12px] text-warn">Choose a different receive token or destination chain (selling and receiving the same token on the same chain is blocked).</p>}
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <fieldset className="flex flex-wrap items-center gap-1.5" disabled={flow.execAct.busy}><legend className="sr-only">Maximum slippage tolerance</legend><span className="text-[12px] font-medium mr-1 text-sec">Max slippage:</span><PresetChips options={SLIPPAGE_PRESETS} selected={f.maxSlippageBps} format={formatBpsPercent} onSelect={(maxSlippageBps) => patch({ maxSlippageBps })} /><span className="text-[11px] text-muted">(hard cap 3.00%)</span></fieldset>
            <div className="flex-1 min-w-[200px] max-w-[320px]"><label htmlFor={`${id}-rcpt`} className="sr-only">Optional destination address</label><input id={`${id}-rcpt`} type="text" autoComplete="off" spellCheck={false} disabled={flow.execAct.busy} value={f.recipient} onChange={(e) => patch({ recipient: e.target.value })} placeholder="Optional destination address (defaults to private pool)" className="cloak-input w-full font-mono-cloak text-[12px]" /></div>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <p className="text-[11.5px] text-muted">Quoting never signs or broadcasts a transaction.</p>
            <RefreshButton busy={flow.quoteAct.busy} disabled={!onlineAllowed || !sidecarVerified || flow.execAct.busy || isSameTokenSameChain || !f.sellAmount.trim()} label="Review verified quote" busyLabel="Checking quote…" className="cloak-btn-primary" onClick={() => void flow.quoteAct.run()} />
          </div>
        </form>
      </SectionCard>
      <QuoteResults flow={flow} onlineAllowed={onlineAllowed} sidecarVerified={sidecarVerified} previewOnly={!isTestnet} unavailableFallback="Private swap quoting is unavailable in this version of Cloak."
        receipt={(r) => ({ title: `Private swap submitted (${r.status})`, detail: `Tx: ${shortShieldedAddress(r.txHash)}`, status: r.status })}
        review={(q, v) => ({
          ariaLabel: "Verified swap quote review",
          titles: {
            expired: "Quote expired — request a fresh quote",
            approved: "Independently verified on this PC",
            blocked: "Quote blocked by safety checks",
          },
          approvedDetail:
            v.oracleDeviationBps != null
              ? `Price spread ${formatBpsPercent(v.oracleDeviationBps)} · Verified locally`
              : "Verified locally on this PC",
          confirmLabel: `I verified selling ${formatDecimalString(q.sellAmountDecimal)} ${q.sellTokenSymbol} for at least ${formatDecimalString(q.minBuyAmountDecimal)} ${q.buyTokenSymbol}`, busyLabel: "Submitting…", actionLabel: "Confirm private swap",
          body: <><MetricStrip cols="grid-cols-1 sm:grid-cols-2" items={[{ label: "Sell amount", value: `${formatDecimalString(q.sellAmountDecimal)} ${q.sellTokenSymbol}`, mono: true }, { label: "Route", value: `${railBadgeLabel(q.rail)} · ${chainDisplayName(q.sourceChainId)} → ${chainDisplayName(q.destinationChainId)}` }, { label: "Privacy route", value: transportMode === "tor" && q.isolatedTorCircuitId ? "Isolated Tor circuit" : "Tor off (direct)" }, { label: "Expected output", value: `${formatDecimalString(q.expectedBuyAmountDecimal)} ${q.buyTokenSymbol}`, mono: true }, { label: "Minimum received", value: `${formatDecimalString(q.minBuyAmountDecimal)} ${q.buyTokenSymbol}`, mono: true }, { label: "Estimated fee", value: `${formatDecimalString(q.feeDecimal)} ${q.sellTokenSymbol}`, mono: true }, { label: "Slippage / price impact", value: `${formatBpsPercent(q.slippageBps)} max · ${formatBpsPercent(q.priceImpactBps)} impact`, mono: true }, { label: `Reference rate (${q.chainlinkOracle.pairLabel})`, value: q.chainlinkOracle.referenceRateDecimal, mono: true }, { label: "Rate age", value: `${formatCountdown(Math.max(0, flow.nowUnix - q.chainlinkOracle.updatedAtUnix))} old` }]} /><TechDetailsDisclosure rows={[["Quote SHA-256", q.exactQuoteSha256], ["Chainlink feed", q.chainlinkOracle.feedAddress], ["Tor circuit ID", q.isolatedTorCircuitId || "None (direct)"]]} /><PrivacyHintsList hints={swapHints} title="Privacy hints" /></>,
        })} />
    </div>
  );
}

const AI_TARGETS: Array<{ id: PrivateAiFundingTarget; title: string; badge: string; subtitle: string; token: string }> = [
  { id: "zkapiEth", title: "zkAPI (Anon Inference)", badge: "Ethereum ETH", token: "ETH", subtitle: "One-time ETH deposit address for anonymous AI over Tor." },
  { id: "veniceBaseUsdc", title: "Venice (Base USDC)", badge: "Base USDC", token: "USDC", subtitle: "One-time Base USDC address for Venice prepaid credit without linking your public wallet (separate from Venice account DIEM credits)." },
  { id: "boundlessTempoUsdce", title: "Boundless (Tempo USDC.e)", badge: "Tempo USDC.e", token: "USDC", subtitle: "One-time Tempo USDC.e address for pay-per-prompt funding without linking your public wallet." },
];
const presetsFor = (sym: string) => (["ETH", "WETH"].includes(sym.trim().toUpperCase()) ? ["0.005", "0.01", "0.05"] : ["5", "15", "50"]);

export function ShieldedFundAiPanel({ chains, activeChainId, transportMode, onlineAllowed, sidecarVerified, canSend, onCopyAddress, onCompleted, onAnnounce }: SharedQuoteProps & { onCopyAddress: (addr: string, label: string) => void }) {
  const [f, setF] = useState({ target: "veniceBaseUsdc" as PrivateAiFundingTarget, token: "USDC", amount: "25", dest: "" });
  const id = useId(), targetTitle = (t: PrivateAiFundingTarget) => AI_TARGETS.find((x) => x.id === t)?.title ?? t, activeTarget = AI_TARGETS.find((t) => t.id === f.target) ?? AI_TARGETS[0];
  const flow = useQuoteFlow<NonNullable<PrivateAiFundQuoteResponseDto["quote"]>, PrivateAiFundExecuteResponseDto>(
    chains, activeChainId, canSend,
    (src) => shieldedWalletIpc.fundAiQuote({ target: f.target, sourceChainId: src, sourceTokenSymbol: f.token, sourceTokenAddress: null, sourceAmountDecimal: f.amount.trim(), maxSlippageBps: 50, requireIsolatedTorCircuit: true, destinationDepositAddress: f.dest.trim() || null }),
    (q) => shieldedWalletIpc.fundAiExecute({ quoteId: q.quoteId, exactQuoteSha256: q.exactQuoteSha256, freshEphemeralAddress: q.freshEphemeralAddress, isolatedTorCircuitId: q.isolatedTorCircuitId }),
    (ok, q) => ok ? `One-time address prepared for ${q ? targetTitle(q.target) : activeTarget.title}` : "AI funding quote blocked by local safety checks", (r) => `Private AI funding submitted (${r.status})`, onCompleted, onAnnounce,
  );
  const patch = (p: Partial<typeof f>) => { setF((c) => ({ ...c, ...p })); flow.invalidate(); };
  const isTestnet = activeChainId === 31337 || activeChainId === 11155111;
  return (
    <div className="space-y-4">
      {!isTestnet && <AlertBanner tone="info" title="Preview only on mainnet"><p className="text-sec">Preview only on mainnet until gasless relaying launches, so your public wallet is never exposed. For live private funding today on Base or Ethereum, use Privacy Pools v2 Withdraw with &ldquo;Fresh address&rdquo;.</p></AlertBanner>}
      <SectionCard title="1-Click Fund Private AI From Shielded Pool" className="p-5 space-y-4" actions={<StatusPill tone={transportMode === "tor" ? "green" : "amber"} icon={<Lock aria-hidden="true" className="h-3 w-3" />}>{transportMode === "tor" ? "Isolated Tor circuit" : "Tor required for isolation"}</StatusPill>}
        subtitle="Top up zkAPI, Venice, or Boundless directly from your private balance using a one-time address over an isolated Tor circuit.">
        <div role="radiogroup" aria-label="Private AI funding destination" className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
          {AI_TARGETS.map((item) => (
            <button key={item.id} type="button" role="radio" aria-checked={f.target === item.id} disabled={flow.execAct.busy} onClick={() => { const p = presetsFor(item.token); patch({ target: item.id, token: item.token, amount: p[1] ?? p[0], dest: "" }); }}
              className={`rounded-[9px] p-3 text-left space-y-1.5 cursor-pointer transition-colors duration-150 ${f.target === item.id ? "bg-active border-[1.5px] border-strong" : "bg-subtle border border-hairline"}`}>
              <span className="block text-[13px] font-semibold">{item.title}</span><span className="inline-block rounded-full bg-card border border-hairline px-2 py-0.5 text-[10.5px] font-semibold text-sec">{item.badge}</span><p className="text-[11.5px] leading-snug text-sec">{item.subtitle}</p>
            </button>
          ))}
        </div>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!flow.quoteAct.busy && !flow.execAct.busy) void flow.quoteAct.run();
          }}
          className="space-y-3"
        >
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <SelectRow id={`${id}-src`} label="Source shielded pool" value={flow.sourceChainId} disabled={flow.execAct.busy} onChange={(v) => { flow.setSourceChainId(Number(v) as ShieldedChainId); flow.invalidate(); }} options={flow.sourceChains.map((c) => ({ value: c.chainId, label: c.name }))} />
            <SelectRow id={`${id}-tok`} label="Source asset" value={f.token} disabled={flow.execAct.busy} onChange={(token) => { const p = presetsFor(token); patch({ token, amount: p[1] ?? p[0] }); }} options={["USDC", "ETH", "WETH"].map((s) => ({ value: s, label: s }))} />
          </div>
          <AmountPresetRow id={`${id}-amt`} label={`Amount (${f.token})`} value={f.amount} disabled={flow.execAct.busy} onChange={(amount) => patch({ amount })} presets={presetsFor(f.token)} formatPreset={(p) => `${p} ${f.token}`} />
          <FormRow label="Optional destination address" htmlFor={`${id}-dest`}><input id={`${id}-dest`} type="text" autoComplete="off" spellCheck={false} disabled={flow.execAct.busy} value={f.dest} onChange={(e) => patch({ dest: e.target.value })} placeholder="0x… (leave empty for one-time address only)" className="cloak-input w-full font-mono-cloak text-[12px]" /></FormRow>
          <div className="flex justify-end">
            <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!onlineAllowed || !sidecarVerified || flow.quoteAct.busy || flow.execAct.busy || !f.amount.trim()}>{flow.quoteAct.busy ? <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : <Sparkles aria-hidden="true" className="h-3.5 w-3.5" />}<span>{flow.quoteAct.busy ? "Preparing quote…" : `Quote ${activeTarget.title}`}</span></button>
          </div>
        </form>
      </SectionCard>
      <QuoteResults flow={flow} onlineAllowed={onlineAllowed} sidecarVerified={sidecarVerified} previewOnly={!isTestnet} unavailableFallback="1-click Private AI funding is unavailable in this version of Cloak."
        receipt={(r) => ({ title: `Private AI funding submitted (${r.status})`, detail: `One-time address: ${shortShieldedAddress(r.freshEphemeralAddress)} · Tx: ${shortShieldedAddress(r.txHash)}`, status: r.status })}
        review={(q) => ({
          ariaLabel: "1-click Private AI funding review",
          titles: {
            expired: "Funding quote expired — request a fresh quote",
            approved: "One-time address & quote verified on this PC",
            blocked: "Quote blocked by safety checks",
          },
          approvedDetail: transportMode === "tor" && q.isolatedTorCircuitId ? "Isolated Tor circuit · Verified locally" : "Tor off (not isolated)",
          confirmLabel: `Fund ${targetTitle(q.target)} with ${formatDecimalString(q.sourceAmountDecimal)} ${q.sourceTokenSymbol} from ${chainDisplayName(q.sourceChainId)} private pool to ${shortShieldedAddress(q.freshEphemeralAddress)}`, busyLabel: "Funding…", actionLabel: "Confirm 1-click AI funding",
          body: <>
            <SubtlePanel className="rounded-[9px] p-3.5 space-y-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2"><div className="flex items-center gap-2"><span className="text-[12px] font-semibold">One-time address (#{q.addressIndex})</span><span className="text-[11px] font-medium text-ok">Never reused · Separate from public wallet</span></div><CopyButton value={q.freshEphemeralAddress} label="Copy" size="xs" onCopy={() => onCopyAddress(q.freshEphemeralAddress, "One-time address")} /></div>
              <code className="block font-mono-cloak text-[12px] break-all select-text">{q.freshEphemeralAddress}</code><p className="text-[11.5px] text-sec">{q.routeSummary}</p>
            </SubtlePanel>
            <MetricStrip cols="grid-cols-1 sm:grid-cols-5" items={[{ label: "Spend", value: `${formatDecimalString(q.sourceAmountDecimal)} ${q.sourceTokenSymbol}`, mono: true }, { label: "Est. AI credits", value: `$${formatDecimalString(q.estimatedAiCreditsUsd)} USD`, mono: true }, { label: "Minimum received", value: `${formatDecimalString(q.minReceivedDecimal)} ${q.destinationTokenSymbol}`, mono: true }, { label: "Estimated fee", value: `${formatDecimalString(q.feeDecimal)} ${q.sourceTokenSymbol}`, mono: true }, { label: `Rate (${q.chainlinkOracle.pairLabel})`, value: q.chainlinkReferenceRateDecimal, mono: true }]} />
            <TechDetailsDisclosure rows={[["Quote SHA-256", q.exactQuoteSha256], ["Chainlink feed", q.chainlinkOracle.feedAddress], ["Tor circuit ID", q.isolatedTorCircuitId || "None (direct)"]]} />
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              {[{ title: "What this hides", cls: "cloak-tone-ok", textCls: "text-ok", items: q.privacyGuarantees }, { title: "Remaining risks", cls: "cloak-tone-warn", textCls: "text-warn", items: q.residualRisks }].map((b) => <div key={b.title} className={`rounded-[8px] p-3 space-y-1.5 ${b.cls}`}><p className={`text-[12px] font-semibold ${b.textCls}`}>{b.title}</p><ul className="list-disc pl-4 space-y-1 text-[11.5px] text-sec">{b.items.map((l, i) => <li key={i}>{l}</li>)}</ul></div>)}
            </div>
          </>,
        })} />
    </div>
  );
}
