import { useEffect, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { ArrowUpRight } from "lucide-react";
import type { CrashNoticeDto, DiagnosticReportDto } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { platformLabel, type CloakPlatform } from "../lib/platform";
import { useAsyncAction } from "../lib/hooks";
import { Modal, StatusPill } from "./Controls";
import { CopyButton } from "./primitives";

export const SUPPORT_URLS = { email: "build@regents.sh", patchbay: "https://regents.sh/patchbay/cloak", x: "https://x.com/regents_sh", github: "https://github.com/regents-ai/cloak" } as const;

export function buildPatchbayAgentPrompt(opts: { version?: string; platform?: CloakPlatform; note?: string }): string {
  const os = opts.platform ? ` ${platformLabel(opts.platform)}` : "", ver = opts.version ? `, version ${opts.version},` : "";
  const extra = opts.note?.trim() ? `Include this feedback: "${opts.note.trim()}".` : "Ask me what I was doing, what happened and what I expected, and post exactly that.";
  return `Post my feedback about the Regents Cloak${os} app${ver} on Patchbay at ${SUPPORT_URLS.patchbay}. ${extra} Leave out keys, passwords, wallet addresses and what my chats said.`;
}

export function OutsideLink({ href, label, name, primary = false }: { href: string; label: string; name?: string; primary?: boolean }) {
  return <a href={href} target="_blank" rel="noreferrer" aria-label={name} className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1 no-underline`}>{label}<ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" /></a>;
}

export function Feedback({ onAnnounce, platform = "windows" }: { onAnnounce: (msg: string) => void; platform?: CloakPlatform }) {
  const [release, setRelease] = useState(""), [crashNotice, setCrashNotice] = useState<CrashNoticeDto | null>(null);
  const [reportOpen, setReportOpen] = useState(false), [report, setReport] = useState<DiagnosticReportDto | null>(null);
  const reportAct = useAsyncAction(async () => setReport(await cloakIpc.generateDiagnosticReport()));

  useEffect(() => {
    if (isTauriRuntime()) void getVersion().then(setRelease).catch(() => {});
    void cloakIpc.checkLatestCrash().then(setCrashNotice).catch(() => {});
  }, []);
  useEffect(() => { if (reportOpen) void reportAct.run(); }, [reportOpen, reportAct.run]);

  const named = release ? `Cloak ${release}` : "Cloak", agentPrompt = buildPatchbayAgentPrompt({ version: release, platform });
  const emailUrl = `mailto:${SUPPORT_URLS.email}?subject=${encodeURIComponent(`${named} Feedback`)}`;
  const channels: Array<[string, string, ReactNode, ReactNode?]> = [
    ["Patchbay (Primary)", "regents.sh/patchbay/cloak", <><CopyButton value={agentPrompt} label="Copy Agent Prompt" onAnnounce={onAnnounce} announceMsg="Copied agent prompt" /><OutsideLink href={SUPPORT_URLS.patchbay} label="Open Patchbay…" primary /></>],
    ["Email", SUPPORT_URLS.email, <><CopyButton value={SUPPORT_URLS.email} label="Copy Email" onAnnounce={onAnnounce} announceMsg="Copied email address" /><OutsideLink href={emailUrl} label="Email…" /></>],
    ["X", "x.com/regents_sh", <OutsideLink href={SUPPORT_URLS.x} label="Open…" name="Open X" />],
    ["GitHub", "github.com/regents-ai/cloak", <OutsideLink href={SUPPORT_URLS.github} label="Open…" name="Open GitHub" />],
    ["Diagnostic Report", "Redacted local system and activity snapshot. Nothing is sent automatically.", <button type="button" className="cloak-btn-secondary" onClick={() => setReportOpen(true)}>Open Report…</button>, crashNotice ? <StatusPill tone="amber">Crash found</StatusPill> : undefined],
  ];

  return (
    <section aria-labelledby="feedback-heading" className="cloak-card">
      <div className="space-y-1 px-4 pb-3 pt-4">
        <h2 id="feedback-heading" className="text-[14px] font-semibold">Feedback</h2>
        <p className="text-[12.5px] text-sec">Have a bug report, question, or feature idea for {named}? Reach us through any of the options below:</p>
      </div>
      {channels.map(([label, detail, actions, badge]) => (
        <div key={label} className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-t border-hairline">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2"><p className="text-[13.5px] font-medium">{label}</p>{badge}</div>
            <p className="mt-0.5 text-[12px] text-sec">{detail}</p>
          </div>
          <div className="flex shrink-0 items-center gap-2">{actions}</div>
        </div>
      ))}
      <p className="px-4 py-3 text-[12px] border-t border-hairline text-muted">Posts on Patchbay, X, and GitHub are public. Leave out API keys, recovery phrases, wallet addresses, and chat transcripts.</p>
      <Modal open={reportOpen} title="Diagnostic Report" subtitle="Built locally on this PC. Paths, keys, wallet addresses, and emails are scrubbed." onClose={() => setReportOpen(false)} maxWidth="max-w-2xl">
        <div className="space-y-3 pt-3">
          {reportAct.busy ? <p role="status" className="text-[12.5px] text-sec">Building redacted report…</p>
            : reportAct.error ? <p role="alert" className="text-[12.5px] text-err">{reportAct.error}</p>
            : <pre className="font-mono-cloak max-h-[50vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] bg-subtle border border-hairline p-3 text-[11.5px]">{report?.text ?? ""}</pre>}
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <div className="flex flex-wrap items-center gap-2">
              <OutsideLink href={`${SUPPORT_URLS.github}/issues/new`} label="GitHub" name="Open GitHub Issues" />
              <OutsideLink href={SUPPORT_URLS.patchbay} label="Patchbay" name="Open Patchbay" />
            </div>
            <div className="flex items-center gap-2">
              {report && <CopyButton value={report.text} label="Copy Report" onAnnounce={onAnnounce} announceMsg="Copied redacted diagnostic report" />}
              <button type="button" onClick={() => setReportOpen(false)} className="cloak-btn-primary">Done</button>
            </div>
          </div>
        </div>
      </Modal>
    </section>
  );
}
