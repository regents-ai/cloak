import { useEffect, useRef, useState } from "react";
import { ArrowLeftRight, Clock, Copy, Eye, Info, RefreshCw, ShieldCheck, Sparkles } from "lucide-react";
import {
  BRIDGE_ASSET_META, formatRelativeTime, type BridgeAsset, type BridgeQuoteDto,
  type BridgeTransferRecordDto, type ChainBalanceSummaryDto, type SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, FormRow, MetricStrip, SubtlePanel, TechnicalErrorBanner } from "./primitives";

interface BridgeModalProps {
  open: boolean;
  securityProfile: SecurityProfile;
  balances: ChainBalanceSummaryDto | null;
  onClose: () => void;
  onBalancesChanged: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}

const ALL_BRIDGE_ASSETS: BridgeAsset[] = ["arcUSDC", "baseUSDC", "tempoUSDCe", "ethereumETH"];
const CHAIN_FOR_ASSET: Record<BridgeAsset, string> = {
  arcUSDC: "arc", baseUSDC: "base", tempoUSDCe: "tempo", ethereumETH: "ethereum",
};

export function BridgeModal({ open, securityProfile, balances, onClose, onBalancesChanged, onAnnounce }: BridgeModalProps) {
  const [origin, setOrigin] = useState<BridgeAsset>("arcUSDC");
  const [destination, setDestination] = useState<BridgeAsset>("baseUSDC");
  const [amountText, setAmountText] = useState("5");
  const [useCustomRecipient, setUseCustomRecipient] = useState(false);
  const [customRecipient, setCustomRecipient] = useState("");

  const [quoted, setQuoted] = useState<{ quote: BridgeQuoteDto; amountText: string; customRecipient: string | null } | null>(null);
  const [quoting, setQuoting] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [checkingId, setCheckingId] = useState<string | null>(null);
  const [records, setRecords] = useState<BridgeTransferRecordDto[]>([]);
  const [showAllRecords, setShowAllRecords] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const quoteSeqRef = useRef(0);
  const executingRef = useRef(false);
  const mountedRef = useRef(true);
  const quote = quoted?.quote ?? null;

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; quoteSeqRef.current += 1; };
  }, []);

  const invalidateQuote = () => {
    quoteSeqRef.current += 1;
    setQuoted(null);
    setQuoting(false);
  };

  useEffect(() => {
    quoteSeqRef.current += 1;
    if (!open) { setQuoted(null); setQuoting(false); return; }
    setError(null); setSuccess(null); setQuoted(null); setQuoting(false);
    let active = true;
    void cloakIpc.listBridgeTransfers().then((list) => { if (active) setRecords(list); }).catch(() => { if (active) setRecords([]); });
    return () => { active = false; };
  }, [open]);

  const originMeta = BRIDGE_ASSET_META[origin];
  const destMeta = BRIDGE_ASSET_META[destination];
  const originChainRow = balances?.chains.find((c) => c.id === CHAIN_FOR_ASSET[origin]);
  const destChainRow = balances?.chains.find((c) => c.id === CHAIN_FOR_ASSET[destination]);

  const handleOriginChange = (next: BridgeAsset) => {
    setOrigin(next);
    if (next === destination) setDestination(ALL_BRIDGE_ASSETS.find((a) => a !== next) ?? "baseUSDC");
    setAmountText(BRIDGE_ASSET_META[next].presets[0]);
    invalidateQuote(); setError(null); setSuccess(null);
  };

  const handleSwap = () => {
    setOrigin(destination);
    setDestination(origin);
    setAmountText(BRIDGE_ASSET_META[destination].presets[0]);
    invalidateQuote(); setError(null); setSuccess(null);
  };

  const handleGetQuote = async (e: React.FormEvent) => {
    e.preventDefault();
    if (executingRef.current) return;
    const seq = ++quoteSeqRef.current;
    const reqAmount = amountText.trim();
    const reqRecipient = useCustomRecipient ? customRecipient.trim() : null;
    setError(null); setSuccess(null); setQuoting(true);
    try {
      const next = await cloakIpc.quoteChainBridge({
        origin, destination, amountText: reqAmount, customRecipient: reqRecipient,
      });
      if (!mountedRef.current || seq !== quoteSeqRef.current) return;
      setQuoted({ quote: next, amountText: reqAmount, customRecipient: reqRecipient });
    } catch (err) {
      if (!mountedRef.current || seq !== quoteSeqRef.current) return;
      setQuoted(null); setError(String(err));
    } finally {
      if (mountedRef.current && seq === quoteSeqRef.current) setQuoting(false);
    }
  };

  const handleConfirmBridge = async () => {
    if (!quoted || executingRef.current) return;
    executingRef.current = true;
    const captured = quoted;
    quoteSeqRef.current += 1;
    setExecuting(true); setError(null); setSuccess(null);
    try {
      const rec = await cloakIpc.executeChainBridge({
        requestId: captured.quote.requestId, origin: captured.quote.origin, destination: captured.quote.destination,
        amountText: captured.amountText, customRecipient: captured.customRecipient,
      });
      if (!mountedRef.current) return;
      setQuoted(null);
      setSuccess(rec.summary);
      setRecords((prev) => [rec, ...prev.filter((r) => r.requestId !== rec.requestId)]);
      await onBalancesChanged();
      if (mountedRef.current) onAnnounce(rec.summary);
    } catch (err) {
      if (mountedRef.current) setError(String(err));
    } finally {
      executingRef.current = false;
      if (mountedRef.current) setExecuting(false);
    }
  };

  const handleRefreshRecord = async (requestId: string) => {
    setCheckingId(requestId); setError(null);
    try {
      const updated = await cloakIpc.refreshBridgeTransferStatus(requestId);
      setRecords((prev) => prev.map((r) => (r.requestId === requestId ? updated : r)));
      if (updated.status === "completed") await onBalancesChanged();
      onAnnounce(`Transfer ${updated.status}: ${updated.summary}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setCheckingId(null);
    }
  };

  const copyAddr = (addr: string, label: string) => {
    void navigator.clipboard.writeText(addr);
    onAnnounce(`Copied ${label}`);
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
          <form onSubmit={(e) => void handleGetQuote(e)} className="space-y-3.5">
            <div className="grid grid-cols-1 sm:grid-cols-[1fr_auto_1fr] items-end gap-2">
              <FormRow label="From" htmlFor="bridge-origin" className="min-w-0">
                <select id="bridge-origin" value={origin} onChange={(e) => handleOriginChange(e.target.value as BridgeAsset)} className="cloak-input w-full">
                  {ALL_BRIDGE_ASSETS.map((a) => <option key={a} value={a}>{BRIDGE_ASSET_META[a].displayName}</option>)}
                </select>
              </FormRow>
              <button type="button" onClick={handleSwap} aria-label="Swap source and destination chains" title="Swap chains"
                className="cloak-btn-secondary inline-flex h-[34px] w-[34px] items-center justify-center p-0">
                <ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />
              </button>
              <FormRow label="To" htmlFor="bridge-destination" className="min-w-0">
                <select id="bridge-destination" value={destination} disabled={executing}
                  onChange={(e) => { setDestination(e.target.value as BridgeAsset); invalidateQuote(); setError(null); }}
                  className="cloak-input w-full">
                  {ALL_BRIDGE_ASSETS.filter((a) => a !== origin).map((a) => <option key={a} value={a}>{BRIDGE_ASSET_META[a].displayName}</option>)}
                </select>
              </FormRow>
            </div>

            {(origin === "arcUSDC" || destination === "arcUSDC") && (
              <p role="note" className="flex items-start gap-2 rounded-[8px] px-3 py-2.5 text-[12px] cloak-tone-warn">
                <Eye aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />
                <span><strong>Public ledger.</strong> Arc's private transfers are not live yet. Anyone can see this transfer and this wallet's balance.</span>
              </p>
            )}

            <SubtlePanel className="px-3 py-2.5 text-[12px] space-y-1">
              <div className="flex items-center justify-between gap-2">
                <span className="text-sec">Available on {originMeta.shortLabel}</span>
                <span className="font-semibold tabular-nums">{originChainRow?.amountText ?? "Refresh to read"}</span>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-sec">Origin gas</span>
                <span className={origin === "baseUSDC" ? "text-ok" : "text-sec"}>{originMeta.gasSummary}</span>
              </div>
            </SubtlePanel>

            <FormRow
              label={`Amount (${originMeta.symbol})`}
              htmlFor="bridge-amount"
              actions={
                <div className="flex items-center gap-1.5">
                  {originMeta.presets.map((preset) => (
                    <button key={preset} type="button" disabled={executing} onClick={() => { setAmountText(preset); invalidateQuote(); }}
                      className="cloak-btn-secondary py-0.5 px-2 text-[11.5px] tabular-nums">
                      {originMeta.isUsdStablecoin ? `$${preset}` : `${preset} ETH`}
                    </button>
                  ))}
                </div>
              }
            >
              <input id="bridge-amount" type="text" inputMode="decimal" value={amountText} disabled={executing}
                onChange={(e) => { setAmountText(e.target.value); invalidateQuote(); }}
                placeholder={originMeta.presets[0]} className="cloak-input font-mono-cloak tabular-nums w-full" />
            </FormRow>

            <div className="space-y-2">
              <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer">
                <input type="checkbox" checked={useCustomRecipient} disabled={executing} onChange={(e) => { setUseCustomRecipient(e.target.checked); invalidateQuote(); }} />
                <span>Send to another address</span>
              </label>
              {useCustomRecipient ? (
                <input type="text" aria-label="Recipient address" value={customRecipient} disabled={executing}
                  onChange={(e) => { setCustomRecipient(e.target.value); invalidateQuote(); }} placeholder="0x…" className="cloak-input font-mono-cloak w-full" />
              ) : (
                <div className="space-y-1 text-[11.5px] text-muted">
                  <div className="flex items-center justify-between gap-2">
                    <span>Destination ({destMeta.shortLabel}):</span>
                    {destChainRow?.address && (
                      <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 px-2 text-[11px]"
                        onClick={() => copyAddr(destChainRow.address!, "destination address")}>
                        <Copy aria-hidden="true" className="h-3 w-3" /><span>Copy</span>
                      </button>
                    )}
                  </div>
                  <code className="block font-mono-cloak [overflow-wrap:anywhere] select-all">{destChainRow?.address ?? "Your Cloak wallet"}</code>
                </div>
              )}
            </div>

            <div className="flex items-center justify-end gap-2">
              <button type="submit" disabled={quoting || executing || !amountText.trim()} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${quoting ? "animate-spin" : ""}`} />
                {quoting ? "Fetching Quote…" : "Get Quote"}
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

              <div className="space-y-1 text-[11.5px] text-muted">
                <div className="flex items-center justify-between gap-2">
                  <span>Deposit address</span>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 px-2 text-[11px]"
                    onClick={() => copyAddr(quote.depositAddress, "bridge deposit address")}>
                    <Copy aria-hidden="true" className="h-3 w-3" /><span>Copy</span>
                  </button>
                </div>
                <code className="block font-mono-cloak [overflow-wrap:anywhere] select-all">{quote.depositAddress}</code>
              </div>

              <div className="flex items-start gap-2 rounded-[7px] bg-card border border-hairline p-2.5 text-[11.5px] text-sec">
                <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <div className="space-y-1">
                  <p>{quote.privacyNotice}</p>
                  {quote.circleNote && <p className="text-muted">{quote.circleNote}</p>}
                </div>
              </div>

              <div className="flex justify-end gap-2">
                <button type="button" disabled={executing} onClick={invalidateQuote} className="cloak-btn-secondary">Discard</button>
                <button type="button" disabled={executing} onClick={() => void handleConfirmBridge()} className="cloak-btn-primary inline-flex items-center gap-1.5">
                  <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
                  {executing ? "Bridging…" : "Confirm & Bridge"}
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
                {(showAllRecords ? records : records.slice(0, 6)).map((rec) => {
                  const isChecking = checkingId === rec.requestId;
                  return (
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
                      <button type="button" disabled={isChecking} onClick={() => void handleRefreshRecord(rec.requestId)} className="cloak-btn-secondary py-1 px-2 text-[11.5px]">
                        {isChecking ? "Checking…" : "Check"}
                      </button>
                    </div>
                  );
                })}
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
