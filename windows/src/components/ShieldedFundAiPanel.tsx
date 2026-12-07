import { useEffect, useId, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  Copy,
  Info,
  Loader2,
  Lock,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import { StatusPill } from "./Controls";
import type {
  PrivateAiFundExecuteResponseDto,
  PrivateAiFundingTarget,
  PrivateAiFundQuoteResponseDto,
  ShieldedChainId,
  SupportedChainInfoDto,
  TransportMode,
} from "../types/shieldedWallet";
import {
  chainDisplayName,
  isQuoteExpired,
  shortShieldedAddress,
  summarizeTechnicalError,
} from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

interface TargetMeta {
  id: PrivateAiFundingTarget;
  title: string;
  badge: string;
  subtitle: string;
  defaultSourceToken: string;
  presets: string[];
  destLabel: string;
}

const AI_TARGETS: TargetMeta[] = [
  {
    id: "zkapiEth",
    title: "zkAPI (Anon Inference)",
    badge: "Ethereum ETH",
    subtitle: "Fresh one-time ETH deposit address for zero-knowledge AI keys over Tor.",
    defaultSourceToken: "ETH",
    presets: ["0.01", "0.025", "0.05"],
    destLabel: "Ethereum · ETH",
  },
  {
    id: "veniceBaseUsdc",
    title: "Venice (Base USDC · x402)",
    badge: "Base USDC",
    subtitle: "Fresh one-time Base USDC address for Venice x402 prepaid USD credit without linking your main EOA (separate from Venice account DIEM credits).",
    defaultSourceToken: "USDC",
    presets: ["10", "25", "50"],
    destLabel: "Base · USDC",
  },
  {
    id: "boundlessTempoUsdce",
    title: "Boundless (Tempo USDC.e)",
    badge: "Tempo USDC.e",
    subtitle: "Fresh one-time Tempo USDC.e address for pay-per-prompt funding without linking your main EOA.",
    defaultSourceToken: "USDC",
    presets: ["10", "25", "50"],
    destLabel: "Tempo · USDC.e",
  },
];

function presetsForSourceToken(symbol: string): string[] {
  const upper = symbol.trim().toUpperCase();
  if (upper === "ETH" || upper === "WETH") return ["0.005", "0.01", "0.05"];
  return ["5", "15", "50"];
}

export function ShieldedFundAiPanel({
  chains,
  activeChainId,
  transportMode,
  onlineAllowed,
  sidecarVerified,
  canSend,
  onCopyAddress,
  onCompleted,
  onAnnounce,
}: {
  chains: SupportedChainInfoDto[];
  activeChainId: ShieldedChainId;
  transportMode: TransportMode;
  onlineAllowed: boolean;
  sidecarVerified: boolean;
  canSend: boolean;
  onCopyAddress: (addr: string, label: string) => void;
  onCompleted?: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const sourceChains = useMemo(
    () => chains.filter((c) => c.hasNativeRailgunPool && c.enabled),
    [chains]
  );
  const defaultSource: ShieldedChainId = sourceChains.some((c) => c.chainId === activeChainId)
    ? activeChainId
    : (sourceChains[0]?.chainId ?? 1);

  const [target, setTarget] = useState<PrivateAiFundingTarget>("veniceBaseUsdc");
  const [sourceChainId, setSourceChainId] = useState<ShieldedChainId>(defaultSource);
  const [sourceToken, setSourceToken] = useState("USDC");
  const [amount, setAmount] = useState("25");

  const [quoting, setQuoting] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [quoteResp, setQuoteResp] = useState<PrivateAiFundQuoteResponseDto | null>(null);
  const [receipt, setReceipt] = useState<PrivateAiFundExecuteResponseDto | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [nowUnix, setNowUnix] = useState(() => Math.floor(Date.now() / 1000));

  const idPrefix = useId();
  const activeTarget = AI_TARGETS.find((t) => t.id === target) ?? AI_TARGETS[0];
  const tokenPresets = presetsForSourceToken(sourceToken);

  useEffect(() => {
    if (!quoteResp?.quote) return;
    const timer = window.setInterval(() => {
      setNowUnix(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [quoteResp?.quote]);

  const quote = quoteResp?.quote ?? null;
  const verification = quoteResp?.verification ?? null;
  const expired = quote ? isQuoteExpired(quote.expiresAtUnix, nowUnix) : false;
  const secondsLeft = quote ? Math.max(0, quote.expiresAtUnix - nowUnix) : 0;

  const selectTarget = (next: TargetMeta) => {
    setTarget(next.id);
    setSourceToken(next.defaultSourceToken);
    const nextPresets = presetsForSourceToken(next.defaultSourceToken);
    setAmount(nextPresets[1] ?? nextPresets[0]);
    setQuoteResp(null);
    setReceipt(null);
    setConfirmed(false);
    setErrorMsg(null);
  };

  const handleRequestQuote = async (e: React.FormEvent) => {
    e.preventDefault();
    if (quoting) return;
    setErrorMsg(null);
    setReceipt(null);
    setConfirmed(false);
    setQuoting(true);
    try {
      const resp = await shieldedWalletIpc.fundAiQuote({
        target,
        sourceChainId,
        sourceTokenSymbol: sourceToken,
        sourceTokenAddress: null,
        sourceAmountDecimal: amount.trim(),
        maxSlippageBps: 50,
        requireIsolatedTorCircuit: true,
      });
      setQuoteResp(resp);
      setNowUnix(Math.floor(Date.now() / 1000));
      if (resp.verification?.approved) {
        onAnnounce(`Fresh ephemeral address prepared for ${activeTarget.title}`);
      } else if (resp.verification && !resp.verification.approved) {
        onAnnounce("AI funding quote blocked by local fail-closed verifier");
      }
    } catch (err) {
      setErrorMsg(String(err));
      setQuoteResp(null);
    } finally {
      setQuoting(false);
    }
  };

  const handleExecute = async () => {
    if (!quote || !verification?.approved || expired || !confirmed || executing) return;
    setExecuting(true);
    setErrorMsg(null);
    try {
      const res = await shieldedWalletIpc.fundAiExecute({
        quoteId: quote.quoteId,
        exactQuoteSha256: quote.exactQuoteSha256,
        freshEphemeralAddress: quote.freshEphemeralAddress,
        isolatedTorCircuitId: quote.isolatedTorCircuitId,
      });
      setReceipt(res);
      setConfirmed(false);
      onCompleted?.();
      onAnnounce(`Private AI funding submitted (${res.status})`);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setExecuting(false);
    }
  };

  const canConfirm =
    Boolean(quote) &&
    Boolean(verification?.approved) &&
    !expired &&
    confirmed &&
    onlineAllowed &&
    sidecarVerified &&
    canSend &&
    !executing;

  return (
    <div className="space-y-4">
      <section className="cloak-card p-5 space-y-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <h3 className="text-[14.5px] font-semibold tracking-tight">
              1-Click Fund Private AI From Shielded Pool
            </h3>
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              Top up zkAPI, Venice, or Boundless directly from your RAILGUN shielded balance using a
              fresh single-use deposit address over an isolated Tor circuit.
            </p>
          </div>
          <StatusPill
            tone={transportMode === "tor" ? "green" : "amber"}
            icon={<Lock aria-hidden="true" className="h-3 w-3" />}
          >
            {transportMode === "tor" ? "Isolated Tor circuit" : "Tor required for isolation"}
          </StatusPill>
        </div>

        {/* 1-Click Target Cards */}
        <div
          role="radiogroup"
          aria-label="Private AI funding destination"
          className="grid grid-cols-1 gap-2.5 sm:grid-cols-3"
        >
          {AI_TARGETS.map((item) => {
            const selected = target === item.id;
            return (
              <button
                key={item.id}
                type="button"
                role="radio"
                aria-checked={selected}
                onClick={() => selectTarget(item)}
                className="rounded-[9px] p-3 text-left space-y-1.5 cursor-pointer transition-colors duration-150"
                style={
                  selected
                    ? {
                        background: "var(--bg-active)",
                        border: "1.5px solid var(--border-strong)",
                      }
                    : {
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }
                }
              >
                <div className="flex items-center justify-between gap-1.5">
                  <span className="text-[13px] font-semibold">{item.title}</span>
                </div>
                <span
                  className="inline-block rounded-full px-2 py-0.5 text-[10.5px] font-semibold"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                    color: "var(--text-secondary)",
                  }}
                >
                  {item.badge}
                </span>
                <p className="text-[11.5px] leading-snug" style={{ color: "var(--text-secondary)" }}>
                  {item.subtitle}
                </p>
              </button>
            );
          })}
        </div>

        <form onSubmit={(e) => void handleRequestQuote(e)} className="space-y-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div className="space-y-1">
              <label htmlFor={`${idPrefix}-src-chain`} className="block text-[12px] font-medium">
                Source shielded pool
              </label>
              <select
                id={`${idPrefix}-src-chain`}
                className="cloak-input w-full"
                value={sourceChainId}
                onChange={(e) => {
                  setSourceChainId(Number(e.target.value) as ShieldedChainId);
                  setQuoteResp(null);
                }}
              >
                {sourceChains.map((c) => (
                  <option key={c.chainId} value={c.chainId}>
                    {c.name}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1">
              <label htmlFor={`${idPrefix}-src-token`} className="block text-[12px] font-medium">
                Source asset
              </label>
              <select
                id={`${idPrefix}-src-token`}
                className="cloak-input w-full"
                value={sourceToken}
                onChange={(e) => {
                  const nextToken = e.target.value;
                  setSourceToken(nextToken);
                  const nextPresets = presetsForSourceToken(nextToken);
                  setAmount(nextPresets[1] ?? nextPresets[0]);
                  setQuoteResp(null);
                }}
              >
                {["USDC", "ETH", "WETH"].map((sym) => (
                  <option key={sym} value={sym}>
                    {sym}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1">
              <label htmlFor={`${idPrefix}-amount`} className="block text-[12px] font-medium">
                Amount ({sourceToken})
              </label>
              <input
                id={`${idPrefix}-amount`}
                type="text"
                inputMode="decimal"
                autoComplete="off"
                spellCheck={false}
                value={amount}
                onChange={(e) => {
                  setAmount(e.target.value);
                  setQuoteResp(null);
                }}
                className="cloak-input w-full font-mono-cloak tabular-nums"
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Presets:
              </span>
              {tokenPresets.map((preset) => (
                <button
                  key={`${sourceToken}-${preset}`}
                  type="button"
                  onClick={() => {
                    setAmount(preset);
                    setQuoteResp(null);
                  }}
                  className="rounded-full px-2.5 py-1 text-[11.5px] font-medium tabular-nums cursor-pointer"
                  style={
                    amount === preset
                      ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                      : {
                          background: "var(--bg-card-subtle)",
                          border: "1px solid var(--border-hairline)",
                          color: "var(--text-secondary)",
                        }
                  }
                >
                  {preset} {sourceToken}
                </button>
              ))}
            </div>

            <button
              type="submit"
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={!onlineAllowed || !sidecarVerified || quoting || !amount.trim()}
            >
              {quoting ? (
                <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Sparkles aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              <span>{quoting ? "Preparing quote…" : `Quote ${activeTarget.title}`}</span>
            </button>
          </div>
        </form>
      </section>

      {errorMsg && (() => {
        const formatted = summarizeTechnicalError(errorMsg);
        return (
          <div
            role="alert"
            className="flex items-start gap-2.5 rounded-[9px] px-4 py-3 text-[12.5px]"
            style={{
              background: "var(--status-red-bg)",
              border: "1px solid var(--status-red-border)",
              color: "var(--status-red)",
            }}
          >
            <AlertTriangle aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
            <div className="min-w-0 flex-1 space-y-1.5 [overflow-wrap:anywhere]">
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
          </div>
        );
      })()}

      {quoteResp?.status === "unavailable" && (
        <section
          role="status"
          className="cloak-card p-4 flex items-start gap-2.5 text-[12.5px]"
          style={{ color: "var(--text-secondary)" }}
        >
          <Info aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0" />
          <p>{quoteResp.reason ?? "1-click Private AI funding is unavailable in this cloak-wallet build."}</p>
        </section>
      )}

      {quote && verification && (
        <section className="cloak-card p-5 space-y-4" aria-label="1-click Private AI funding review">
          {/* Verifier Banner */}
          <div
            role={verification.approved ? "status" : "alert"}
            className="flex flex-wrap items-start justify-between gap-3 rounded-[9px] px-3.5 py-3 text-[12.5px]"
            style={
              verification.approved && !expired
                ? {
                    background: "var(--status-green-bg)",
                    border: "1px solid var(--status-green-border)",
                  }
                : {
                    background: "var(--status-red-bg)",
                    border: "1px solid var(--status-red-border)",
                  }
            }
          >
            <div className="flex items-start gap-2 min-w-0">
              {verification.approved && !expired ? (
                <ShieldCheck
                  aria-hidden="true"
                  className="mt-0.5 h-4 w-4 shrink-0"
                  style={{ color: "var(--status-green)" }}
                />
              ) : (
                <ShieldAlert
                  aria-hidden="true"
                  className="mt-0.5 h-4 w-4 shrink-0"
                  style={{ color: "var(--status-red)" }}
                />
              )}
              <div className="space-y-1 min-w-0">
                <p
                  className="font-semibold"
                  style={{
                    color:
                      verification.approved && !expired
                        ? "var(--status-green)"
                        : "var(--status-red)",
                  }}
                >
                  {expired
                    ? "Funding quote expired — request a fresh quote"
                    : verification.approved
                      ? "Fresh ephemeral address & quote verified on this PC"
                      : "Blocked by fail-closed AI funding verifier"}
                </p>
                {verification.approved ? (
                  <p className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    SHA-256: {quote.exactQuoteSha256.slice(0, 16)}… · Circuit:{" "}
                    {quote.isolatedTorCircuitId}
                  </p>
                ) : (
                  <ul className="list-disc pl-4 space-y-0.5 text-[12px]" style={{ color: "var(--status-red)" }}>
                    {verification.reasons.map((r, i) => (
                      <li key={`${r.code}-${i}`}>{r.message}</li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
            <StatusPill
              tone={expired ? "red" : secondsLeft <= 25 ? "amber" : "neutral"}
              icon={<Clock aria-hidden="true" className="h-3 w-3" />}
            >
              {expired ? "Expired" : `${secondsLeft}s left`}
            </StatusPill>
          </div>

          {/* Fresh Ephemeral Deposit Address Card */}
          <div
            className="rounded-[9px] p-3.5 space-y-1.5"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="text-[12px] font-semibold">
                  Fresh 1-time deposit address (#{quote.addressIndex})
                </span>
                <StatusPill tone="green">Never reused · Not your main EOA</StatusPill>
              </div>
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                onClick={() =>
                  onCopyAddress(quote.freshEphemeralAddress, "Ephemeral deposit address")
                }
              >
                <Copy aria-hidden="true" className="h-3 w-3" />
                <span>Copy</span>
              </button>
            </div>
            <code className="block font-mono-cloak text-[12px] break-all select-text">
              {quote.freshEphemeralAddress}
            </code>
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              {quote.routeSummary}
            </p>
          </div>

          {/* Numeric Breakdown */}
          <dl
            className="grid grid-cols-1 divide-y sm:grid-cols-4 sm:divide-y-0 sm:divide-x rounded-[8px] text-[12.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <MetricBox label="Est. AI credits" value={`$${quote.estimatedAiCreditsUsd} USD`} />
            <MetricBox
              label="Minimum received"
              value={`${quote.minReceivedDecimal} ${quote.destinationTokenSymbol}`}
            />
            <MetricBox label="Estimated fee" value={`${quote.feeDecimal} ${quote.sourceTokenSymbol}`} />
            <MetricBox
              label={`Chainlink (${quote.chainlinkOracle.pairLabel})`}
              value={quote.chainlinkReferenceRateDecimal}
            />
          </dl>

          {/* Honest Privacy Guarantees & Residual Risks */}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div
              className="rounded-[8px] p-3 space-y-1.5"
              style={{
                background: "var(--status-green-bg)",
                border: "1px solid var(--status-green-border)",
              }}
            >
              <p className="text-[12px] font-semibold" style={{ color: "var(--status-green)" }}>
                What this hides
              </p>
              <ul className="list-disc pl-4 space-y-1 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                {quote.privacyGuarantees.map((line, i) => (
                  <li key={i}>{line}</li>
                ))}
              </ul>
            </div>

            <div
              className="rounded-[8px] p-3 space-y-1.5"
              style={{
                background: "var(--status-amber-bg)",
                border: "1px solid var(--status-amber-border)",
              }}
            >
              <p className="text-[12px] font-semibold" style={{ color: "var(--status-amber)" }}>
                Residual risks (honest disclosure)
              </p>
              <ul className="list-disc pl-4 space-y-1 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                {quote.residualRisks.map((line, i) => (
                  <li key={i}>{line}</li>
                ))}
              </ul>
            </div>
          </div>

          {/* Fail-Closed Confirmation Gate */}
          <div
            className="flex flex-wrap items-center justify-between gap-3 pt-3"
            style={{ borderTop: "1px solid var(--border-hairline)" }}
          >
            <label className="inline-flex items-center gap-2 text-[12.5px] cursor-pointer">
              <input
                type="checkbox"
                checked={confirmed}
                disabled={!verification.approved || expired || !canSend}
                onChange={(e) => setConfirmed(e.target.checked)}
              />
              <span>
                Fund {activeTarget.title} from {chainDisplayName(quote.sourceChainId)} shielded pool
                to {shortShieldedAddress(quote.freshEphemeralAddress)}
              </span>
            </label>

            <button
              type="button"
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={!canConfirm}
              onClick={() => void handleExecute()}
            >
              {executing ? (
                <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Lock aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              <span>{executing ? "Funding…" : "Confirm 1-click AI funding"}</span>
            </button>
          </div>
        </section>
      )}

      {receipt && (
        <section
          role="status"
          className="cloak-card p-4 flex items-start gap-2.5 text-[12.5px]"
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
          <div className="space-y-0.5">
            <p className="font-semibold" style={{ color: "var(--status-green)" }}>
              Private AI funding submitted ({receipt.status})
            </p>
            <p className="font-mono-cloak text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              Ephemeral: {shortShieldedAddress(receipt.freshEphemeralAddress)} · Tx:{" "}
              {shortShieldedAddress(receipt.txHash)}
            </p>
          </div>
        </section>
      )}
    </div>
  );
}

function MetricBox({ label, value }: { label: string; value: string }) {
  return (
    <div className="px-3 py-2 space-y-0.5" style={{ borderColor: "var(--border-hairline)" }}>
      <dt className="text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>
        {label}
      </dt>
      <dd className="font-mono-cloak text-[12.5px] font-semibold tabular-nums">{value}</dd>
    </div>
  );
}
