import { useEffect, useMemo, useState } from "react";
import { Info } from "lucide-react";
import { SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, MetricStrip, ProgressBar, SubtlePanel } from "./primitives";
import type { PoolStatsResponseDto, PoolTokenStatsDto } from "../types/shieldedWallet";
import { formatShieldedEntry } from "../lib/shieldedWallet";

export function PoolExplorerSection({
  title, data, loading, canSelectAmount, onlineAllowed, onRefresh, onSyncNow, onSelectAmount,
}: {
  title: string; data: PoolStatsResponseDto | null; loading: boolean; canSelectAmount: boolean; onlineAllowed: boolean;
  onRefresh: () => void; onSyncNow?: () => void; onSelectAmount?: (amountDecimal: string, symbol: string) => void;
}) {
  const tokenStats: PoolTokenStatsDto[] = data?.tokenStats ?? (data as { tokens?: PoolTokenStatsDto[] } | null)?.tokens ?? [];
  const [selectedSymbol, setSelectedSymbol] = useState<string>("");
  const [direction, setDirection] = useState<"deposits" | "exits">("deposits");

  useEffect(() => {
    if (tokenStats.length > 0 && !tokenStats.some((t) => t.tokenSymbol === selectedSymbol)) {
      setSelectedSymbol(tokenStats[0].tokenSymbol);
    }
  }, [tokenStats, selectedSymbol]);

  const activeToken = useMemo(() => tokenStats.find((t) => t.tokenSymbol === selectedSymbol) ?? tokenStats[0] ?? null, [tokenStats, selectedSymbol]);
  const maxRangeCount = useMemo(() => {
    if (!activeToken) return 1;
    return Math.max(1, ...activeToken.sizeRanges.map((r) => (direction === "deposits" ? r.depositCount : r.exitCount)));
  }, [activeToken, direction]);
  const topExact = useMemo(() => {
    if (!activeToken) return [];
    return [...activeToken.exactAmounts]
      .filter((a) => (direction === "deposits" ? a.depositCount : a.exitCount) > 0)
      .sort((a, b) => (direction === "deposits" ? b.depositCount - a.depositCount : b.exitCount - a.exitCount))
      .slice(0, 10);
  }, [activeToken, direction]);
  const maxExactCount = useMemo(() => Math.max(1, ...topExact.map((a) => (direction === "deposits" ? a.depositCount : a.exitCount))), [topExact, direction]);
  const maxBucketEvents = useMemo(() => Math.max(1, ...(data?.buckets ?? []).map((b) => b.depositCount + b.withdrawCount)), [data]);

  return (
    <section className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-[15px] font-semibold tracking-tight">{title}</h3>
            {data?.aspApprovedLeafCount !== undefined && data.aspApprovedLeafCount !== null && (
              <StatusPill tone="green">{data.aspApprovedLeafCount.toLocaleString()} ASP leaves</StatusPill>
            )}
          </div>
          <p className="text-[12px] tabular-nums text-sec">
            {data?.asOfBlock ? `As of block ${data.asOfBlock.toLocaleString()} · ${data.totalShieldedEvents.toLocaleString()} indexed events` : "Common deposit and exit amounts in the shielded pool"}
          </p>
        </div>
        <button type="button" className="cloak-btn-secondary" disabled={loading} onClick={onRefresh}>{loading ? "Refreshing…" : "Refresh"}</button>
      </div>

      {data?.isStale && (
        <AlertBanner tone="warn" role="status" actions={onlineAllowed && onSyncNow ? <button type="button" className="cloak-btn-secondary" onClick={onSyncNow}>Sync now</button> : undefined}>
          <p className="font-medium text-warn">{data.staleReason ?? "Pool statistics may be stale. Sync to fetch recent pool activity."}</p>
        </AlertBanner>
      )}
      <AlertBanner tone="neutral" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}>
        <p className="text-sec">{data?.disclaimer ?? "Event counts reflect shielded pool activity in each denomination, not distinct depositors. One participant or relayer can produce multiple events."}</p>
      </AlertBanner>

      {data?.status === "unavailable" ? (
        <SubtlePanel className="text-[12.5px] text-sec">{data.reason ?? "Pool statistics are unavailable right now."}</SubtlePanel>
      ) : activeToken ? (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Pool token">
              {tokenStats.map((t) => (
                <button key={t.tokenSymbol} type="button" aria-pressed={activeToken.tokenSymbol === t.tokenSymbol} onClick={() => setSelectedSymbol(t.tokenSymbol)}
                  className={`rounded-[6px] px-2.5 py-1 text-[12px] font-medium cursor-pointer transition-colors ${activeToken.tokenSymbol === t.tokenSymbol ? "bg-cta text-cta-text" : "bg-subtle border border-hairline text-sec"}`}>
                  {t.tokenSymbol}
                </button>
              ))}
            </div>
            <SegmentedControl<"deposits" | "exits"> ariaLabel="Pool direction" value={direction} onChange={setDirection}
              options={[{ value: "deposits", label: "Deposits" }, { value: "exits", label: "Exits" }]} />
          </div>

          <MetricStrip cols="grid-cols-2 sm:grid-cols-4" items={[
            { label: "Pool balance", value: `${activeToken.poolBalanceDecimal} ${activeToken.tokenSymbol}` },
            { label: "Deposits (24h / 30d)", value: `${activeToken.deposits24h.toLocaleString()} / ${activeToken.deposits30d.toLocaleString()}` },
            { label: "Exits (24h / 30d)", value: `${activeToken.exits24h.toLocaleString()} / ${activeToken.exits30d.toLocaleString()}` },
            { label: "Total activity", value: `${(activeToken.totalDeposits + activeToken.totalExits).toLocaleString()}` },
          ]} />

          {activeToken.trees.length > 0 && (
            <div className="space-y-1.5">
              <p className="text-[11.5px] font-medium text-sec">Merkle trees</p>
              <div className="grid gap-2 sm:grid-cols-3 lg:grid-cols-5">
                {activeToken.trees.map((tree) => (
                  <SubtlePanel key={tree.treeNumber} className="p-2.5 space-y-1.5">
                    <div className="flex items-center justify-between gap-1 text-[11.5px]">
                      <span className="font-semibold">#{tree.treeNumber}</span>
                      {tree.isCurrent ? <StatusPill tone="green">Current</StatusPill> : <span className="text-muted tabular-nums">{tree.fillPercent}%</span>}
                    </div>
                    <ProgressBar percent={tree.fillPercent} tone={tree.isCurrent ? "ok" : "cta"} height="h-1.5" />
                    <p className="text-[11px] tabular-nums text-sec">{tree.depositCount.toLocaleString()} deposits</p>
                  </SubtlePanel>
                ))}
              </div>
            </div>
          )}

          {activeToken.sizeRanges.length > 0 && (
            <div className="space-y-2">
              <p className="text-[12px] font-medium text-sec">{direction === "deposits" ? "Deposit" : "Exit"} size distribution ({activeToken.tokenSymbol})</p>
              <div className="space-y-1.5">
                {activeToken.sizeRanges.map((r) => {
                  const count = direction === "deposits" ? r.depositCount : r.exitCount;
                  return (
                    <div key={`${r.minDecimal}-${r.maxDecimal}`} className="grid grid-cols-[120px_1fr_64px] items-center gap-3 text-[12px]">
                      <span className="font-mono-cloak tabular-nums text-sec truncate">{r.minDecimal}–{r.maxDecimal}</span>
                      <ProgressBar percent={count > 0 ? Math.max(4, Math.round((count / maxRangeCount) * 100)) : 0} tone="cta" height="h-2" />
                      <span className="text-right font-medium tabular-nums">{count.toLocaleString()}</span>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {topExact.length > 0 && (
            <div className="space-y-2">
              <div className="flex items-center justify-between gap-2">
                <p className="text-[12px] font-medium text-sec">Common exact {activeToken.tokenSymbol} {direction}</p>
                {canSelectAmount && onSelectAmount && <span className="text-[11px] text-muted">Click an amount to pre-fill Deposit</span>}
              </div>
              <div className="space-y-1.5">
                {topExact.map((ex) => {
                  const count = direction === "deposits" ? ex.depositCount : ex.exitCount;
                  const count30d = direction === "deposits" ? ex.depositCount30d : ex.exitCount30d;
                  const clickable = canSelectAmount && onlineAllowed && Boolean(onSelectAmount);
                  return (
                    <button key={ex.amountDecimal} type="button" disabled={!clickable}
                      onClick={() => clickable && onSelectAmount?.(ex.amountDecimal, activeToken.tokenSymbol)}
                      className={`grid w-full grid-cols-[110px_1fr_110px] items-center gap-3 rounded-[6px] px-2.5 py-1.5 text-left text-[12px] transition-colors ${clickable ? "hover:bg-hover cursor-pointer" : "cursor-default"}`}>
                      <span className="font-mono-cloak font-semibold tabular-nums">{ex.amountDecimal} {activeToken.tokenSymbol}</span>
                      <ProgressBar percent={Math.max(4, Math.round((count / maxExactCount) * 100))} tone="cta" height="h-2" />
                      <span className="text-right tabular-nums text-sec">{count.toLocaleString()} <span className="text-muted">({count30d} 30d)</span></span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      ) : !data || data.buckets.length === 0 ? (
        <p className="text-[13px] py-4 text-sec">No pool activity indexed for this network yet. Sync first to populate pool denominations.</p>
      ) : (
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-[12.5px]">
            <thead><tr className="border-b border-hairline text-sec"><th className="py-2 pr-3 font-medium">Bucket</th><th className="py-2 px-3 font-medium">Activity volume</th><th className="py-2 px-3 font-medium text-right">Deposits</th><th className="py-2 px-3 font-medium text-right">Exits</th><th className="py-2 px-3 font-medium text-right">24h</th>{canSelectAmount && onSelectAmount && <th className="py-2 pl-3 font-medium text-right">Action</th>}</tr></thead>
            <tbody>
              {data.buckets.map((b) => (
                <tr key={`${b.symbol}-${b.amountUnits}`} className="border-b border-hairline">
                  <td className="py-2.5 pr-3 font-semibold tabular-nums">{b.label}</td>
                  <td className="py-2.5 px-3 min-w-[140px]"><ProgressBar percent={Math.max(4, Math.round(((b.depositCount + b.withdrawCount) / maxBucketEvents) * 100))} tone="cta" height="h-2" /></td>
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
    </section>
  );
}
