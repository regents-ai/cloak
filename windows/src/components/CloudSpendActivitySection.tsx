import { useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { formatMicroUsd, type CloudSpendSummaryDto, type SpendReceiptDto } from "../types/cloak";
import { cloakIpc, plural } from "../lib/ipc";
import { formatDateTime, formatInt } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { SegmentedControl, StatusPill } from "./Controls";
import { MetricStrip, ProgressBar, SectionCard, ShowMoreFooter } from "./primitives";

type Timeframe = "today" | "7d" | "30d" | "all";
type ProviderFilter = "all" | "venice" | "surplus" | "boundless" | "near" | "zkapi";
const fmtDiem = (m: number) => (!Number.isFinite(m) || m <= 0 ? "0 DIEM" : `${(m / 1_000_000).toLocaleString(undefined, { minimumFractionDigits: 4, maximumFractionDigits: 4 })} DIEM`);
const providerTitle = (raw: string) => { const l = raw.toLowerCase(); return l.includes("venice") ? "Venice" : l.includes("surplus") ? "Surplus" : l.includes("boundless") || l.includes("tempo") ? "Boundless" : l.includes("near") ? "NEAR AI" : l.includes("zkapi") ? "zkAPI" : raw; };

export function CloudSpendActivitySection({ recentReceipts, onAnnounce }: { recentReceipts: SpendReceiptDto[]; onAnnounce: (msg: string) => void }) {
  const [timeframe, setTimeframe] = useState<Timeframe>("30d"), [provider, setProvider] = useState<ProviderFilter>("all"), [receiptLimit, setReceiptLimit] = useState(8);
  const [summary, setSummary] = useState<CloudSpendSummaryDto | null>(null), [exportNote, setExportNote] = useState<string | null>(null);
  const loadAct = useAsyncAction(async () => setSummary(await cloakIpc.getCloudSpendSummary(timeframe, provider)));
  const exportAct = useAsyncAction(async (fmt: "csv" | "json") => {
    setExportNote(null);
    const res = await cloakIpc.exportCloudSpendReport(fmt, timeframe, provider);
    if (res) { const msg = `Exported ${plural(res.entryCount, "entry", "entries")} to ${res.fileName} (owner-only, zero prompts or keys).`; setExportNote(msg); onAnnounce(msg); }
  });
  useEffect(() => { void loadAct.run(); }, [timeframe, provider, recentReceipts.length, loadAct.run]);

  const breakdowns = summary?.providerBreakdowns ?? [];
  const receipts = recentReceipts.filter((r) => provider === "all" || (provider === "boundless" ? `${r.provider ?? ""} ${r.service} ${r.railLabel ?? ""}`.toLowerCase().match(/boundless|tempo/) !== null : `${r.provider ?? ""} ${r.service} ${r.railLabel ?? ""}`.toLowerCase().includes(provider)));

  return (
    <SectionCard headingId="cloud-spend-activity-heading" title="Cloud Spend & Activity" className="p-5 space-y-4"
      subtitle="Strictly separates Venice DIEM daily credits, account USD credits, wallet stablecoins, zkAPI ETH, and unresolved holds."
      actions={<>
        <button type="button" disabled={loadAct.busy} onClick={() => void loadAct.run()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loadAct.busy ? "animate-spin" : ""}`} />Refresh</button>
        {(["csv", "json"] as const).map((fmt) => <button key={fmt} type="button" disabled={exportAct.busy} onClick={() => void exportAct.run(fmt)} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Download aria-hidden="true" className="h-3.5 w-3.5" />Export {fmt.toUpperCase()}</button>)}
      </>}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="w-[260px] max-w-full"><SegmentedControl<Timeframe> ariaLabel="Spend activity timeframe" value={timeframe} onChange={setTimeframe} options={[{ value: "today", label: "Today" }, { value: "7d", label: "7d" }, { value: "30d", label: "30d" }, { value: "all", label: "All" }]} /></div>
        <div className="w-[430px] max-w-full"><SegmentedControl<ProviderFilter> ariaLabel="Spend activity provider filter" value={provider} onChange={(next) => { setProvider(next); setReceiptLimit(8); }} options={[{ value: "all", label: "All" }, { value: "venice", label: "Venice" }, { value: "surplus", label: "Surplus" }, { value: "boundless", label: "Boundless" }, { value: "near", label: "NEAR" }, { value: "zkapi", label: "zkAPI" }]} /></div>
      </div>
      <MetricStrip cols="grid-cols-1 sm:grid-cols-2 lg:grid-cols-4" items={[
        { label: "Venice DIEM credits", value: summary ? fmtDiem(summary.diemCreditsMicroUsd) : (loadAct.error ? "Unknown" : "—"), sub: summary ? `≈ ${formatMicroUsd(summary.diemCreditsMicroUsd)} compute value` : (loadAct.error ? "Balance unavailable" : "Loading…") },
        { label: "Account USD credits", value: summary ? formatMicroUsd(summary.accountCreditsUsdMicroUsd) : (loadAct.error ? "Unknown" : "—"), sub: "Venice / NEAR account billing" },
        { label: "Wallet stablecoins", value: summary ? formatMicroUsd(summary.walletStablecoinMicroUsd) : (loadAct.error ? "Unknown" : "—"), sub: "Base USDC · Tempo USDC.e" },
        { label: "Unresolved / Unknown", value: summary ? (summary.unresolvedCount ? `${formatInt(summary.unresolvedCount)} unresolved` : "None") : (loadAct.error ? "Unknown" : "—"), sub: summary ? `${formatInt(summary.reportedCount)} reported · ${formatInt(summary.estimatedCount)} estimated` : "Never miscounted as settled" },
      ]} />
      {loadAct.error && <p role="alert" className="text-[12px] text-warn">Couldn&apos;t load spend summary: {loadAct.error}</p>}
      {breakdowns.length > 0 && (
        <div className="space-y-2">
          <p className="text-[12px] font-medium text-sec">Breakdown by provider</p>
          {breakdowns.map((p) => {
            const name = p.providerName || providerTitle(p.providerId);
            const pct = Number.isFinite(p.shareOfCompute) ? Math.max(0, Math.min(100, Math.round(p.shareOfCompute * 100))) : 0;
            return (
              <div key={p.providerId} className="space-y-1">
                <div className="flex items-center justify-between gap-2 text-[12px] tabular-nums"><span className="min-w-0 truncate font-medium" title={name}>{name} ({formatInt(p.requestCount)})</span><span className="shrink-0 text-sec">{p.diemMicroUsd > 0 ? `${fmtDiem(p.diemMicroUsd)} · ` : ""}{formatMicroUsd(p.totalComputeMicroUsd)}{p.unresolvedCount > 0 ? ` (+${formatInt(p.unresolvedCount)} unresolved)` : ""}</span></div>
                <ProgressBar percent={pct} tone="cta" height="h-1.5" />
              </div>
            );
          })}
        </div>
      )}
      {exportNote && <p role="status" className="text-[12px] text-ok">{exportNote}</p>}
      {exportAct.error && <p role="alert" className="text-[12px] text-err">{exportAct.error}</p>}
      {receipts.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[12px] font-medium text-sec">Recent receipts</p>
          <div className="divide-y divide-hairline rounded-[8px] border border-hairline bg-subtle">
            {receipts.slice(0, receiptLimit).map((r) => {
              const rail = r.railLabel ?? `${r.network} · ${r.asset}`;
              return (
                <div key={r.id} className="flex items-center justify-between gap-3 px-3 py-2 text-[12px]">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5"><span className="min-w-0 truncate font-medium" title={r.service}>{r.service}</span>{r.fundingKind === "accountCredit" && <StatusPill tone="neutral">Account credit</StatusPill>}{r.costSource === "reported" && <StatusPill tone="green">Reported</StatusPill>}{r.costSource === "unknown" && <StatusPill tone="amber">Unknown</StatusPill>}</div>
                    <p className="min-w-0 truncate text-[11px] text-muted" title={rail}>{rail} · {formatDateTime(r.timestamp)}</p>
                  </div>
                  <div className="text-right shrink-0 tabular-nums"><p className="font-semibold">{r.usageDetailSummary ?? formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}</p><p className="text-[11px] text-sec">{r.status}</p></div>
                </div>
              );
            })}
          </div>
          <ShowMoreFooter shown={Math.min(receiptLimit, receipts.length)} total={receipts.length} step={20} onMore={() => setReceiptLimit((n) => n + 20)} />
        </div>
      )}
    </SectionCard>
  );
}
