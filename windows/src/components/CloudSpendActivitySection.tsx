import { useCallback, useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import {
  formatMicroUsd,
  type CloudSpendSummaryDto,
  type SpendReceiptDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { SegmentedControl, StatusPill } from "./Controls";

type Timeframe = "today" | "7d" | "30d" | "all";
type ProviderFilter = "all" | "venice" | "surplus" | "boundless" | "near" | "zkapi";

function formatDiemMicro(micro: number): string {
  if (micro <= 0) return "0 DIEM";
  const whole = Math.floor(micro / 1_000_000);
  const frac = Math.floor((micro % 1_000_000) / 100);
  return `${whole}.${String(frac).padStart(4, "0")} DIEM`;
}

function providerTitle(raw: string): string {
  const lower = raw.toLowerCase();
  if (lower.includes("venice")) return "Venice";
  if (lower.includes("surplus")) return "Surplus";
  if (lower.includes("boundless") || lower.includes("tempo")) return "Boundless";
  if (lower.includes("near")) return "NEAR AI";
  if (lower.includes("zkapi")) return "zkAPI";
  return raw;
}

export function CloudSpendActivitySection({
  recentReceipts,
  onAnnounce,
}: {
  recentReceipts: SpendReceiptDto[];
  onAnnounce: (msg: string) => void;
}) {
  const [timeframe, setTimeframe] = useState<Timeframe>("30d");
  const [provider, setProvider] = useState<ProviderFilter>("all");
  const [summary, setSummary] = useState<CloudSpendSummaryDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [exportNote, setExportNote] = useState<string | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const loadSummary = useCallback(async () => {
    setLoading(true);
    try {
      const next = await cloakIpc.getCloudSpendSummary(timeframe, provider);
      setSummary(next);
    } catch {
      // Non-fatal in preview or restricted states.
    } finally {
      setLoading(false);
    }
  }, [timeframe, provider]);

  useEffect(() => {
    void loadSummary();
  }, [loadSummary, recentReceipts.length]);

  const handleExport = async (format: "csv" | "json") => {
    setExportError(null);
    setExportNote(null);
    try {
      const res = await cloakIpc.exportCloudSpendReport(format, timeframe, provider);
      if (res) {
        const msg = `Exported ${res.entryCount} ${res.entryCount === 1 ? "entry" : "entries"} to ${res.fileName} (owner-only, zero prompts or keys).`;
        setExportNote(msg);
        onAnnounce(msg);
      }
    } catch (err) {
      setExportError(err instanceof Error ? err.message : String(err));
    }
  };

  const breakdowns = summary?.providerBreakdowns ?? [];
  const filteredReceipts = recentReceipts.filter((r) => {
    if (provider === "all") return true;
    const hay = `${r.provider ?? ""} ${r.service} ${r.railLabel ?? ""}`.toLowerCase();
    return provider === "boundless"
      ? hay.includes("boundless") || hay.includes("tempo")
      : hay.includes(provider);
  });

  return (
    <section aria-labelledby="cloud-spend-activity-heading" className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 id="cloud-spend-activity-heading" className="text-[15px] font-semibold tracking-tight">
            Cloud Spend &amp; Activity
          </h2>
          <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Strictly separates Venice DIEM daily credits, account USD credits, wallet stablecoins, zkAPI ETH, and unresolved holds.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            disabled={loading}
            onClick={() => void loadSummary()}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <RefreshCw
              aria-hidden="true"
              className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`}
            />
            Refresh
          </button>
          <button
            type="button"
            onClick={() => void handleExport("csv")}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <Download aria-hidden="true" className="h-3.5 w-3.5" />
            Export CSV
          </button>
          <button
            type="button"
            onClick={() => void handleExport("json")}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <Download aria-hidden="true" className="h-3.5 w-3.5" />
            Export JSON
          </button>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="w-[260px] max-w-full">
          <SegmentedControl<Timeframe>
            ariaLabel="Spend activity timeframe"
            value={timeframe}
            onChange={setTimeframe}
            options={[
              { value: "today", label: "Today" },
              { value: "7d", label: "7d" },
              { value: "30d", label: "30d" },
              { value: "all", label: "All" },
            ]}
          />
        </div>
        <div className="w-[430px] max-w-full">
          <SegmentedControl<ProviderFilter>
            ariaLabel="Spend activity provider filter"
            value={provider}
            onChange={setProvider}
            options={[
              { value: "all", label: "All" },
              { value: "venice", label: "Venice" },
              { value: "surplus", label: "Surplus" },
              { value: "boundless", label: "Boundless" },
              { value: "near", label: "NEAR" },
              { value: "zkapi", label: "zkAPI" },
            ]}
          />
        </div>
      </div>

      <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-4 tabular-nums">
        <div
          className="rounded-[8px] p-3"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Venice DIEM credits
          </p>
          <p className="mt-0.5 text-[15px] font-semibold">
            {formatDiemMicro(summary?.diemCreditsMicroUsd ?? 0)}
          </p>
          <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            ≈ {formatMicroUsd(summary?.diemCreditsMicroUsd ?? 0)} compute value
          </p>
        </div>

        <div
          className="rounded-[8px] p-3"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Account USD credits
          </p>
          <p className="mt-0.5 text-[15px] font-semibold">
            {formatMicroUsd(summary?.accountCreditsUsdMicroUsd ?? 0)}
          </p>
          <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            Venice / NEAR account billing
          </p>
        </div>

        <div
          className="rounded-[8px] p-3"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Wallet stablecoins
          </p>
          <p className="mt-0.5 text-[15px] font-semibold">
            {formatMicroUsd(summary?.walletStablecoinMicroUsd ?? 0)}
          </p>
          <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            Base USDC · Tempo USDC.e
          </p>
        </div>

        <div
          className="rounded-[8px] p-3"
          style={{
            background: "var(--bg-card-subtle)",
            border: "1px solid var(--border-hairline)",
          }}
        >
          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            Unresolved / Unknown
          </p>
          <p className="mt-0.5 text-[15px] font-semibold">
            {summary && summary.unresolvedCount > 0
              ? `${summary.unresolvedCount} unresolved`
              : "None"}
          </p>
          <p className="mt-0.5 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            {summary
              ? `${summary.reportedCount} reported · ${summary.estimatedCount} estimated`
              : "Never miscounted as settled"}
          </p>
        </div>
      </div>

      {breakdowns.length > 0 && (
        <div className="space-y-2">
          <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
            Breakdown by provider
          </p>
          <div className="space-y-2">
            {breakdowns.map((p) => {
              const pct = Math.max(4, Math.min(100, Math.round(p.shareOfCompute * 100)));
              return (
                <div key={p.providerId} className="space-y-1">
                  <div className="flex items-center justify-between gap-2 text-[12px] tabular-nums">
                    <span className="font-medium">
                      {p.providerName || providerTitle(p.providerId)} ({p.requestCount})
                    </span>
                    <span style={{ color: "var(--text-secondary)" }}>
                      {p.diemMicroUsd > 0 ? `${formatDiemMicro(p.diemMicroUsd)} · ` : ""}
                      {formatMicroUsd(p.totalComputeMicroUsd)}
                      {p.unresolvedCount > 0 ? ` (+${p.unresolvedCount} unresolved)` : ""}
                    </span>
                  </div>
                  <div
                    className="h-1.5 w-full overflow-hidden rounded-full"
                    style={{ background: "var(--bg-card-subtle)" }}
                  >
                    <div
                      className="h-full rounded-full"
                      style={{ width: `${pct}%`, background: "var(--cta-bg)" }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {exportNote && (
        <p role="status" className="text-[12px]" style={{ color: "var(--status-green)" }}>
          {exportNote}
        </p>
      )}
      {exportError && (
        <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
          {exportError}
        </p>
      )}

      {filteredReceipts.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[12px] font-medium" style={{ color: "var(--text-secondary)" }}>
            Recent receipts
          </p>
          <div
            className="divide-y rounded-[8px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            {filteredReceipts.slice(0, 8).map((r) => (
              <div
                key={r.id}
                className="flex items-center justify-between gap-3 px-3 py-2 text-[12px]"
              >
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-medium truncate">{r.service}</span>
                    {r.fundingKind === "accountCredit" && (
                      <StatusPill tone="neutral">Account credit</StatusPill>
                    )}
                    {r.costSource === "reported" && (
                      <StatusPill tone="green">Reported</StatusPill>
                    )}
                    {r.costSource === "unknown" && (
                      <StatusPill tone="amber">Unknown</StatusPill>
                    )}
                  </div>
                  <p className="text-[11px] truncate" style={{ color: "var(--text-muted)" }}>
                    {r.railLabel ?? `${r.network} · ${r.asset}`} · {new Date(r.timestamp).toLocaleString()}
                  </p>
                </div>
                <div className="text-right shrink-0 tabular-nums">
                  <p className="font-semibold">
                    {r.usageDetailSummary ??
                      formatMicroUsd(r.actualChargeMicroUsd ?? r.authorizedMaxMicroUsd)}
                  </p>
                  <p className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                    {r.status}
                  </p>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}
