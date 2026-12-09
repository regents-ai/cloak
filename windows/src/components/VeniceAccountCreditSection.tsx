import { useState } from "react";
import { AlertTriangle, ArrowUpRight, Clock, Coins, KeyRound, RefreshCw } from "lucide-react";
import { dollarsToCents, type VeniceCreditBalanceDto, type VeniceOnChainHoldingsDto } from "../types/cloak";
import { formatInt } from "../lib/format";
import { useAsyncAction, usePolling } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { Disclosure, StatusPill } from "./Controls";
import { MetricStrip, ShowMoreFooter, SubtlePanel } from "./primitives";

const WATCH_KEY = "cloak.veniceStakingWatchAddress";
const LINKS = [["https://venice.ai/token", "Stake VVV & DIEM"], ["https://venice.ai/settings/api", "Create API Key"], ["https://diem-calculator.venice.ai", "DIEM Calculator"]] as const;
const fmtDiem = (d: number) => !Number.isFinite(d) || d <= 0 ? "0 DIEM" : d < 0.0001 ? "<0.0001 DIEM" : `${d.toLocaleString(undefined, { maximumFractionDigits: d < 10 ? 4 : 2 })} DIEM`;
const fmtEpoch = (iso: string | null | undefined, now: number) => {
  const ts = iso ? Date.parse(iso) : NaN; if (!Number.isFinite(ts)) return null;
  const s = Math.floor((ts - now) / 1000); if (s <= 0) return "Refreshing soon";
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60);
  return h > 0 ? `Refreshes in ${h}h ${m}m` : `Refreshes in ${Math.max(1, m)}m`;
};
const fmtExpiry = (iso: string | null | undefined, now: number): { label: string; tone: "amber" | "red" | "neutral" } | null => {
  const ts = iso ? Date.parse(iso) : NaN; if (!Number.isFinite(ts)) return null;
  const days = (ts - now) / 86_400_000, d = new Date(ts).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  return days <= 0 ? { label: `Key expired ${d}`, tone: "red" } : days <= 1 ? { label: `Key expires within 24h (${d})`, tone: "red" } : days <= 7 ? { label: `Key expires in ${Math.ceil(days)}d (${d})`, tone: "amber" } : { label: `Key expires ${d}`, tone: "neutral" };
};

