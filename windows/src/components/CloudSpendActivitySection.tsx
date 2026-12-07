import { useCallback, useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { formatMicroUsd, type CloudSpendSummaryDto, type SpendReceiptDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { errText } from "../lib/format";
import { SegmentedControl, StatusPill } from "./Controls";
import { MetricStrip, ProgressBar, SectionCard } from "./primitives";

type Timeframe = "today" | "7d" | "30d" | "all";
type ProviderFilter = "all" | "venice" | "surplus" | "boundless" | "near" | "zkapi";

function formatDiemMicro(micro: number): string {
  if (micro <= 0) return "0 DIEM";
  return `${Math.floor(micro / 1_000_000)}.${String(Math.floor((micro % 1_000_000) / 100)).padStart(4, "0")} DIEM`;
}

function providerTitle(raw: string): string {
  const l = raw.toLowerCase();
  if (l.includes("venice")) return "Venice";
  if (l.includes("surplus")) return "Surplus";
  if (l.includes("boundless") || l.includes("tempo")) return "Boundless";
  if (l.includes("near")) return "NEAR AI";
  if (l.includes("zkapi")) return "zkAPI";
  return raw;
}

export function CloudSpendActivitySection({
  recentReceipts, onAnnounce,
}: { recentReceipts: SpendReceiptDto[]; onAnnounce: (msg: string) => void }) {
  const [timeframe, setTimeframe] = useState<Timeframe>("30d");
  const [provider, setProvider] = useState<ProviderFilter>("all");
  const [summary, setSummary] = useState<CloudSpendSummaryDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [exportNote, setExportNote] = useState<string | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const loadSummary = useCallback(async () => {
    setLoading(true);
    try { setSummary(await cloakIpc.getCloudSpendSummary(timeframe, provider)); }
    catch { /* Non-fatal in preview or restricted states. */ }
    finally { setLoading(false); }
  }, [timeframe, provider]);

  useEffect(() => { void loadSummary(); }, [loadSummary, recentReceipts.length]);

  const handleExport = async (format: "csv" | "json") => {
    setExportError(null); setExportNote(null);
    try {
      const res = await cloakIpc.exportCloudSpendReport(format, timeframe, provider);
      if (res) {
        const msg = `Exported ${res.entryCount} ${res.entryCount === 1 ? "entry" : "entries"} to ${res.fileName} (owner-only, zero prompts or keys).`;
        setExportNote(msg); onAnnounce(msg);
      }
    } catch (err) { setExportError(errText(err)); }
  };

  const breakdowns = summary?.providerBreakdowns ?? [];
  const filteredReceipts = recentReceipts.filter((r) => {
    if (provider === "all") return true;
    const hay = `${r.provider ?? ""} ${r.service} ${r.railLabel ?? ""}`.toLowerCase();
    return provider === "boundless" ? hay.includes("boundless") || hay.includes("tempo") : hay.includes(provider);
  });

  return (
    <SectionCard
      headingId="cloud-spend-activity-heading"
      title="Cloud Spend & Activity"
      subtitle="Strictly separates Venice DIEM daily credits, account USD credits, wallet stablecoins, zkAPI ETH, and unresolved holds."
      className="p-5 space-y-4"
      actions={
        <>
          <button type="button" disabled={loading} onClick={() => void loadSummary()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />Refresh
          </button>
          <button type="button" onClick={() => void handleExport("csv")} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            <Download aria-hidden="true" className="h-3.5 w-3.5" />Export CSV
          </button>
          <button type="button" onClick={() => void handleExport("json")} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            <Download aria-hidden="true" className="h-3.5 w-3.5" />Export JSON
          </button>
        </>
      }
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="w-[260px] max-w-full">
          <SegmentedControl<Timeframe> ariaLabel="Spend activity timeframe" value={timeframe} onChange={setTimeframe}
            options={[{ value: "today", label: "Today" }, { value: "7d", label: "7d" }, { value: "30d", label: "30d" }, { value: "all", label: "All" }]} />
        </div>
        <div className="w-[430px] max-w-full">
          <SegmentedControl<ProviderFilter> ariaLabel="Spend activity provider filter" value={provider} onChange={setProvider}
            options={[
              { value: "all", label: "All" }, { value: "venice", label: "Venice" }, { value: "surplus", label: "Surplus" },
              { value: "boundless", label: "Boundless" }, { value: "near", label: "NEAR" }, { value: "zkapi", label: "zkAPI" },
            ]} />
        </div>
      </div>

      <MetricStrip cols="grid-cols-1 sm:grid-cols-2 lg:grid-cols-4" items={[
        { label: "Venice DIEM credits", value: formatDiemMicro(summary?.diemCreditsMicroUsd ?? 0), sub: `≈ ${formatMicroUsd(summary?.diemCreditsMicroUsd ?? 0)} compute value` },
        { label: "Account USD credits", value: formatMicroUsd(summary?.accountCreditsUsdMicroUsd ?? 0), sub: "Venice / NEAR account billing" },
        { label: "Wallet stablecoins", value: formatMicroUsd(summary?.walletStablecoinMicroUsd ?? 0), sub: "Base USDC · Tempo USDC.e" },
        {
          label: "Unresolved / Unknown",
          value: summary && summary.unresolvedCount > 0 ? `${summary.unresolvedCount} unresolved` : "None",
          sub: summary ? `${summary.reportedCount} reported · ${summary.estimatedCount} estimated` : "Never miscounted as settled",
        },
      ]} />

      {breakdowns.length > 0 && (
        <div className="space-y-2">
          <p className="text-[12px] font-medium text-sec">Breakdown by provider</p>
          {breakdowns.map((p) => (
            <div key={p.providerId} className="space-y-1">
              <div className="flex items-center justify-between gap-2 text-[12px] tabular-nums">
                <span className="font-medium">{p.providerName || providerTitle(p.providerId)} ({p.requestCount})</span>
                <span className="text-sec">
                  {p.diemMicroUsd > 0 ? `${formatDiemMicro(p.diemMicroUsd)} · ` : ""}
                  {formatMicroUsd(p.totalComputeMicroUsd)}
                  {p.unresolvedCount > 0 ? ` (+${p.unresolvedCount} unresolved)` : ""}
                </span>
              </div>
              <ProgressBar percent={Math.max(4, Math.min(100, Math.round(p.shareOfCompute * 100)))} tone="cta" height="h-1.5" />
            </div>
          ))}
        </div>
      )}

      {exportNote && <p role="status" className="text-[12px] text-ok">{exportNote}</p>}
      {exportError && <p role="alert" className="text-[12px] text-err">{exportError}</p>}

      {filteredReceipts.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[12px] font-medium text-sec">Recent receipts</p>
          <div className="divide-y divide-hairline rounded-[8px] border border-hairline bg-subtle">
            {filteredReceipts.slice(0, 8).map((r) => (
              <div key={r.id} className="flex items-center justify-between gap-3 px-3 py-2 text-[12px]">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-medium truncate">{r.service}</span>
                    {r.fundingKind === "accountCredit" && <StatusPill tone="neutral">Account credit</StatusPill>}
                    {r.costSource === "reported" && <StatusPill tone="green">Reported</StatusPill>}
                    {r.costSource === "unknown" && <StatusPill tone="amber">Unknown</StatusPill>}
                  </div>
                  <p className="text-[11px] truncate text-muted">
                    {r.railLabel ?? `${r.network} · ${r.asset}`} · {new Date(r.timestamp).toLocaleString()}
                  </p>
                </div>
                <div className="text-right shrink-0 tabular-nums">
                  <p className="font-semibold">{r.usageDetailSummary ?? formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}</p>
                  <p className="text-[11px] text-sec">{r.status}</p>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </SectionCard>
  );
}
