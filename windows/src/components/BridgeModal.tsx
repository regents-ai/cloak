import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowLeftRight,
  CheckCircle2,
  Clock,
  Copy,
  Eye,
  Info,
  RefreshCw,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import {
  BRIDGE_ASSET_META,
  formatRelativeTime,
  type BridgeAsset,
  type BridgeQuoteDto,
  type BridgeTransferRecordDto,
  type ChainBalanceSummaryDto,
  type SecurityProfile,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { summarizeTechnicalError } from "../lib/shieldedWallet";
import { Modal, StatusPill } from "./Controls";

interface BridgeModalProps {
  open: boolean;
  securityProfile: SecurityProfile;
  balances: ChainBalanceSummaryDto | null;
  onClose: () => void;
  onBalancesChanged: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}

const ALL_BRIDGE_ASSETS: BridgeAsset[] = [
  "arcUSDC",
  "baseUSDC",
  "tempoUSDCe",
  "ethereumETH",
];

function chainIdForAsset(asset: BridgeAsset): string {
  switch (asset) {
    case "arcUSDC":
      return "arc";
    case "baseUSDC":
      return "base";
    case "tempoUSDCe":
      return "tempo";
    case "ethereumETH":
      return "ethereum";
  }
}

export function BridgeModal({
  open,
  securityProfile,
  balances,
  onClose,
  onBalancesChanged,
  onAnnounce,
}: BridgeModalProps) {
  const [origin, setOrigin] = useState<BridgeAsset>("arcUSDC");
  const [destination, setDestination] = useState<BridgeAsset>("baseUSDC");
  const [amountText, setAmountText] = useState("5");
  const [useCustomRecipient, setUseCustomRecipient] = useState(false);
  const [customRecipient, setCustomRecipient] = useState("");

  const [quote, setQuote] = useState<BridgeQuoteDto | null>(null);
  const [quoting, setQuoting] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [checkingId, setCheckingId] = useState<string | null>(null);
  const [records, setRecords] = useState<BridgeTransferRecordDto[]>([]);
  const [showAllRecords, setShowAllRecords] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setSuccess(null);
    setQuote(null);
    void cloakIpc
      .listBridgeTransfers()
      .then(setRecords)
      .catch(() => setRecords([]));
  }, [open]);

  const originMeta = BRIDGE_ASSET_META[origin];
  const destMeta = BRIDGE_ASSET_META[destination];

  const originChainRow = balances?.chains.find(
    (c) => c.id === chainIdForAsset(origin)
  );
  const destChainRow = balances?.chains.find(
    (c) => c.id === chainIdForAsset(destination)
  );

  const handleOriginChange = (next: BridgeAsset) => {
    setOrigin(next);
    if (next === destination) {
      const alt = ALL_BRIDGE_ASSETS.find((a) => a !== next) ?? "baseUSDC";
      setDestination(alt);
    }
    setAmountText(BRIDGE_ASSET_META[next].presets[0]);
    setQuote(null);
    setError(null);
    setSuccess(null);
  };

  const handleSwap = () => {
    const prevOrigin = origin;
    const prevDest = destination;
    setOrigin(prevDest);
    setDestination(prevOrigin);
    setAmountText(BRIDGE_ASSET_META[prevDest].presets[0]);
    setQuote(null);
    setError(null);
    setSuccess(null);
  };

  const handleGetQuote = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setSuccess(null);
    setQuoting(true);
    try {
      const q = await cloakIpc.quoteChainBridge({
        origin,
        destination,
        amountText: amountText.trim(),
        customRecipient: useCustomRecipient ? customRecipient.trim() : null,
      });
      setQuote(q);
    } catch (err) {
      setQuote(null);
      setError(String(err));
    } finally {
      setQuoting(false);
    }
  };

  const handleConfirmBridge = async () => {
    if (!quote) return;
    setExecuting(true);
    setError(null);
    setSuccess(null);
    try {
      const rec = await cloakIpc.executeChainBridge({
        requestId: quote.requestId,
        origin: quote.origin,
        destination: quote.destination,
        amountText: amountText.trim(),
        customRecipient: useCustomRecipient ? customRecipient.trim() : null,
      });
      setQuote(null);
      setSuccess(rec.summary);
      setRecords((prev) => [
        rec,
        ...prev.filter((r) => r.requestId !== rec.requestId),
      ]);
      await onBalancesChanged();
      onAnnounce(rec.summary);
    } catch (err) {
      setError(String(err));
    } finally {
      setExecuting(false);
    }
  };

  const handleRefreshRecord = async (requestId: string) => {
    setCheckingId(requestId);
    setError(null);
    try {
      const updated = await cloakIpc.refreshBridgeTransferStatus(requestId);
      setRecords((prev) =>
        prev.map((r) => (r.requestId === requestId ? updated : r))
      );
      if (updated.status === "completed") {
        await onBalancesChanged();
      }
      onAnnounce(`Transfer ${updated.status}: ${updated.summary}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setCheckingId(null);
    }
  };

  return (
    <Modal
      open={open}
      title="Bridge"
      subtitle="Move funds between Arc USDC, Venice Base USDC, Boundless Tempo USDC.e, and zkAPI ETH."
      onClose={onClose}
      maxWidth="max-w-[620px]"
    >
      {securityProfile !== "privateCloud" ? (
        <div
          role="status"
          className="rounded-[8px] p-3.5 text-[12.5px] flex items-start gap-2.5"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 h-4 w-4 shrink-0"
            style={{ color: "var(--status-amber)" }}
          />
          <p>
            Bridging needs <strong>Allowed connections</strong> set to{" "}
            <strong>Cloud allowed</strong> in General.
          </p>
        </div>
      ) : (
        <div className="space-y-4">
          {/* Route & Amount Form */}
          <form onSubmit={(e) => void handleGetQuote(e)} className="space-y-3.5">
            <div className="grid grid-cols-1 sm:grid-cols-[1fr_auto_1fr] items-end gap-2">
              <div className="min-w-0 space-y-1">
                <label htmlFor="bridge-origin" className="text-[12px] font-medium block">
                  From
                </label>
                <select
                  id="bridge-origin"
                  value={origin}
                  onChange={(e) => handleOriginChange(e.target.value as BridgeAsset)}
                  className="cloak-input w-full"
                >
                  {ALL_BRIDGE_ASSETS.map((asset) => (
                    <option key={asset} value={asset}>
                      {BRIDGE_ASSET_META[asset].displayName}
                    </option>
                  ))}
                </select>
              </div>

              <button
                type="button"
                onClick={handleSwap}
                aria-label="Swap source and destination chains"
                title="Swap chains"
                className="cloak-btn-secondary inline-flex h-[34px] w-[34px] items-center justify-center p-0"
              >
                <ArrowLeftRight aria-hidden="true" className="h-3.5 w-3.5" />
              </button>

              <div className="min-w-0 space-y-1">
                <label htmlFor="bridge-destination" className="text-[12px] font-medium block">
                  To
                </label>
                <select
                  id="bridge-destination"
                  value={destination}
                  onChange={(e) => {
                    setDestination(e.target.value as BridgeAsset);
                    setQuote(null);
                    setError(null);
                  }}
                  className="cloak-input w-full"
                >
                  {ALL_BRIDGE_ASSETS.filter((a) => a !== origin).map((asset) => (
                    <option key={asset} value={asset}>
                      {BRIDGE_ASSET_META[asset].displayName}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            {(origin === "arcUSDC" || destination === "arcUSDC") && (
              <p
                role="note"
                className="flex items-start gap-2 rounded-[8px] px-3 py-2.5 text-[12px]"
                style={{
                  background: "var(--status-amber-bg)",
                  border: "1px solid var(--status-amber-border)",
                }}
              >
                <Eye
                  aria-hidden="true"
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  style={{ color: "var(--status-amber)" }}
                />
                <span>
                  <strong>Public ledger.</strong> Arc's private transfers are not live yet. Anyone
                  can see this transfer and this wallet's balance.
                </span>
              </p>
            )}

            {/* Origin Balance & Gas Info */}
            <div
              className="rounded-[8px] px-3 py-2.5 text-[12px] space-y-1"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center justify-between gap-2">
                <span style={{ color: "var(--text-secondary)" }}>
                  Available on {originMeta.shortLabel}
                </span>
                <span className="font-semibold tabular-nums">
                  {originChainRow?.amountText ?? "Refresh to read"}
                </span>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span style={{ color: "var(--text-secondary)" }}>Origin gas</span>
                <span
                  style={{
                    color:
                      origin === "baseUSDC"
                        ? "var(--status-green)"
                        : "var(--text-secondary)",
                  }}
                >
                  {originMeta.gasSummary}
                </span>
              </div>
            </div>

            {/* Amount & Presets */}
            <div className="space-y-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <label htmlFor="bridge-amount" className="text-[12.5px] font-medium">
                  Amount ({originMeta.symbol})
                </label>
                <div className="flex items-center gap-1.5">
                  {originMeta.presets.map((preset) => (
                    <button
                      key={preset}
                      type="button"
                      onClick={() => {
                        setAmountText(preset);
                        setQuote(null);
                      }}
                      className="cloak-btn-secondary py-0.5 px-2 text-[11.5px] tabular-nums"
                    >
                      {originMeta.isUsdStablecoin ? `$${preset}` : `${preset} ETH`}
                    </button>
                  ))}
                </div>
              </div>
              <input
                id="bridge-amount"
                type="text"
                inputMode="decimal"
                value={amountText}
                onChange={(e) => {
                  setAmountText(e.target.value);
                  setQuote(null);
                }}
                placeholder={originMeta.presets[0]}
                className="cloak-input font-mono-cloak tabular-nums w-full"
              />
            </div>

            {/* Recipient Toggle */}
            <div className="space-y-2">
              <label className="inline-flex items-center gap-2 text-[12px] cursor-pointer">
                <input
                  type="checkbox"
                  checked={useCustomRecipient}
                  onChange={(e) => {
                    setUseCustomRecipient(e.target.checked);
                    setQuote(null);
                  }}
                />
                <span>Send to another address</span>
              </label>

              {useCustomRecipient ? (
                <input
                  type="text"
                  aria-label="Recipient address"
                  value={customRecipient}
                  onChange={(e) => {
                    setCustomRecipient(e.target.value);
                    setQuote(null);
                  }}
                  placeholder="0x…"
                  className="cloak-input font-mono-cloak w-full"
                />
              ) : (
                <div className="space-y-1 text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  <div className="flex items-center justify-between gap-2">
                    <span>Destination ({destMeta.shortLabel}):</span>
                    {destChainRow?.address && (
                      <button
                        type="button"
                        className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 px-2 text-[11px]"
                        onClick={() => {
                          void navigator.clipboard.writeText(destChainRow.address!);
                          onAnnounce("Copied destination address");
                        }}
                      >
                        <Copy aria-hidden="true" className="h-3 w-3" />
                        <span>Copy</span>
                      </button>
                    )}
                  </div>
                  <code className="block font-mono-cloak [overflow-wrap:anywhere] select-all">
                    {destChainRow?.address ?? "Your Cloak wallet"}
                  </code>
                </div>
              )}
            </div>

            <div className="flex items-center justify-end gap-2">
              <button
                type="submit"
                disabled={quoting || executing || !amountText.trim()}
                className="cloak-btn-primary inline-flex items-center gap-1.5"
              >
                <RefreshCw
                  aria-hidden="true"
                  className={`h-3.5 w-3.5 ${quoting ? "animate-spin" : ""}`}
                />
                {quoting ? "Fetching Quote…" : "Get Quote"}
              </button>
            </div>
          </form>

          {/* Quote Card */}
          {quote && (
            <div
              className="rounded-[9px] p-4 space-y-3"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-strong)",
              }}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h3 className="text-[13.5px] font-semibold">Quote</h3>
                <div className="flex items-center gap-1.5">
                  {quote.gaslessPermit && (
                    <StatusPill
                      tone="green"
                      icon={<Sparkles aria-hidden="true" className="h-3 w-3" />}
                    >
                      Gasless EIP-3009
                    </StatusPill>
                  )}
                  <StatusPill
                    tone="neutral"
                    icon={<Clock aria-hidden="true" className="h-3 w-3" />}
                  >
                    ~{quote.etaSeconds}s ETA
                  </StatusPill>
                </div>
              </div>

              <dl className="grid grid-cols-1 sm:grid-cols-2 gap-2 text-[12px] tabular-nums">
                <QuoteCell
                  label="You send"
                  value={`${quote.amountInFormatted} ${quote.amountInSymbol}`}
                />
                <QuoteCell
                  label="Estimated receive"
                  value={`${quote.amountOutFormatted} ${quote.amountOutSymbol}`}
                />
                <QuoteCell label="Relay fee" value={quote.feeUsd} />
                <QuoteCell
                  label="Estimated arrival"
                  value={`~${quote.etaSeconds} seconds`}
                />
              </dl>

              <div className="space-y-1 text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                <div className="flex items-center justify-between gap-2">
                  <span>Deposit address</span>
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 px-2 text-[11px]"
                    onClick={() => {
                      void navigator.clipboard.writeText(quote.depositAddress);
                      onAnnounce("Copied bridge deposit address");
                    }}
                  >
                    <Copy aria-hidden="true" className="h-3 w-3" />
                    <span>Copy</span>
                  </button>
                </div>
                <code className="block font-mono-cloak [overflow-wrap:anywhere] select-all">
                  {quote.depositAddress}
                </code>
              </div>

              <div
                className="flex items-start gap-2 rounded-[7px] p-2.5 text-[11.5px]"
                style={{
                  background: "var(--bg-card)",
                  border: "1px solid var(--border-hairline)",
                  color: "var(--text-secondary)",
                }}
              >
                <Info aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <div className="space-y-1">
                  <p>{quote.privacyNotice}</p>
                  {quote.circleNote && (
                    <p style={{ color: "var(--text-muted)" }}>{quote.circleNote}</p>
                  )}
                </div>
              </div>

              <div className="flex justify-end gap-2">
                <button
                  type="button"
                  onClick={() => setQuote(null)}
                  className="cloak-btn-secondary"
                >
                  Discard
                </button>
                <button
                  type="button"
                  disabled={executing}
                  onClick={() => void handleConfirmBridge()}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
                  {executing ? "Bridging…" : "Confirm & Bridge"}
                </button>
              </div>
            </div>
          )}

          {error && (() => {
            const formatted = summarizeTechnicalError(error);
            return (
              <div
                role="alert"
                className="rounded-[8px] p-3 text-[12px] min-w-0 [overflow-wrap:anywhere] space-y-1.5"
                style={{
                  background: "var(--status-red-bg)",
                  border: "1px solid var(--status-red-border)",
                  color: "var(--status-red)",
                }}
              >
                <p>{formatted.summary}</p>
                {formatted.detail && (
                  <details className="text-[11.5px]">
                    <summary className="cursor-pointer underline">Technical details</summary>
                    <pre
                      className="mt-1.5 max-h-28 overflow-auto rounded p-2 font-mono-cloak text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]"
                      style={{ background: "var(--bg-card)", color: "var(--text-secondary)" }}
                    >
                      {formatted.detail}
                    </pre>
                  </details>
                )}
              </div>
            );
          })()}

          {success && (
            <div
              role="status"
              className="flex items-start gap-2 rounded-[8px] p-3 text-[12.5px]"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <CheckCircle2
                aria-hidden="true"
                className="mt-0.5 h-4 w-4 shrink-0"
                style={{ color: "var(--status-green)" }}
              />
              <span>{success}</span>
            </div>
          )}

          {/* Recent Bridge Transfers */}
          {records.length > 0 && (
            <div className="space-y-2 pt-1">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-[12.5px] font-semibold">
                  Transfers ({records.length} {records.length === 1 ? "transfer" : "transfers"})
                </h3>
                {records.length > 6 && (
                  <button
                    type="button"
                    className="text-[11.5px] underline cursor-pointer"
                    style={{ color: "var(--text-secondary)" }}
                    onClick={() => setShowAllRecords((v) => !v)}
                  >
                    {showAllRecords ? "Show recent (6)" : `Show all (${records.length})`}
                  </button>
                )}
              </div>
              <div
                className="divide-y rounded-[8px]"
                style={{
                  border: "1px solid var(--border-hairline)",
                  background: "var(--bg-card-subtle)",
                }}
              >
                {(showAllRecords ? records : records.slice(0, 6)).map((rec, idx) => {
                  const isChecking = checkingId === rec.requestId;
                  return (
                    <div
                      key={rec.requestId}
                      className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px]"
                      style={
                        idx > 0
                          ? { borderTop: "1px solid var(--border-hairline)" }
                          : undefined
                      }
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5 tabular-nums">
                          <span className="font-medium">
                            {rec.amountInFormatted} {rec.amountInSymbol} →{" "}
                            {rec.amountOutFormatted} {rec.amountOutSymbol}
                          </span>
                          <StatusPill
                            tone={
                              rec.status === "completed"
                                ? "green"
                                : rec.status === "failed"
                                  ? "red"
                                  : "amber"
                            }
                          >
                            {rec.status}
                          </StatusPill>
                        </div>
                        <p className="text-[11px] truncate" style={{ color: "var(--text-muted)" }}>
                          {BRIDGE_ASSET_META[rec.origin].shortLabel} →{" "}
                          {BRIDGE_ASSET_META[rec.destination].shortLabel} · Fee {rec.feeUsd} ·{" "}
                          {formatRelativeTime(rec.updatedAt)}
                        </p>
                      </div>
                      <button
                        type="button"
                        disabled={isChecking}
                        onClick={() => void handleRefreshRecord(rec.requestId)}
                        className="cloak-btn-secondary py-1 px-2 text-[11.5px]"
                      >
                        {isChecking ? "Checking…" : "Check"}
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div
            className="flex items-center justify-between pt-2 text-[11.5px]"
            style={{
              borderTop: "1px solid var(--border-hairline)",
              color: "var(--text-muted)",
            }}
          >
            <span>Powered by Relay.link · 1–5s settlement · Zero arbitrary calldata</span>
            <button type="button" onClick={onClose} className="cloak-btn-secondary">
              Done
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

function QuoteCell({ label, value }: { label: string; value: string }) {
  return (
    <div
      className="rounded-[6px] px-2.5 py-1.5"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <dt className="text-[10.5px]" style={{ color: "var(--text-muted)" }}>
        {label}
      </dt>
      <dd className="mt-0.5 font-semibold">{value}</dd>
    </div>
  );
}
