import { useEffect, useMemo, useState } from "react";
import { Info } from "lucide-react";
import { SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, MetricStrip, ProgressBar, SectionCard, SubtlePanel } from "./primitives";
import type { PoolStatsResponseDto, PoolTokenStatsDto } from "../types/shieldedWallet";
import { formatInt } from "../lib/format";
import { plural } from "../lib/ipc";
import { formatShieldedEntry } from "../lib/shieldedWallet";

const pct = (n: number, max: number) => (n > 0 ? Math.max(4, Math.round((n / max) * 100)) : 0);

export function PoolExplorerSection({
  title, data, loading, canSelectAmount, onlineAllowed, onRefresh, onSyncNow, onSelectAmount,
}: {
  title: string; data: PoolStatsResponseDto | null; loading: boolean; canSelectAmount: boolean; onlineAllowed: boolean;
  onRefresh: () => void; onSyncNow?: () => void; onSelectAmount?: (amountDecimal: string, symbol: string) => void;
}) {
  const tokenStats: PoolTokenStatsDto[] = data?.tokenStats ?? (data as { tokens?: PoolTokenStatsDto[] } | null)?.tokens ?? [];
  const [sym, setSym] = useState(""), [dir, setDir] = useState<"deposits" | "exits">("deposits");
  useEffect(() => { if (tokenStats.length && !tokenStats.some((t) => t.tokenSymbol === sym)) setSym(tokenStats[0].tokenSymbol); }, [tokenStats, sym]);

  const active = useMemo(() => tokenStats.find((t) => t.tokenSymbol === sym) ?? tokenStats[0] ?? null, [tokenStats, sym]);
  const countOf = (r: { depositCount: number; exitCount: number }) => (dir === "deposits" ? r.depositCount : r.exitCount);
  const maxRange = useMemo(() => Math.max(1, ...(active?.sizeRanges.map(countOf) ?? [])), [active, dir]);
  const topExact = useMemo(() => [...(active?.exactAmounts ?? [])].filter((a) => countOf(a) > 0).sort((a, b) => countOf(b) - countOf(a)).slice(0, 10), [active, dir]);
  const maxExact = useMemo(() => Math.max(1, ...topExact.map(countOf)), [topExact, dir]);
  const maxBucket = useMemo(() => Math.max(1, ...(data?.buckets ?? []).map((b) => b.depositCount + b.withdrawCount)), [data]);
  const clickable = canSelectAmount && onlineAllowed && Boolean(onSelectAmount);

  return (
    <SectionCard title={title} className="p-5 space-y-4"
      badge={data?.aspApprovedLeafCount != null ? <StatusPill tone="green">{plural(data.aspApprovedLeafCount, "ASP leaf", "ASP leaves")}</StatusPill> : undefined}
      subtitle={data?.asOfBlock ? `As of block ${formatInt(data.asOfBlock)} · ${plural(data.totalShieldedEvents, "indexed event", "indexed events")}` : "Common deposit and exit amounts in the shielded pool"}
      actions={<button type="button" className="cloak-btn-secondary" disabled={loading} onClick={onRefresh}>{loading ? "Refreshing…" : "Refresh"}</button>}>
      {data?.isStale && <AlertBanner tone="warn" role="status" actions={onlineAllowed && onSyncNow ? <button type="button" className="cloak-btn-secondary" onClick={onSyncNow}>Sync now</button> : undefined}><p className="font-medium text-warn">{data.staleReason ?? "Pool statistics may be stale. Sync to fetch recent pool activity."}</p></AlertBanner>}
      <AlertBanner tone="neutral" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}><p className="text-sec">{data?.disclaimer ?? "Event counts reflect shielded pool activity in each denomination, not distinct depositors. One participant or relayer can produce multiple events."}</p></AlertBanner>

      {data?.status === "unavailable" ? <SubtlePanel className="text-[12.5px] text-sec">{data.reason ?? "Pool statistics are unavailable right now."}</SubtlePanel> : active ? (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Pool token">
              {tokenStats.map((t) => <button key={t.tokenSymbol} type="button" aria-pressed={active.tokenSymbol === t.tokenSymbol} onClick={() => setSym(t.tokenSymbol)} className={`rounded-[6px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors ${active.tokenSymbol === t.tokenSymbol ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-sec"}`}>{t.tokenSymbol}</button>)}
            </div>
            <SegmentedControl<"deposits" | "exits"> ariaLabel="Pool direction" value={dir} onChange={setDir} options={[{ value: "deposits", label: "Deposits" }, { value: "exits", label: "Exits" }]} />
          </div>
          <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
            { label: "Pool balance", value: `${active.poolBalanceDecimal} ${active.tokenSymbol}` },
            { label: "Deposits (24h / 30d)", value: `${active.deposits24h.toLocaleString()} / ${active.deposits30d.toLocaleString()}` },
            { label: "Exits (24h / 30d)", value: `${active.exits24h.toLocaleString()} / ${active.exits30d.toLocaleString()}` },
            { label: "Total activity", value: (active.totalDeposits + active.totalExits).toLocaleString() },
          ]} />
          {active.trees.length > 0 && (
            <div className="space-y-1.5">
              <p className="text-[11.5px] font-medium text-sec">Merkle trees</p>
              <div className="grid gap-2 sm:grid-cols-3 lg:grid-cols-5">
                {active.trees.map((t) => {
                  const fillPct = Number.isFinite(t.fillPercent) ? Math.max(0, Math.min(100, t.fillPercent)) : 0;
                  return (
                    <SubtlePanel key={t.treeNumber} className="p-2.5 space-y-1.5">
                      <div className="flex items-center justify-between gap-1 text-[11.5px]"><span className="font-semibold">#{t.treeNumber}</span>{t.isCurrent ? <StatusPill tone="green">Current</StatusPill> : <span className="text-muted tabular-nums">{fillPct.toFixed(1)}%</span>}</div>
                      <ProgressBar percent={fillPct} tone={t.isCurrent ? "ok" : "cta"} height="h-1.5" />
                      <p className="text-[11px] tabular-nums text-sec">{plural(t.depositCount, "deposit", "deposits")}</p>
                    </SubtlePanel>
                  );
                })}
              </div>
            </div>
          )}
          {active.sizeRanges.length > 0 && (
            <div className="space-y-1.5">
              <p className="text-[12px] font-medium text-sec">{dir === "deposits" ? "Deposit" : "Exit"} size distribution ({active.tokenSymbol})</p>
              {active.sizeRanges.map((r) => {
                const rangeLabel = `${r.minDecimal}–${r.maxDecimal}`;
                return (
                  <div key={`${r.minDecimal}-${r.maxDecimal}`} className="grid grid-cols-[minmax(0,1fr)_auto] sm:grid-cols-[minmax(96px,120px)_1fr_auto] items-center gap-x-3 gap-y-1 text-[12px]">
                    <span className="font-mono-cloak tabular-nums text-sec truncate" title={rangeLabel}>{rangeLabel}</span>
                    <ProgressBar percent={pct(countOf(r), maxRange)} tone="cta" height="h-2" className="col-span-2 order-last sm:col-span-1 sm:order-none" />
                    <span className="text-right font-medium tabular-nums whitespace-nowrap">{formatInt(countOf(r))}</span>
                  </div>
                );
              })}
            </div>
          )}
          {topExact.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between gap-2"><p className="text-[12px] font-medium text-sec">Common exact {active.tokenSymbol} {dir}</p>{canSelectAmount && onSelectAmount && <span className="text-[11px] text-muted">Click an amount to pre-fill Deposit</span>}</div>
              {topExact.map((ex) => {
                const c = countOf(ex), c30 = dir === "deposits" ? ex.depositCount30d : ex.exitCount30d, amtLabel = `${ex.amountDecimal} ${active.tokenSymbol}`;
                return (
                  <button key={ex.amountDecimal} type="button" disabled={!clickable} onClick={() => clickable && onSelectAmount?.(ex.amountDecimal, active.tokenSymbol)}
                    className={`grid w-full grid-cols-[minmax(0,1fr)_auto] sm:grid-cols-[minmax(96px,120px)_1fr_auto] items-center gap-x-3 gap-y-1 rounded-[6px] px-2.5 py-1.5 text-left text-[12px] transition-colors ${clickable ? "hover:bg-hover cursor-pointer" : "cursor-default"}`}>
                    <span className="font-mono-cloak font-semibold tabular-nums truncate" title={amtLabel}>{amtLabel}</span>
                    <ProgressBar percent={pct(c, maxExact)} tone="cta" height="h-2" className="col-span-2 order-last sm:col-span-1 sm:order-none" />
                    <span className="text-right tabular-nums whitespace-nowrap text-sec">{formatInt(c)} <span className="text-muted">({formatInt(c30)} 30d)</span></span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      ) : !data?.buckets.length ? <p className="text-[13px] py-4 text-sec">No pool activity indexed for this network yet. Sync first to populate pool denominations.</p> : (
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-[12.5px]">
            <thead><tr className="border-b border-hairline text-sec"><th className="py-2 pr-3 font-medium">Bucket</th><th className="py-2 px-3 font-medium">Activity volume</th><th className="py-2 px-3 font-medium text-right">Deposits</th><th className="py-2 px-3 font-medium text-right">Exits</th><th className="py-2 px-3 font-medium text-right">24h</th>{canSelectAmount && onSelectAmount && <th className="py-2 pl-3 font-medium text-right">Action</th>}</tr></thead>
            <tbody>
              {data.buckets.map((b) => (
                <tr key={`${b.symbol}-${b.amountUnits}`} className="border-b border-hairline">
                  <td className="py-2.5 pr-3 font-semibold tabular-nums">{b.label}</td>
                  <td className="py-2.5 px-3 min-w-[140px]"><ProgressBar percent={pct(b.depositCount + b.withdrawCount, maxBucket)} tone="cta" height="h-2" /></td>
                  <td className="py-2.5 px-3 text-right tabular-nums">{b.depositCount.toLocaleString()}</td>
                  <td className="py-2.5 px-3 text-right tabular-nums">{b.withdrawCount.toLocaleString()}</td>
                  <td className="py-2.5 px-3 text-right tabular-nums text-sec">{b.recent24hCount.toLocaleString()}</td>
                  {canSelectAmount && onSelectAmount && <td className="py-2.5 pl-3 text-right"><button type="button" className="cloak-btn-secondary" disabled={!onlineAllowed} onClick={() => onSelectAmount(formatShieldedEntry(b.amountUnits, b.decimals), b.symbol)}>Use</button></td>}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </SectionCard>
  );
}
