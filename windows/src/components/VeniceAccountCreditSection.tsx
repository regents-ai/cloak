import { useEffect, useState } from "react";
import { AlertTriangle, ArrowUpRight, Clock, Coins, KeyRound, RefreshCw } from "lucide-react";
import { dollarsToCents, type VeniceCreditBalanceDto, type VeniceOnChainHoldingsDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Disclosure, StatusPill } from "./Controls";
import { MetricStrip, SubtlePanel } from "./primitives";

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
  return hours > 0 ? `Refreshes in ${hours}h ${mins}m` : `Refreshes in ${Math.max(1, mins)}m`;
}

function formatKeyExpiry(iso: string | null | undefined, nowMs: number): { label: string; tone: "green" | "amber" | "red" | "neutral" } | null {
  if (!iso) return null;
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return null;
  const days = (ts - nowMs) / 86_400_000;
  const d = new Date(ts).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  if (days <= 0) return { label: `Key expired ${d}`, tone: "red" };
  if (days <= 1) return { label: `Key expires within 24h (${d})`, tone: "red" };
  if (days <= 7) return { label: `Key expires in ${Math.ceil(days)}d (${d})`, tone: "amber" };
  return { label: `Key expires ${d}`, tone: "neutral" };
}

const VENICE_LINKS = [
  ["https://venice.ai/token", "Stake VVV & DIEM"],
  ["https://venice.ai/settings/api", "Create API Key"],
  ["https://diem-calculator.venice.ai", "DIEM Calculator"],
] as const;

