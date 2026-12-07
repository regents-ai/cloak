import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, Download, Trash2, TriangleAlert } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { useCopyText, useTauriEvent } from "../lib/hooks";
import type { OfflineDatasetDto, RagFolderDto } from "../types/cloak";
import { ConfirmModal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import { ProgressBar } from "./primitives";

const PMC_COMMAND = "aws s3 ls s3://pmc-oa-opendata/ --no-sign-request";
const PMC_URL = "https://registry.opendata.aws/ncbi-pmc/";

/** A size as the Mac writes it: KB below 1 MB, MB below 1 GB, then GB (`OfflineDataset.formatBytes`). */
function formatSize(bytes: number): string {
  const unit = bytes < 1e6 ? 0 : bytes < 1e9 ? 1 : 2;
  return `${(bytes / [1e3, 1e6, 1e9][unit]).toLocaleString(undefined, { maximumFractionDigits: unit })} ${["KB", "MB", "GB"][unit]}`;
}

/** Public datasets kept on this PC for use without a connection (the Mac's Offline Data pane). */
export default function OfflineData({ folders, refresh }: { folders: RagFolderDto[]; refresh: () => Promise<RagFolderDto[]> }) {
  const [datasets, setDatasets] = useState<OfflineDatasetDto[]>([]);
  const [deleting, setDeleting] = useState<OfflineDatasetDto | null>(null);
  const [failure, setFailure] = useState("");
  const { copiedKey, copy } = useCopyText();

  const read = useCallback(() => void cloakIpc.getOfflineData().then(setDatasets, (err) => setFailure(String(err))), []);
  useEffect(() => {
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [read]);
  useTauriEvent(cloakIpc.onOfflineDataChanged, setDatasets);

  const run = useCallback(async (action: () => Promise<OfflineDatasetDto[] | void>) => {
    setFailure("");
    try { const next = await action(); if (next) setDatasets(next); }
    catch (err) { setFailure(String(err)); }
  }, []);

  const pick = (dataset: OfflineDatasetDto, level: number) => {
    setDatasets((list) => list.map((d) => (d.id === dataset.id ? { ...d, selectedLevel: level } : d)));
    void run(() => cloakIpc.setOfflineDataLevel(dataset.id, level));
  };

  return (
    <section aria-labelledby="offline-data-heading" className="space-y-3">
      <h2 id="offline-data-heading" className="text-[15px] font-semibold">Offline Data</h2>
      {datasets.map((d) => {
        const linked = folders.find((f) => f.path === d.folder);
        return (
          <DatasetCard key={d.id} dataset={d} linked={linked !== undefined} onLevel={(level) => pick(d, level)}
            onDownload={() => void run(() => cloakIpc.downloadOfflineData(d.id, d.selectedLevel))}
            onCancel={() => void run(() => cloakIpc.cancelOfflineData(d.id))}
            onOpen={() => void run(() => cloakIpc.openOfflineDataFolder(d.id))}
            onLink={() => void run(async () => {
              if (linked) await cloakIpc.removeRagFolder(linked.id); else await cloakIpc.addRagFolder(d.folder);
              await refresh();
            })}
            onDelete={() => setDeleting(d)} />
        );
      })}
      <section aria-labelledby="pmc-heading" className="cloak-card p-4">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0 space-y-1">
            <h3 id="pmc-heading" className="text-[14px] font-semibold">PubMed Central Open Access</h3>
            <p className="text-[12.5px] text-sec">
              Millions of peer-reviewed full-text biomedical &amp; clinical articles in plain text and XML via anonymous AWS S3 download (~8M articles, selective per-PMCID sync).
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <button type="button" className="cloak-btn-secondary w-[124px]" onClick={async () => { if (!(await copy(PMC_COMMAND, "command", "pmc"))) setFailure("Couldn't copy the command."); }}>
              {copiedKey === "pmc" ? "Copied" : "Copy Command"}
            </button>
            <OutsideLink href={PMC_URL} label="Open" name="Open PubMed Central Open Access" />
          </div>
        </div>
      </section>
      <p className="text-[12px] text-sec">
        Downloads connect directly to each dataset&apos;s public host, never through Tor and never tied to an account. Stored on this PC in Cloak&apos;s data folder.
      </p>
      {failure && <p role="alert" className="text-[12.5px] text-err">{failure}</p>}
      <ConfirmModal open={deleting !== null} title="Delete Files" confirmLabel="Delete Files" danger
        body={`Deletes downloaded ${deleting?.name} files from this PC. You can download them again anytime.`}
        onClose={() => setDeleting(null)}
        onConfirm={() => {
          const target = deleting;
          setDeleting(null);
          if (target) void run(async () => { const next = await cloakIpc.removeOfflineData(target.id); await refresh(); return next; });
        }} />
    </section>
  );
}

function DatasetCard({
  dataset: d, linked, onLevel, onDownload, onCancel, onOpen, onLink, onDelete,
}: {
  dataset: OfflineDatasetDto; linked: boolean; onLevel: (level: number) => void;
  onDownload: () => void; onCancel: () => void; onOpen: () => void; onLink: () => void; onDelete: () => void;
}) {
  const tier = d.tiers.find((t) => t.level === d.selectedLevel) ?? d.tiers[0];
  const downloaded = d.tiers.find((t) => t.level === d.downloadedLevel);
  const first = d.tiers[0];
  const last = d.tiers[d.tiers.length - 1];
  const progress = d.progress;
  const percent = progress ? Math.round((progress.completedBytes / Math.max(progress.totalBytes, 1)) * 100) : 0;

  return (
    <section aria-labelledby={`offline-${d.id}`} className="cloak-card space-y-3 p-4">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 space-y-1">
          <div className="flex h-[22px] items-center gap-2">
            <h3 id={`offline-${d.id}`} className="truncate text-[14px] font-semibold">{d.name}</h3>
            {downloaded && <span className="shrink-0"><StatusPill tone="green">Saved · {downloaded.label} ({formatSize(downloaded.totalBytes)})</StatusPill></span>}
          </div>
          <p className="text-[12.5px] text-sec">{d.subtitle}</p>
        </div>
        <span className="shrink-0"><OutsideLink href={d.websiteUrl} label={d.sourceLabel} name={`Open the ${d.name} website`} /></span>
      </div>

      {d.tiers.length > 1 && (
        <div className="space-y-1.5">
          <div className="flex items-center justify-between gap-3 text-[12.5px]">
            <span className="font-semibold">Scale: {tier.label}</span>
            <span className="tabular-nums text-sec">Total {formatSize(tier.totalBytes)}</span>
          </div>
          <input type="range" min={first.level} max={last.level} step={1} value={d.selectedLevel} disabled={progress !== null}
            aria-label={`${d.name} scale`} aria-valuetext={`${tier.label}, ${formatSize(tier.totalBytes)}`}
            onChange={(e) => onLevel(Number(e.target.value))}
            className="block w-full accent-[var(--cta-bg)] disabled:cursor-not-allowed disabled:opacity-50" />
          <div className="flex items-center gap-3 text-[11.5px] tabular-nums text-sec">
            <span className="shrink-0">Min ({formatSize(first.totalBytes)})</span>
            <span className="min-w-0 flex-1 truncate text-center">{tier.summary}</span>
            <span className="shrink-0">Max ({formatSize(last.totalBytes)})</span>
          </div>
        </div>
      )}

      <div className="h-[26px]">
        {progress ? (
          <div className="space-y-1">
            <ProgressBar percent={percent} label={`Downloading ${d.name}`} />
            <div className="flex items-center justify-between gap-3 text-[12px] tabular-nums text-sec">
              <span className="truncate">Downloading {progress.fileName} ({progress.completedFiles + 1}/{progress.totalFiles})…</span>
              <span className="shrink-0">{formatSize(progress.completedBytes)} / {formatSize(progress.totalBytes)}</span>
            </div>
          </div>
        ) : d.error && (
          <p role="alert" title={d.error} className="flex h-full items-center gap-1.5 text-[12.5px] text-warn">
            <TriangleAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="truncate">{d.error}</span>
          </p>
        )}
      </div>

      <div className="flex h-[30px] items-center gap-2 whitespace-nowrap">
        {progress ? (
          <button type="button" className="cloak-btn-secondary" onClick={onCancel}>Cancel</button>
        ) : tier.missingBytes > 0 ? (
          <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" onClick={onDownload}>
            <Download aria-hidden="true" className="h-3.5 w-3.5" />
            {downloaded ? `Download More (+${formatSize(tier.missingBytes)})` : `Download (${formatSize(tier.missingBytes)})`}
          </button>
        ) : downloaded && (
          <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />}>
            {d.tiers.length > 1 && d.selectedLevel < d.downloadedLevel ? `Included in ${downloaded.label}` : "Downloaded"}
          </StatusPill>
        )}
        {d.hasFiles && (
          <>
            <button type="button" className="cloak-btn-secondary" onClick={onOpen}>Open Folder</button>
            {d.searchable && <button type="button" className="cloak-btn-secondary" onClick={onLink}>{linked ? "Linked to Library" : "Use in Library"}</button>}
            <button type="button" className="cloak-btn-secondary ml-auto inline-flex items-center text-err" aria-label={`Delete ${d.name}`}
              title={`Delete downloaded ${d.name} files from this PC.`} onClick={onDelete}>
              <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
            </button>
          </>
        )}
      </div>
    </section>
  );
}
