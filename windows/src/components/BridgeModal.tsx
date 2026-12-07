import { useEffect, useState } from "react";
import { ArrowLeftRight, Clock, Eye, RefreshCw, ShieldCheck, Sparkles } from "lucide-react";
import {
  BRIDGE_ASSET_META, formatRelativeTime, type BridgeAsset, type BridgeQuoteDto,
  type BridgeTransferRecordDto, type ChainBalanceSummaryDto, type SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { useAsyncAction } from "../lib/hooks";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, CopyableField, FormRow, KeyValueRow, MetricStrip, PresetChips, SubtlePanel, TechnicalErrorBanner } from "./primitives";

const ALL_BRIDGE_ASSETS: BridgeAsset[] = ["arcUSDC", "baseUSDC", "tempoUSDCe", "ethereumETH"];
const CHAIN_FOR_ASSET: Record<BridgeAsset, string> = { arcUSDC: "arc", baseUSDC: "base", tempoUSDCe: "tempo", ethereumETH: "ethereum" };

export function BridgeModal({
  open, securityProfile, balances, onClose, onBalancesChanged, onAnnounce,
}: {
  open: boolean; securityProfile: SecurityProfile; balances: ChainBalanceSummaryDto | null;
  onClose: () => void; onBalancesChanged: () => Promise<void>; onAnnounce: (msg: string) => void;
}) {
  const [origin, setOrigin] = useState<BridgeAsset>("arcUSDC");
  const [destination, setDestination] = useState<BridgeAsset>("baseUSDC");
  const [amountText, setAmountText] = useState("5");
  const [useCustomRecipient, setUseCustomRecipient] = useState(false);
  const [customRecipient, setCustomRecipient] = useState("");
  const [quote, setQuote] = useState<BridgeQuoteDto | null>(null);
  const [checkingId, setCheckingId] = useState<string | null>(null);
  const [records, setRecords] = useState<BridgeTransferRecordDto[]>([]);
  const [showAllRecords, setShowAllRecords] = useState(false);
  const [success, setSuccess] = useState<string | null>(null);

  const quoteAct = useAsyncAction(async () => {
    setSuccess(null); setQuote(null);
    setQuote(await cloakIpc.quoteChainBridge({
      origin, destination, amountText: amountText.trim(),
      customRecipient: useCustomRecipient ? customRecipient.trim() : null,
    }));
  });

  const execAct = useAsyncAction(async () => {
    if (!quote) return;
    setSuccess(null);
    const rec = await cloakIpc.executeChainBridge({
      requestId: quote.requestId, origin: quote.origin, destination: quote.destination,
      amountText: amountText.trim(), customRecipient: useCustomRecipient ? customRecipient.trim() : null,
    });
    setQuote(null); setSuccess(rec.summary);
    setRecords((prev) => [rec, ...prev.filter((r) => r.requestId !== rec.requestId)]);
    await onBalancesChanged();
    onAnnounce(rec.summary);
  });

  const refreshAct = useAsyncAction(async (requestId: string) => {
    setCheckingId(requestId);
    try {
      const updated = await cloakIpc.refreshBridgeTransferStatus(requestId);
      setRecords((prev) => prev.map((r) => (r.requestId === requestId ? updated : r)));
      if (updated.status === "completed") await onBalancesChanged();
      onAnnounce(`Transfer ${updated.status}: ${updated.summary}`);
    } finally { setCheckingId(null); }
  });

  const clearFeedback = () => { setQuote(null); setSuccess(null); quoteAct.clearError(); execAct.clearError(); refreshAct.clearError(); };
  useEffect(() => {
    if (!open) return;
    clearFeedback();
    void cloakIpc.listBridgeTransfers().then(setRecords).catch(() => setRecords([]));
  }, [open]);

  const originMeta = BRIDGE_ASSET_META[origin];
  const destMeta = BRIDGE_ASSET_META[destination];
  const originChainRow = balances?.chains.find((c) => c.id === CHAIN_FOR_ASSET[origin]);
  const destChainRow = balances?.chains.find((c) => c.id === CHAIN_FOR_ASSET[destination]);
  const error = execAct.error ?? quoteAct.error ?? refreshAct.error;

  const setPair = (nextOrigin: BridgeAsset, nextDest: BridgeAsset) => {
    setOrigin(nextOrigin); setDestination(nextDest);
    setAmountText(BRIDGE_ASSET_META[nextOrigin].presets[0]); clearFeedback();
  };

  return (
    <Modal open={open} title="Bridge"
      subtitle="Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and zkAPI ETH."
      onClose={onClose} maxWidth="max-w-[620px]">
      {securityProfile !== "privateCloud" ? (
        <AlertBanner tone="warn" role="status">
          <p>Bridging needs <strong>Allowed connections</strong> set to <strong>Cloud allowed</strong> in General.</p>
        </AlertBanner>
      ) : (
        <div className="space-y-4">
          <form onSubmit={(e) => { e.preventDefault(); void quoteAct.run(); }} className="space-y-3.5">
            <div className="grid grid-cols-1 sm:grid-cols-[1fr_auto_1fr] items-end gap-2">
              <FormRow label="From" htmlFor="bridge-origin" className="min-w-0">
                <select id="bridge-origin" value={origin} className="cloak-input w-full"
                  onChange={(e) => { const n = e.target.value as BridgeAsset; setPair(n, n === destination ? (ALL_BRIDGE_ASSETS.find((a) => a !== n) ?? "baseUSDC") : destination); }}>
                  {ALL_BRIDGE_ASSETS.map((a) => <option key={a} value={a}>{BRIDGE_ASSET_META[a].displayName}</option>)}
                </select>
              </FormRow>
              <button type="button" onClick={() => setPair(destination, origin)} aria-label="Swap source and destination chains" title="Swap chains"
                className="cloak-btn-secondary inline-flex h-[34px] w-[34px] items-center justify-center p-0">
                <ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />
              </button>
              <FormRow label="To" htmlFor="bridge-destination" className="min-w-0">
                <select id="bridge-destination" value={destination} className="cloak-input w-full"
                  onChange={(e) => { setDestination(e.target.value as BridgeAsset); clearFeedback(); }}>
                  {ALL_BRIDGE_ASSETS.filter((a) => a !== origin).map((a) => <option key={a} value={a}>{BRIDGE_ASSET_META[a].displayName}</option>)}
                </select>
              </FormRow>
            </div>

            {(origin === "arcUSDC" || destination === "arcUSDC") && (
              <AlertBanner tone="warn" icon={<Eye aria-hidden="true" className="h-3.5 w-3.5" />}>
                <p><strong>Public ledger.</strong> Arc's private transfers are not live yet. Anyone can see this transfer and this wallet's balance.</p>
              </AlertBanner>
            )}

            <SubtlePanel className="px-3 py-2.5 space-y-1">
              <KeyValueRow label={`Available on ${originMeta.shortLabel}`} value={originChainRow?.amountText ?? "Refresh to read"} />
              <KeyValueRow label="Origin gas" value={<span className={origin === "baseUSDC" ? "text-ok" : "text-sec"}>{originMeta.gasSummary}</span>} />
            </SubtlePanel>

            <FormRow label={`Amount (${originMeta.symbol})`} htmlFor="bridge-amount"
              actions={<PresetChips options={originMeta.presets} selected={amountText} format={(p) => (originMeta.isUsdStablecoin ? `$${p}` : `${p} ETH`)} onSelect={(p) => { setAmountText(p); setQuote(null); }} />}>
              <input id="bridge-amount" type="text" inputMode="decimal" value={amountText}
                onChange={(e) => { setAmountText(e.target.value); setQuote(null); }}
                placeholder={originMeta.presets[0]} className="cloak-input font-mono-cloak tabular-nums w-full" />
            </FormRow>

            <div className="space-y-2">
              <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer">
                <input type="checkbox" checked={useCustomRecipient} onChange={(e) => { setUseCustomRecipient(e.target.checked); setQuote(null); }} />
                <span>Send to another address</span>
              </label>
              {useCustomRecipient ? (
                <input type="text" aria-label="Recipient address" value={customRecipient}
                  onChange={(e) => { setCustomRecipient(e.target.value); setQuote(null); }} placeholder="0x…" className="cloak-input font-mono-cloak w-full" />
              ) : destChainRow?.address ? (
                <CopyableField label={`Destination (${destMeta.shortLabel})`} value={destChainRow.address} onAnnounce={onAnnounce} />
              ) : (
                <p className="text-[11.5px] text-muted">Destination ({destMeta.shortLabel}): Your Cloak wallet</p>
              )}
            </div>

            <div className="flex items-center justify-end gap-2">
              <button type="submit" disabled={quoteAct.busy || execAct.busy || !amountText.trim()} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${quoteAct.busy ? "animate-spin" : ""}`} />
                {quoteAct.busy ? "Fetching Quote…" : "Get Quote"}
              </button>
            </div>
          </form>

          {quote && (
            <div className="rounded-[9px] bg-subtle border border-strong p-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h3 className="text-[13.5px] font-semibold">Quote</h3>
                <div className="flex items-center gap-1.5">
                  {quote.gaslessPermit && <StatusPill tone="green" icon={<Sparkles aria-hidden="true" className="h-3 w-3" />}>Gasless EIP-3009</StatusPill>}
                  <StatusPill tone="neutral" icon={<Clock aria-hidden="true" className="h-3 w-3" />}>~{quote.etaSeconds}s ETA</StatusPill>
                </div>
              </div>
              <MetricStrip cols="grid-cols-1 sm:grid-cols-2" items={[
                { label: "You send", value: `${quote.amountInFormatted} ${quote.amountInSymbol}` },
                { label: "Estimated receive", value: `${quote.amountOutFormatted} ${quote.amountOutSymbol}` },
                { label: "Relay fee", value: quote.feeUsd },
                { label: "Estimated arrival", value: `~${quote.etaSeconds} seconds` },
              ]} />
              <CopyableField label="Deposit address" value={quote.depositAddress} onAnnounce={onAnnounce} />
              <AlertBanner tone="neutral">
                <p>{quote.privacyNotice}</p>
                {quote.circleNote && <p className="text-muted">{quote.circleNote}</p>}
              </AlertBanner>
              <div className="flex justify-end gap-2">
                <button type="button" onClick={() => setQuote(null)} className="cloak-btn-secondary">Discard</button>
                <button type="button" disabled={execAct.busy} onClick={() => void execAct.run()} className="cloak-btn-primary inline-flex items-center gap-1.5">
                  <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
                  {execAct.busy ? "Bridging…" : "Confirm & Bridge"}
                </button>
              </div>
            </div>
          )}

          <TechnicalErrorBanner error={error} />
          {success && <AlertBanner tone="ok" role="status"><span>{success}</span></AlertBanner>}

          {records.length > 0 && (
            <div className="space-y-2 pt-1">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-[12.5px] font-semibold">Transfers ({records.length} {records.length === 1 ? "transfer" : "transfers"})</h3>
                {records.length > 6 && (
                  <button type="button" className="text-[11.5px] underline cursor-pointer text-sec" onClick={() => setShowAllRecords((v) => !v)}>
                    {showAllRecords ? "Show recent (6)" : `Show all (${records.length})`}
                  </button>
                )}
              </div>
              <div className="divide-y divide-hairline rounded-[8px] border border-hairline bg-subtle">
                {(showAllRecords ? records : records.slice(0, 6)).map((rec) => (
                  <div key={rec.requestId} className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px]">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5 tabular-nums">
                        <span className="font-medium">{rec.amountInFormatted} {rec.amountInSymbol} → {rec.amountOutFormatted} {rec.amountOutSymbol}</span>
                        <StatusPill tone={rec.status === "completed" ? "green" : rec.status === "failed" ? "red" : "amber"}>{rec.status}</StatusPill>
                      </div>
                      <p className="text-[11px] truncate text-muted">
                        {BRIDGE_ASSET_META[rec.origin].shortLabel} → {BRIDGE_ASSET_META[rec.destination].shortLabel} · Fee {rec.feeUsd} · {formatRelativeTime(rec.updatedAt)}
                      </p>
                    </div>
                    <button type="button" disabled={checkingId === rec.requestId} onClick={() => void refreshAct.run(rec.requestId)} className="cloak-btn-secondary py-1 px-2 text-[11.5px]">
                      {checkingId === rec.requestId ? "Checking…" : "Check"}
                    </button>
                  </div>
                ))}
              </div>
            </div>
          )}

          <div className="flex items-center justify-between pt-2 text-[11.5px] border-t border-hairline text-muted">
            <span>Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata</span>
            <button type="button" onClick={onClose} className="cloak-btn-secondary">Done</button>
          </div>
        </div>
      )}
    </Modal>
  );
}
