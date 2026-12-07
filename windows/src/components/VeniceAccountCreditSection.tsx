import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Clock,
  Coins,
  KeyRound,
  RefreshCw,
} from "lucide-react";
import {
  dollarsToCents,
  type VeniceCreditBalanceDto,
  type VeniceOnChainHoldingsDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Disclosure, StatusPill } from "./Controls";

const WATCH_ADDRESS_STORAGE_KEY = "cloak.veniceStakingWatchAddress";

function formatDiemAmount(diem: number): string {
  if (!Number.isFinite(diem) || diem <= 0) return "0 DIEM";
  if (diem < 0.0001) return "<0.0001 DIEM";
  return `${diem.toFixed(diem < 10 ? 4 : 2).replace(/\.?0+$/, "")} DIEM`;
}

function formatEpochCountdown(iso: string | null | undefined, nowMs: number): string | null {
  if (!iso) return null;
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return null;
  const diffSec = Math.floor((ts - nowMs) / 1000);
  if (diffSec <= 0) return "Refreshing soon";
  const hours = Math.floor(diffSec / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  if (hours > 0) return `Refreshes in ${hours}h ${mins}m`;
  return `Refreshes in ${Math.max(1, mins)}m`;
}

function formatKeyExpiry(iso: string | null | undefined, nowMs: number): {
  label: string;
  tone: "green" | "amber" | "red" | "neutral";
} | null {
  if (!iso) return null;
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return null;
  const days = (ts - nowMs) / 86_400_000;
  const formattedDate = new Date(ts).toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
  if (days <= 0) {
    return { label: `Key expired ${formattedDate}`, tone: "red" };
  }
  if (days <= 1) {
    return { label: `Key expires within 24h (${formattedDate})`, tone: "red" };
  }
  if (days <= 7) {
    return {
      label: `Key expires in ${Math.ceil(days)}d (${formattedDate})`,
      tone: "amber",
    };
  }
  return { label: `Key expires ${formattedDate}`, tone: "neutral" };
}

export function VeniceAccountCreditSection({
  hasVeniceKey,
  canReachCloud,
  credit,
  refreshing,
  onRefresh,
}: {
  hasVeniceKey: boolean;
  canReachCloud: boolean;
  credit: VeniceCreditBalanceDto | null;
  refreshing: boolean;
  onRefresh: () => void;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [showLimits, setShowLimits] = useState(false);
  const [showHowItWorks, setShowHowItWorks] = useState(false);
  const [showHoldings, setShowHoldings] = useState(false);
  const [watchAddress, setWatchAddress] = useState(() => {
    try {
      return window.localStorage.getItem(WATCH_ADDRESS_STORAGE_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const [holdings, setHoldings] = useState<VeniceOnChainHoldingsDto | null>(null);
  const [holdingsBusy, setHoldingsBusy] = useState(false);
  const [holdingsError, setHoldingsError] = useState<string | null>(null);

  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);

  const handleWatchChange = (next: string) => {
    setWatchAddress(next);
    try {
      window.localStorage.setItem(WATCH_ADDRESS_STORAGE_KEY, next);
    } catch {
      // Ignore storage failures in restricted webviews.
    }
  };

  const handleCheckHoldings = async () => {
    const clean = watchAddress.trim();
    if (!clean) {
      setHoldingsError("Paste a Base 0x address to check read-only VVV / sVVV / DIEM balances.");
      return;
    }
    setHoldingsBusy(true);
    setHoldingsError(null);
    try {
      const res = await cloakIpc.getVeniceOnchainHoldings(clean);
      setHoldings(res);
    } catch (err) {
      setHoldingsError(err instanceof Error ? err.message : String(err));
    } finally {
      setHoldingsBusy(false);
    }
  };

  const countdown = formatEpochCountdown(credit?.apiKeyNextEpochBegins, nowMs);
  const expiry = formatKeyExpiry(credit?.apiKeyExpiration, nowMs);
  const rateLimits = credit?.apiKeyRateLimits ?? [];

  return (
    <div
      className="rounded-[9px] p-3.5 space-y-3"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-[12.5px] font-semibold">
            Venice account credits (API key)
          </span>
          {credit?.apiKeyCanSpend === true && (
            <StatusPill tone="green">Active</StatusPill>
          )}
          {credit?.apiKeyCanSpend === false && (
            <StatusPill tone="amber">No spendable credits</StatusPill>
          )}
          {expiry && (
            <StatusPill
              tone={expiry.tone}
              icon={
                expiry.tone === "amber" || expiry.tone === "red" ? (
                  <AlertTriangle aria-hidden="true" className="h-3 w-3" />
                ) : (
                  <KeyRound aria-hidden="true" className="h-3 w-3" />
                )
              }
            >
              {expiry.label}
            </StatusPill>
          )}
        </div>
        {hasVeniceKey && canReachCloud && (
          <button
            type="button"
            disabled={refreshing}
            onClick={onRefresh}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <RefreshCw
              aria-hidden="true"
              className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`}
            />
            {refreshing ? "Checking…" : "Refresh credits"}
          </button>
        )}
      </div>

      {!hasVeniceKey ? (
        <p className="text-[12px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
          Save a Venice API key above to use recurring daily DIEM credits ($1/day of API credit per staked DIEM) or USD account credits. Separate from the Base USDC x402 wallet below.
        </p>
      ) : credit?.apiKeyStop ? (
        <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere]" style={{ color: "var(--status-amber)" }}>
          Couldn&apos;t read Venice API key credits: {credit.apiKeyStop}
        </p>
      ) : (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-3 tabular-nums">
          <div
            className="rounded-[7px] px-3 py-2"
            style={{
              background: "var(--bg-card)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
              Daily DIEM credit
            </p>
            <p className="mt-0.5 text-[14px] font-semibold">
              {credit?.apiKeyDiem != null ? formatDiemAmount(credit.apiKeyDiem) : "Not read"}
            </p>
            <p className="mt-0.5 text-[11px] flex items-center gap-1" style={{ color: "var(--text-secondary)" }}>
              <Clock aria-hidden="true" className="h-3 w-3 shrink-0" />
              {countdown ?? (credit?.apiKeyDiem != null ? `≈ ${dollarsToCents(credit.apiKeyDiem)} daily capacity` : "Staked DIEM refreshes daily")}
            </p>
          </div>

          <div
            className="rounded-[7px] px-3 py-2"
            style={{
              background: "var(--bg-card)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
              Account USD credits
            </p>
            <p className="mt-0.5 text-[14px] font-semibold">
              {credit?.apiKeyUsd != null ? dollarsToCents(credit.apiKeyUsd) : "Not read"}
            </p>
            <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
              {credit?.apiKeyBundledCredits != null
                ? `Includes ${dollarsToCents(credit.apiKeyBundledCredits)} bundled`
                : "Prepaid or bundled account USD"}
            </p>
          </div>

          <div
            className="rounded-[7px] px-3 py-2"
            style={{
              background: "var(--bg-card)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
              Routing &amp; status
            </p>
            <p className="mt-0.5 text-[13px] font-semibold">
              {credit?.viaTor ? "Over Tor" : "Direct HTTPS"}
            </p>
            <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
              {credit?.apiKeyCheckedAt && Number.isFinite(Date.parse(credit.apiKeyCheckedAt))
                ? `Checked ${new Date(credit.apiKeyCheckedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`
                : "Press Refresh credits to check"}
            </p>
          </div>
        </div>
      )}

      {rateLimits.length > 0 && (
        <Disclosure
          title={`Model rate limits (${rateLimits.length})`}
          open={showLimits}
          onToggle={() => setShowLimits((v) => !v)}
        >
          <div className="max-h-44 overflow-auto">
            <table className="w-full text-left text-[11.5px] tabular-nums">
              <thead>
                <tr style={{ color: "var(--text-muted)" }}>
                  <th className="py-1 pr-2 font-medium">Model</th>
                  <th className="py-1 px-2 font-medium">RPM</th>
                  <th className="py-1 px-2 font-medium">RPD</th>
                  <th className="py-1 pl-2 font-medium">TPM</th>
                </tr>
              </thead>
              <tbody>
                {rateLimits.map((rl) => (
                  <tr
                    key={rl.model}
                    style={{ borderTop: "1px solid var(--border-hairline)" }}
                  >
                    <td className="py-1 pr-2 font-mono-cloak">{rl.model}</td>
                    <td className="py-1 px-2">{rl.requestsPerMinute?.toLocaleString() ?? "—"}</td>
                    <td className="py-1 px-2">{rl.requestsPerDay?.toLocaleString() ?? "—"}</td>
                    <td className="py-1 pl-2">{rl.tokensPerMinute?.toLocaleString() ?? "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Disclosure>
      )}

      <Disclosure
        title="How VVV, sVVV & DIEM credits work"
        open={showHowItWorks}
        onToggle={() => setShowHowItWorks((v) => !v)}
      >
        <div className="space-y-2 text-[12px]" style={{ color: "var(--text-secondary)" }}>
          <p className="leading-relaxed">
            Stake <strong>VVV</strong> to obtain <strong>sVVV</strong>, lock sVVV to mint <strong>DIEM</strong>, and stake DIEM on Venice for recurring daily API inference credits ($1/day per staked DIEM, refreshed every epoch). Cloak consumes those credits automatically through a standard Venice API key — separate from the Base USDC x402 prepaid wallet.
          </p>
          <div className="flex flex-wrap gap-3 pt-0.5 text-[12px]">
            <a
              href="https://venice.ai/token"
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-0.5 font-medium underline-offset-2 hover:underline"
              style={{ color: "var(--text-primary)" }}
            >
              Stake VVV &amp; DIEM
              <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
            </a>
            <a
              href="https://venice.ai/settings/api"
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-0.5 font-medium underline-offset-2 hover:underline"
              style={{ color: "var(--text-primary)" }}
            >
              Create API Key
              <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
            </a>
            <a
              href="https://diem-calculator.venice.ai"
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-0.5 font-medium underline-offset-2 hover:underline"
              style={{ color: "var(--text-primary)" }}
            >
              DIEM Calculator
              <ArrowUpRight aria-hidden="true" className="h-3 w-3" />
            </a>
          </div>
        </div>
      </Disclosure>

      <Disclosure
        title="On-chain Base holdings (VVV · sVVV · DIEM · read-only)"
        open={showHoldings}
        onToggle={() => setShowHoldings((v) => !v)}
      >
        <div className="space-y-2.5">
          <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            Read-only Base Mainnet ERC-20 balance check for any public address (no private key required). Kept strictly separate from Venice API daily DIEM credits above.
          </p>
          <div className="flex flex-wrap gap-2">
            <input
              type="text"
              value={watchAddress}
              onChange={(e) => handleWatchChange(e.target.value)}
              placeholder="0x… public Base watch address"
              aria-label="Base watch address for VVV, sVVV, and DIEM"
              spellCheck={false}
              className="cloak-input font-mono-cloak flex-1 min-w-[220px]"
            />
            <button
              type="button"
              disabled={holdingsBusy || !canReachCloud || !watchAddress.trim()}
              onClick={() => void handleCheckHoldings()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Coins aria-hidden="true" className="h-3.5 w-3.5" />
              {holdingsBusy ? "Reading Base…" : "Check holdings"}
            </button>
          </div>

          {holdingsError && (
            <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere]" style={{ color: "var(--status-red)" }}>
              {holdingsError}
            </p>
          )}

          {holdings && (
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3 tabular-nums">
              {[
                { label: "VVV (unstaked)", value: holdings.vvvFormatted },
                { label: "sVVV (staked)", value: holdings.svvvFormatted },
                { label: "DIEM (liquid token)", value: holdings.diemFormatted },
              ].map((item) => (
                <div
                  key={item.label}
                  className="rounded-[7px] px-2.5 py-2"
                  style={{
                    background: "var(--bg-card)",
                    border: "1px solid var(--border-hairline)",
                  }}
                >
                  <p className="text-[10.5px]" style={{ color: "var(--text-muted)" }}>
                    {item.label}
                  </p>
                  <p className="mt-0.5 text-[13px] font-semibold">{item.value}</p>
                </div>
              ))}
            </div>
          )}
        </div>
      </Disclosure>
    </div>
  );
}
