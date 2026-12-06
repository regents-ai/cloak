import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";
import type { DiagnosticReportDto } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { Modal } from "./Controls";
import { OutsideLink } from "./Feedback";

const GITHUB_ISSUES_URL = "https://github.com/regents-ai/cloak/issues/new";
const PATCHBAY_URL = "https://regents.sh/patchbay/cloak";

export function DiagnosticReportModal({
  open,
  onAnnounce,
  onClose,
}: {
  open: boolean;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}) {
  const [report, setReport] = useState<DiagnosticReportDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    let mounted = true;
    setLoading(true);
    setError(null);
    setCopied(false);
    void cloakIpc
      .generateDiagnosticReport()
      .then((res) => {
        if (mounted) setReport(res);
      })
      .catch((err) => {
        if (mounted) setError(String(err));
      })
      .finally(() => {
        if (mounted) setLoading(false);
      });
    return () => {
      mounted = false;
    };
  }, [open]);

  const handleCopy = async () => {
    if (!report) return;
    try {
      await navigator.clipboard.writeText(report.text);
      setCopied(true);
      onAnnounce("Copied redacted diagnostic report");
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      onAnnounce("Couldn't copy diagnostic report");
    }
  };

  return (
    <Modal
      open={open}
      title="Diagnostic Report"
      subtitle="Built locally on this PC. Paths, keys, wallet addresses, and emails are scrubbed."
      onClose={onClose}
      maxWidth="max-w-2xl"
    >
      <div className="space-y-3 pt-3">
        {loading ? (
          <p role="status" className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            Building redacted report…
          </p>
        ) : error ? (
          <p role="alert" className="text-[12.5px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        ) : (
          <pre
            className="font-mono-cloak max-h-[50vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] p-3 text-[11.5px]"
            style={{
              background: "var(--bg-card-subtle)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            {report?.text ?? ""}
          </pre>
        )}

        <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
          <div className="flex flex-wrap items-center gap-2">
            <OutsideLink href={GITHUB_ISSUES_URL} label="GitHub" name="Open GitHub Issues" />
            <OutsideLink href={PATCHBAY_URL} label="Patchbay" name="Open Patchbay" />
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={!report}
              onClick={() => void handleCopy()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              {copied ? (
                <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
              ) : (
                <Copy aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              {copied ? "Copied" : "Copy Report"}
            </button>
            <button type="button" onClick={onClose} className="cloak-btn-primary">
              Done
            </button>
          </div>
        </div>
      </div>
    </Modal>
  );
}