export function VeniceAccountCreditSection({
  hasVeniceKey, canReachCloud, credit, refreshing, onRefresh,
}: {
  hasVeniceKey: boolean; canReachCloud: boolean; credit: VeniceCreditBalanceDto | null; refreshing: boolean; onRefresh: () => void;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [showLimits, setShowLimits] = useState(false);
  const [showHowItWorks, setShowHowItWorks] = useState(false);
  const [showHoldings, setShowHoldings] = useState(false);
  const [watchAddress, setWatchAddress] = useState(() => {
    try { return window.localStorage.getItem(WATCH_ADDRESS_STORAGE_KEY) ?? ""; } catch { return ""; }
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
    try { window.localStorage.setItem(WATCH_ADDRESS_STORAGE_KEY, next); } catch { /* ignore */ }
  };

  const handleCheckHoldings = async () => {
    const clean = watchAddress.trim();
    if (!clean) return setHoldingsError("Paste a Base 0x address to check read-only VVV / sVVV / DIEM balances.");
    setHoldingsBusy(true); setHoldingsError(null);
    try { setHoldings(await cloakIpc.getVeniceOnchainHoldings(clean)); }
    catch (err) { setHoldingsError(err instanceof Error ? err.message : String(err)); }
    finally { setHoldingsBusy(false); }
  };

  const countdown = formatEpochCountdown(credit?.apiKeyNextEpochBegins, nowMs);
  const expiry = formatKeyExpiry(credit?.apiKeyExpiration, nowMs);
  const rateLimits = credit?.apiKeyRateLimits ?? [];

  return (
    <SubtlePanel className="rounded-[9px] p-3.5 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-[12.5px] font-semibold">Venice account credits (API key)</span>
          {credit?.apiKeyCanSpend === true && <StatusPill tone="green">Active</StatusPill>}
          {credit?.apiKeyCanSpend === false && <StatusPill tone="amber">No spendable credits</StatusPill>}
          {expiry && (
            <StatusPill tone={expiry.tone} icon={expiry.tone === "amber" || expiry.tone === "red" ? <AlertTriangle aria-hidden="true" className="h-3 w-3" /> : <KeyRound aria-hidden="true" className="h-3 w-3" />}>
              {expiry.label}
            </StatusPill>
          )}
        </div>
        {hasVeniceKey && canReachCloud && (
          <button type="button" disabled={refreshing} onClick={onRefresh} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`} />
            {refreshing ? "Checking…" : "Refresh credits"}
          </button>
        )}
      </div>

      {!hasVeniceKey ? (
        <p className="text-[12px] leading-relaxed text-sec">
          Save a Venice API key above to use recurring daily DIEM credits ($1/day of API credit per staked DIEM) or USD account credits. Separate from the Base USDC x402 wallet below.
        </p>
      ) : credit?.apiKeyStop ? (
        <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-warn">Couldn&apos;t read Venice API key credits: {credit.apiKeyStop}</p>
      ) : (
        <MetricStrip cols="grid-cols-1 sm:grid-cols-3" items={[
          {
            label: "Daily DIEM credit",
            value: credit?.apiKeyDiem != null ? formatDiemAmount(credit.apiKeyDiem) : "Not read",
            sub: <span className="inline-flex items-center gap-1"><Clock aria-hidden="true" className="h-3 w-3 shrink-0" />{countdown ?? (credit?.apiKeyDiem != null ? `≈ ${dollarsToCents(credit.apiKeyDiem)} daily capacity` : "Staked DIEM refreshes daily")}</span>,
          },
          {
            label: "Account USD credits",
            value: credit?.apiKeyUsd != null ? dollarsToCents(credit.apiKeyUsd) : "Not read",
            sub: credit?.apiKeyBundledCredits != null ? `Includes ${dollarsToCents(credit.apiKeyBundledCredits)} bundled` : "Prepaid or bundled account USD",
          },
          {
            label: "Routing & status",
            value: credit?.viaTor ? "Over Tor" : "Direct HTTPS",
            sub: credit?.apiKeyCheckedAt && Number.isFinite(Date.parse(credit.apiKeyCheckedAt))
              ? `Checked ${new Date(credit.apiKeyCheckedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`
              : "Press Refresh credits to check",
          },
        ]} />
      )}

      {rateLimits.length > 0 && (
        <Disclosure title={`Model rate limits (${rateLimits.length})`} open={showLimits} onToggle={() => setShowLimits((v) => !v)}>
          <div className="max-h-44 overflow-auto">
            <table className="w-full text-left text-[11.5px] tabular-nums">
              <thead>
                <tr className="text-muted">
                  <th className="py-1 pr-2 font-medium">Model</th>
                  <th className="py-1 px-2 font-medium">RPM</th>
                  <th className="py-1 px-2 font-medium">RPD</th>
                  <th className="py-1 pl-2 font-medium">TPM</th>
                </tr>
              </thead>
              <tbody>
                {rateLimits.map((rl) => (
                  <tr key={rl.model} className="border-t border-hairline">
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

      <Disclosure title="How VVV, sVVV & DIEM credits work" open={showHowItWorks} onToggle={() => setShowHowItWorks((v) => !v)}>
        <div className="space-y-2 text-[12px] text-sec">
          <p className="leading-relaxed">
            Stake <strong>VVV</strong> to obtain <strong>sVVV</strong>, lock sVVV to mint <strong>DIEM</strong>, and stake DIEM on Venice for recurring daily API inference credits ($1/day per staked DIEM, refreshed every epoch). Cloak consumes those credits automatically through a standard Venice API key — separate from the Base USDC x402 prepaid wallet.
          </p>
          <div className="flex flex-wrap gap-3 pt-0.5 text-[12px]">
            {VENICE_LINKS.map(([href, label]) => (
              <a key={href} href={href} target="_blank" rel="noreferrer" className="inline-flex items-center gap-0.5 font-medium underline-offset-2 hover:underline text-ink">
                {label}<ArrowUpRight aria-hidden="true" className="h-3 w-3" />
              </a>
            ))}
          </div>
        </div>
      </Disclosure>

      <Disclosure title="On-chain Base holdings (VVV · sVVV · DIEM · read-only)" open={showHoldings} onToggle={() => setShowHoldings((v) => !v)}>
        <div className="space-y-2.5">
          <p className="text-[11.5px] leading-relaxed text-sec">
            Read-only Base Mainnet ERC-20 balance check for any public address (no private key required). Kept strictly separate from Venice API daily DIEM credits above.
          </p>
          <div className="flex flex-wrap gap-2">
            <input type="text" value={watchAddress} onChange={(e) => handleWatchChange(e.target.value)}
              placeholder="0x… public Base watch address" aria-label="Base watch address for VVV, sVVV, and DIEM" spellCheck={false}
              className="cloak-input font-mono-cloak flex-1 min-w-[220px]" />
            <button type="button" disabled={holdingsBusy || !canReachCloud || !watchAddress.trim()} onClick={() => void handleCheckHoldings()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5">
              <Coins aria-hidden="true" className="h-3.5 w-3.5" />{holdingsBusy ? "Reading Base…" : "Check holdings"}
            </button>
          </div>
          {holdingsError && <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-err">{holdingsError}</p>}
          {holdings && (
            <MetricStrip cols="grid-cols-1 sm:grid-cols-3" items={[
              { label: "VVV (unstaked)", value: holdings.vvvFormatted },
              { label: "sVVV (staked)", value: holdings.svvvFormatted },
              { label: "DIEM (liquid token)", value: holdings.diemFormatted },
            ]} />
          )}
        </div>
      </Disclosure>
    </SubtlePanel>
  );
}
