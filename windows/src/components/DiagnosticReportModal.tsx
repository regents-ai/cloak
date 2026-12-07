import { useEffect, useState } from "react";
import type { DiagnosticReportDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal } from "./Controls";
import { OutsideLink } from "./Feedback";
import { CopyButton } from "./primitives";

export function DiagnosticReportModal({ open, onAnnounce, onClose }: { open: boolean; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [report, setReport] = useState<DiagnosticReportDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    let mounted = true;
    setLoading(true); setError(null);
    void cloakIpc.generateDiagnosticReport()
      .then((res) => { if (mounted) setReport(res); })
      .catch((err) => { if (mounted) setError(String(err)); })
      .finally(() => { if (mounted) setLoading(false); });
    return () => { mounted = false; };
  }, [open]);

  return (
    <Modal open={open} title="Diagnostic Report" subtitle="Built locally on this PC. Paths, keys, wallet addresses, and emails are scrubbed." onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-3 pt-3">
        {loading ? <p role="status" className="text-[12.5px] text-sec">Building redacted report…</p>
          : error ? <p role="alert" className="text-[12.5px] text-err">{error}</p>
          : <pre className="font-mono-cloak max-h-[50vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] bg-subtle border border-hairline p-3 text-[11.5px]">{report?.text ?? ""}</pre>}
        <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
          <div className="flex flex-wrap items-center gap-2">
            <OutsideLink href="https://github.com/regents-ai/cloak/issues/new" label="GitHub" name="Open GitHub Issues" />
            <OutsideLink href="https://regents.sh/patchbay/cloak" label="Patchbay" name="Open Patchbay" />
          </div>
          <div className="flex items-center gap-2">
            {report && <CopyButton value={report.text} label="Copy Report" onAnnounce={onAnnounce} announceMsg="Copied redacted diagnostic report" />}
            <button type="button" onClick={onClose} className="cloak-btn-primary">Done</button>
          </div>
        </div>
      </div>
    </Modal>
  );
}