export function VeniceAccountCreditSection({ hasVeniceKey, canReachCloud, credit, refreshing, onRefresh }: {
  hasVeniceKey: boolean; canReachCloud: boolean; credit: VeniceCreditBalanceDto | null; refreshing: boolean; onRefresh: () => void;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now()), [openDisc, setOpenDisc] = useState<Record<string, boolean>>({}), [limitCount, setLimitCount] = useState(50);
  const [watchAddr, setWatchAddr] = useState(() => { try { return window.localStorage.getItem(WATCH_KEY) ?? ""; } catch { return ""; } });
  const [holdings, setHoldings] = useState<VeniceOnChainHoldingsDto | null>(null);
  const checkHoldings = useAsyncAction(async () => { const c = watchAddr.trim(); if (!c) throw new Error("Paste a Base 0x address to check read-only VVV / sVVV / DIEM balances."); setHoldings(await cloakIpc.getVeniceOnchainHoldings(c)); });
  usePolling(true, 60_000, () => setNowMs(Date.now()));
  const toggle = (k: string) => setOpenDisc((p) => ({ ...p, [k]: !p[k] }));
  const countdown = fmtEpoch(credit?.apiKeyNextEpochBegins, nowMs), expiry = fmtExpiry(credit?.apiKeyExpiration, nowMs), rateLimits = credit?.apiKeyRateLimits ?? [];

  return (
    <SubtlePanel className="rounded-[9px] p-3.5 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-[12.5px] font-semibold">Venice account credits (API key)</span>
          {credit?.apiKeyCanSpend === true && <StatusPill tone="green">Active</StatusPill>}
          {credit?.apiKeyCanSpend === false && <StatusPill tone="amber">No spendable credits</StatusPill>}
          {expiry && <StatusPill tone={expiry.tone} icon={expiry.tone !== "neutral" ? <AlertTriangle aria-hidden="true" className="h-3 w-3" /> : <KeyRound aria-hidden="true" className="h-3 w-3" />}>{expiry.label}</StatusPill>}
        </div>
        {hasVeniceKey && canReachCloud && <button type="button" disabled={refreshing} onClick={onRefresh} className="cloak-btn-secondary inline-flex items-center gap-1.5"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`} />{refreshing ? "Checking…" : "Refresh credits"}</button>}
      </div>
      {!hasVeniceKey ? <p className="text-[12px] leading-relaxed text-sec">Save a Venice API key above to use recurring daily DIEM credits ($1/day of API credit per staked DIEM) or USD account credits. Separate from the Base USDC x402 wallet below.</p>
        : credit?.apiKeyStop ? <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-warn">Couldn&apos;t read Venice API key credits: {credit.apiKeyStop}</p>
        : (
          <MetricStrip cols="grid-cols-1 sm:grid-cols-3" items={[
            { label: "Daily DIEM credit", value: credit?.apiKeyDiem != null ? fmtDiem(credit.apiKeyDiem) : "Not read", sub: <span className="inline-flex items-center gap-1"><Clock aria-hidden="true" className="h-3 w-3 shrink-0" />{countdown ?? (credit?.apiKeyDiem != null ? `≈ ${dollarsToCents(credit.apiKeyDiem)} daily capacity` : "Staked DIEM refreshes daily")}</span> },
            { label: "Account USD credits", value: credit?.apiKeyUsd != null ? dollarsToCents(credit.apiKeyUsd) : "Not read", sub: credit?.apiKeyBundledCredits != null ? `Includes ${dollarsToCents(credit.apiKeyBundledCredits)} bundled` : "Prepaid or bundled account USD" },
            { label: "Routing & status", value: credit?.viaTor ? "Over Tor" : "Direct HTTPS", sub: credit?.apiKeyCheckedAt && Number.isFinite(Date.parse(credit.apiKeyCheckedAt)) ? `Checked ${new Date(credit.apiKeyCheckedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}` : "Press Refresh credits to check" },
          ]} />
        )}
      {rateLimits.length > 0 && (
        <Disclosure title={`Model rate limits (${formatInt(rateLimits.length)})`} open={Boolean(openDisc.limits)} onToggle={() => toggle("limits")}>
          <div className="max-h-44 overflow-auto"><table className="w-full text-left text-[11.5px] tabular-nums"><thead><tr className="text-muted"><th className="py-1 pr-2 font-medium">Model</th><th className="py-1 px-2 font-medium">RPM</th><th className="py-1 px-2 font-medium">RPD</th><th className="py-1 pl-2 font-medium">TPM</th></tr></thead><tbody>{rateLimits.slice(0, limitCount).map((rl) => <tr key={rl.model} className="border-t border-hairline"><td className="py-1 pr-2 font-mono-cloak max-w-[260px] truncate" title={rl.model}>{rl.model}</td><td className="py-1 px-2">{rl.requestsPerMinute?.toLocaleString() ?? "—"}</td><td className="py-1 px-2">{rl.requestsPerDay?.toLocaleString() ?? "—"}</td><td className="py-1 pl-2">{rl.tokensPerMinute?.toLocaleString() ?? "—"}</td></tr>)}</tbody></table></div>
          <ShowMoreFooter shown={Math.min(limitCount, rateLimits.length)} total={rateLimits.length} onMore={() => setLimitCount((n) => n + 50)} />
        </Disclosure>
      )}
      <Disclosure title="How VVV, sVVV & DIEM credits work" open={Boolean(openDisc.info)} onToggle={() => toggle("info")}>
        <div className="space-y-2 text-[12px] text-sec">
          <p className="leading-relaxed">Stake <strong>VVV</strong> to obtain <strong>sVVV</strong>, lock sVVV to mint <strong>DIEM</strong>, and stake DIEM on Venice for recurring daily API inference credits ($1/day per staked DIEM, refreshed every epoch). Cloak consumes those credits automatically through a standard Venice API key — separate from the Base USDC x402 prepaid wallet.</p>
          <div className="flex flex-wrap gap-3 pt-0.5 text-[12px]">{LINKS.map(([href, label]) => <a key={href} href={href} target="_blank" rel="noreferrer" className="inline-flex items-center gap-0.5 font-medium underline-offset-2 hover:underline text-ink">{label}<ArrowUpRight aria-hidden="true" className="h-3 w-3" /></a>)}</div>
        </div>
      </Disclosure>
      <Disclosure title="On-chain Base holdings (VVV · sVVV · DIEM · read-only)" open={Boolean(openDisc.holdings)} onToggle={() => toggle("holdings")}>
        <div className="space-y-2.5">
          <p className="text-[11.5px] leading-relaxed text-sec">Read-only Base Mainnet ERC-20 balance check for any public address (no private key required). Kept strictly separate from Venice API daily DIEM credits above.</p>
          <div className="flex flex-wrap gap-2">
            <input type="text" value={watchAddr} placeholder="0x… public Base watch address" aria-label="Base watch address for VVV, sVVV, and DIEM" spellCheck={false} className="cloak-input font-mono-cloak flex-1 min-w-[220px]" onChange={(e) => { setWatchAddr(e.target.value); try { window.localStorage.setItem(WATCH_KEY, e.target.value); } catch { /* ignore */ } }} />
            <button type="button" disabled={checkHoldings.busy || !canReachCloud || !watchAddr.trim()} onClick={() => void checkHoldings.run()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Coins aria-hidden="true" className="h-3.5 w-3.5" />{checkHoldings.busy ? "Reading Base…" : "Check holdings"}</button>
          </div>
          {checkHoldings.error && <p role="alert" className="text-[12px] min-w-0 [overflow-wrap:anywhere] text-err">{checkHoldings.error}</p>}
          {holdings && <MetricStrip cols="grid-cols-1 sm:grid-cols-3" items={[{ label: "VVV (unstaked)", value: holdings.vvvFormatted }, { label: "sVVV (staked)", value: holdings.svvvFormatted }, { label: "DIEM (liquid token)", value: holdings.diemFormatted }]} />}
        </div>
      </Disclosure>
    </SubtlePanel>
  );
}
