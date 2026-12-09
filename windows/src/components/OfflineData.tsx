import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, Download, Trash2, TriangleAlert } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { formatBytes, formatInt } from "../lib/format";
import { useKeyedAsync, useTauriEvent } from "../lib/hooks";
import type { OfflineDatasetDto, RagFolderDto } from "../types/cloak";
import { ConfirmModal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import { CopyButton, ProgressBar, SectionCard } from "./primitives";

const PMC_COMMAND = "aws s3 ls s3://pmc-oa-opendata/ --no-sign-request", PMC_URL = "https://registry.opendata.aws/ncbi-pmc/";

export default function OfflineData({ folders, refresh }: { folders: RagFolderDto[]; refresh: () => Promise<RagFolderDto[]> }) {
  const [datasets, setDatasets] = useState<OfflineDatasetDto[]>([]), [deleting, setDeleting] = useState<OfflineDatasetDto | null>(null);
  const op = useKeyedAsync();
  const runOp = (key: string, action: () => Promise<OfflineDatasetDto[] | void>) => void op.run(key, async () => { const next = await action(); if (next) setDatasets(next); });

  const read = useCallback(() => { void cloakIpc.getOfflineData().then(setDatasets, (e) => op.setError(String(e))); }, []);
  useEffect(() => { read(); window.addEventListener("focus", read); return () => window.removeEventListener("focus", read); }, [read]);
  useTauriEvent(cloakIpc.onOfflineDataChanged, setDatasets);

  return (
    <section aria-labelledby="offline-data-heading" className="space-y-3">
      <h2 id="offline-data-heading" className="text-[15px] font-semibold">Offline Data</h2>
      {datasets.map((d) => {
        const linked = folders.find((f) => f.path === d.folder), tier = d.tiers.find((t) => t.level === d.selectedLevel) ?? d.tiers[0] ?? null, downloaded = d.tiers.find((t) => t.level === d.downloadedLevel);
        const first = d.tiers[0] ?? null, last = d.tiers[d.tiers.length - 1] ?? null, progress = d.progress;
        const safeCompletedBytes = progress ? Math.min(Math.max(0, progress.completedBytes), Math.max(0, progress.totalBytes)) : 0;
        const safeTotalFiles = progress ? Math.max(0, progress.totalFiles) : 0;
        const safeCurrentFile = progress ? (safeTotalFiles > 0 ? Math.min(Math.max(1, progress.completedFiles + 1), safeTotalFiles) : Math.max(0, progress.completedFiles)) : 0;
        const pct = progress ? Math.min(100, Math.max(0, Math.round((safeCompletedBytes / Math.max(progress.totalBytes, 1)) * 100))) : 0;
        const dlBusy = op.isBusy(`dl:${d.id}`), rmBusy = op.isBusy(`rm:${d.id}`), cancelBusy = op.isBusy(`cancel:${d.id}`), libBusy = op.isBusy(`lib:${d.id}`), openBusy = op.isBusy(`open:${d.id}`);
        return (
          <SectionCard key={d.id} headingId={`offline-${d.id}`} title={d.name} subtitle={d.subtitle} className="space-y-3"
            badge={downloaded && <StatusPill tone="green">Saved · {downloaded.label} ({formatBytes(downloaded.totalBytes)})</StatusPill>}
            actions={<OutsideLink href={d.websiteUrl} label={d.sourceLabel} name={`Open the ${d.name} website`} />}>
            {d.tiers.length > 1 && tier && first && last && (
              <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-3 text-[12.5px]"><span className="font-semibold">Scale: {tier.label}</span><span className="tabular-nums text-sec">Total {formatBytes(tier.totalBytes)}</span></div>
                <input type="range" min={first.level} max={last.level} step={1} value={d.selectedLevel} disabled={progress !== null || dlBusy || rmBusy} aria-label={`${d.name} scale`} aria-valuetext={`${tier.label}, ${formatBytes(tier.totalBytes)}`}
                  onChange={(e) => { const lvl = Number(e.target.value); setDatasets((l) => l.map((x) => (x.id === d.id ? { ...x, selectedLevel: lvl } : x))); runOp(`level:${d.id}`, () => cloakIpc.setOfflineDataLevel(d.id, lvl)); }} className="block w-full accent-[var(--cta-bg)] disabled:cursor-not-allowed disabled:opacity-50" />
                <div className="flex items-center gap-3 text-[11.5px] tabular-nums text-sec"><span className="shrink-0">Min ({formatBytes(first.totalBytes)})</span><span className="min-w-0 flex-1 truncate text-center" title={tier.summary}>{tier.summary}</span><span className="shrink-0">Max ({formatBytes(last.totalBytes)})</span></div>
              </div>
            )}
            <div className="min-h-[26px]">
              {progress ? (
                <div className="space-y-1"><ProgressBar percent={pct} label={`Downloading ${d.name}`} /><div className="flex flex-wrap items-center justify-between gap-2 text-[12px] tabular-nums text-sec"><span className="min-w-0 truncate" title={progress.fileName}>Downloading {progress.fileName} (<bdi dir="ltr">{formatInt(safeCurrentFile)}/{formatInt(safeTotalFiles)}</bdi>)…</span><span className="shrink-0"><bdi dir="ltr">{formatBytes(safeCompletedBytes)} / {formatBytes(progress.totalBytes)}</bdi></span></div></div>
              ) : d.error && <p role="alert" title={d.error} className="flex items-center gap-1.5 text-[12.5px] text-warn"><TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="min-w-0 truncate">{d.error}</span></p>}
            </div>
            <div className="flex min-h-[30px] flex-wrap items-center gap-2">
              {progress ? <button type="button" disabled={cancelBusy} className="cloak-btn-secondary" onClick={() => runOp(`cancel:${d.id}`, () => cloakIpc.cancelOfflineData(d.id))}>{cancelBusy ? "Cancelling…" : "Cancel"}</button>
                : tier && tier.missingBytes > 0 ? <button type="button" disabled={dlBusy || rmBusy} className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={() => runOp(`dl:${d.id}`, () => cloakIpc.downloadOfflineData(d.id, d.selectedLevel))}><Download aria-hidden="true" className="h-3.5 w-3.5" />{dlBusy ? "Starting…" : downloaded ? `Download More (+${formatBytes(tier.missingBytes)})` : `Download (${formatBytes(tier.missingBytes)})`}</button>
                : downloaded && <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />}>{d.tiers.length > 1 && d.selectedLevel < d.downloadedLevel ? `Included in ${downloaded.label}` : "Downloaded"}</StatusPill>}
              {d.hasFiles && (<>
                <button type="button" disabled={openBusy || rmBusy} className="cloak-btn-secondary" onClick={() => runOp(`open:${d.id}`, () => cloakIpc.openOfflineDataFolder(d.id))}>Open Folder</button>
                {d.searchable && <button type="button" disabled={libBusy || rmBusy} className="cloak-btn-secondary" onClick={() => runOp(`lib:${d.id}`, async () => { if (linked) await cloakIpc.removeRagFolder(linked.id); else await cloakIpc.addRagFolder(d.folder); await refresh(); })}>{linked ? "Linked to Library" : "Use in Library"}</button>}
                <button type="button" disabled={rmBusy || dlBusy || progress !== null} className="cloak-btn-secondary ml-auto inline-flex items-center text-err" aria-label={`Delete ${d.name}`} title={`Delete downloaded ${d.name} files from this PC.`} onClick={() => setDeleting(d)}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
              </>)}
            </div>
          </SectionCard>
        );
      })}
      <SectionCard headingId="pmc-heading" title="PubMed Central Open Access" subtitle="Millions of peer-reviewed full-text biomedical & clinical articles in plain text and XML via anonymous AWS S3 download (~8M articles, selective per-PMCID sync)."
        actions={<><CopyButton value={PMC_COMMAND} label="Copy Command" className="cloak-btn-secondary min-w-[120px] justify-center" /><OutsideLink href={PMC_URL} label="Open" name="Open PubMed Central Open Access" /></>}><></></SectionCard>
      <p className="text-[12px] text-sec">Downloads connect directly to each dataset&apos;s public host, never through Tor and never tied to an account. Stored on this PC in Cloak&apos;s data folder.</p>
      {op.error && <p role="alert" className="text-[12.5px] text-err">{op.error}</p>}
      <ConfirmModal open={deleting !== null} title="Delete Files" confirmLabel="Delete Files" danger body={`Deletes downloaded ${deleting?.name} files from this PC. You can download them again anytime.`}
        onClose={() => setDeleting(null)} onConfirm={() => { const t = deleting; setDeleting(null); if (t) runOp(`rm:${t.id}`, async () => { const next = await cloakIpc.removeOfflineData(t.id); await refresh(); return next; }); }} />
    </section>
  );
}
