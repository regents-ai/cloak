import { useEffect, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { ArrowUpRight } from "lucide-react";
import type { CrashNoticeDto, DiagnosticReportDto } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { platformLabel, type CloakPlatform } from "../lib/platform";
import { useCopyText } from "../lib/hooks";
import { Modal, StatusPill } from "./Controls";
import { CopyButton } from "./primitives";

export const SUPPORT_URLS = {
  email: "build@regents.sh", patchbay: "https://regents.sh/patchbay/cloak",
  x: "https://x.com/regents_sh", github: "https://github.com/regents-ai/cloak",
} as const;

export function buildPatchbayAgentPrompt(opts: { version?: string; platform?: CloakPlatform; note?: string }): string {
  const os = opts.platform ? ` ${platformLabel(opts.platform)}` : "";
  const ver = opts.version ? `, version ${opts.version},` : "";
  const extra = opts.note?.trim()
    ? `Include this feedback: "${opts.note.trim()}".`
    : "Ask me what I was doing, what happened and what I expected, and post exactly that.";
  return `Post my feedback about the Regents Cloak${os} app${ver} on Patchbay at ${SUPPORT_URLS.patchbay}. ${extra} Leave out keys, passwords, wallet addresses and what my chats said.`;
}

function DiagnosticReportModal({ open, onAnnounce, onClose }: { open: boolean; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [report, setReport] = useState<DiagnosticReportDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!open) return;
    let mounted = true;
    setLoading(true); setError(null);
    void cloakIpc.generateDiagnosticReport()
      .then((res) => { if (mounted) setReport(res); }, (err) => { if (mounted) setError(String(err)); })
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
            <OutsideLink href={`${SUPPORT_URLS.github}/issues/new`} label="GitHub" name="Open GitHub Issues" />
            <OutsideLink href={SUPPORT_URLS.patchbay} label="Patchbay" name="Open Patchbay" />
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

const Channel = ({ label, detail, badge, children }: { label: string; detail: string; badge?: ReactNode; children: ReactNode }) => (
  <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-t border-hairline">
    <div className="min-w-0">
      <div className="flex flex-wrap items-center gap-2"><p className="text-[13.5px] font-medium">{label}</p>{badge}</div>
      <p className="mt-0.5 text-[12px] text-sec">{detail}</p>
    </div>
    <div className="flex shrink-0 items-center gap-2">{children}</div>
  </div>
);

export function OutsideLink({ href, label, name, primary = false }: { href: string; label: string; name?: string; primary?: boolean }) {
  return (
    <a href={href} target="_blank" rel="noreferrer" aria-label={name}
      className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1 no-underline`}>
      {label}<ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" />
    </a>
  );
}

export function Feedback({ onAnnounce, platform = "windows" }: { onAnnounce: (msg: string) => void; platform?: CloakPlatform }) {
  const [release, setRelease] = useState("");
  const [crashNotice, setCrashNotice] = useState<CrashNoticeDto | null>(null);
  const [reportOpen, setReportOpen] = useState(false);
  const { copy } = useCopyText(onAnnounce);

  useEffect(() => {
    let mounted = true;
    if (isTauriRuntime()) void getVersion().then((v) => mounted && setRelease(v)).catch(() => {});
    void cloakIpc.checkLatestCrash().then((found) => mounted && setCrashNotice(found)).catch(() => {});
    return () => { mounted = false; };
  }, []);

  const named = release ? `Cloak ${release}` : "Cloak";
  const agentPrompt = buildPatchbayAgentPrompt({ version: release, platform });
  const emailUrl = `mailto:${SUPPORT_URLS.email}?subject=${encodeURIComponent(`${named} Feedback`)}`;

  return (
    <section aria-labelledby="feedback-heading" className="cloak-card">
      <div className="space-y-1 px-4 pb-3 pt-4">
        <h2 id="feedback-heading" className="text-[14px] font-semibold">Feedback</h2>
        <p className="text-[12.5px] text-sec">Have a bug report, question, or feature idea for {named}? Reach us through any of the options below:</p>
      </div>
      <Channel label="Patchbay (Primary)" detail="regents.sh/patchbay/cloak">
        <button type="button" className="cloak-btn-secondary" onClick={() => void copy(agentPrompt, "agent prompt")}>Copy Agent Prompt</button>
        <OutsideLink href={SUPPORT_URLS.patchbay} label="Open Patchbay…" primary />
      </Channel>
      <Channel label="Email" detail={SUPPORT_URLS.email}>
        <button type="button" className="cloak-btn-secondary" onClick={() => void copy(SUPPORT_URLS.email, "email address")}>Copy Email</button>
        <OutsideLink href={emailUrl} label="Email…" />
      </Channel>
      <Channel label="X" detail="x.com/regents_sh"><OutsideLink href={SUPPORT_URLS.x} label="Open…" name="Open X" /></Channel>
      <Channel label="GitHub" detail="github.com/regents-ai/cloak"><OutsideLink href={SUPPORT_URLS.github} label="Open…" name="Open GitHub" /></Channel>
      <Channel label="Diagnostic Report" detail="Redacted local system and activity snapshot. Nothing is sent automatically." badge={crashNotice ? <StatusPill tone="amber">Crash found</StatusPill> : undefined}>
        <button type="button" className="cloak-btn-secondary" onClick={() => setReportOpen(true)}>Open Report…</button>
      </Channel>
      <p className="px-4 py-3 text-[12px] border-t border-hairline text-muted">Posts on Patchbay, X, and GitHub are public. Leave out API keys, recovery phrases, wallet addresses, and chat transcripts.</p>
      <DiagnosticReportModal open={reportOpen} onAnnounce={onAnnounce} onClose={() => setReportOpen(false)} />
    </section>
  );
}
