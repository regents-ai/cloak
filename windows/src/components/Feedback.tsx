import { useEffect, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { ArrowUpRight } from "lucide-react";
import type { CrashNoticeDto } from "../types/cloak";
import { cloakIpc, isTauriRuntime } from "../lib/ipc";
import { platformLabel, type CloakPlatform } from "../lib/platform";
import { StatusPill } from "./Controls";
import { DiagnosticReportModal } from "./DiagnosticReportModal";

// The Mac's channels (`SettingsView.swift:1732`). Outside links open in the
// default browser through the opener plugin's link handling.
const EMAIL = "build@regents.sh";
const PATCHBAY_URL = "https://regents.sh/patchbay/cloak";
const X_URL = "https://x.com/regents_sh";
const GITHUB_URL = "https://github.com/regents-ai/cloak";

/** Support links, as in the Mac's Feedback pane. */
export function Feedback({
  onAnnounce,
  platform = "windows",
}: {
  onAnnounce: (msg: string) => void;
  platform?: CloakPlatform;
}) {
  const [release, setRelease] = useState("");
  const [crashNotice, setCrashNotice] = useState<CrashNoticeDto | null>(null);
  const [reportOpen, setReportOpen] = useState(false);

  useEffect(() => {
    let mounted = true;
    if (isTauriRuntime()) void getVersion().then((value) => {
      if (mounted) setRelease(value);
    }).catch(() => {});
    void cloakIpc.checkLatestCrash().then((found) => {
      if (mounted) setCrashNotice(found);
    }).catch(() => {});
    return () => {
      mounted = false;
    };
  }, []);

  const named = release ? `Cloak ${release}` : "Cloak";
  const agentPrompt =
    `Post my feedback about the Regents Cloak ${platformLabel(platform)} app${release ? `, version ${release},` : ""} on Patchbay at ${PATCHBAY_URL}. ` +
    "Ask me what I was doing, what happened and what I expected, and post exactly that. " +
    "Leave out keys, passwords, wallet addresses and what my chats said.";
  const emailUrl = `mailto:${EMAIL}?subject=${encodeURIComponent(`${named} Feedback`)}`;

  const copy = async (text: string, what: string) => {
    try {
      await navigator.clipboard.writeText(text);
      onAnnounce(`Copied ${what}`);
    } catch {
      onAnnounce(`Cloak couldn’t copy the ${what}. Try again.`);
    }
  };

  return (
    <section aria-labelledby="feedback-heading" className="cloak-card">
      <div className="space-y-1 px-4 pb-3 pt-4">
        <h2 id="feedback-heading" className="text-[14px] font-semibold">Feedback</h2>
        <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          Have a bug report, question, or feature idea for {named}? Reach us through any of the options below:
        </p>
      </div>

      <Channel label="Patchbay (Primary)" detail="regents.sh/patchbay/cloak">
        <button type="button" className="cloak-btn-secondary" onClick={() => void copy(agentPrompt, "agent prompt")}>
          Copy Agent Prompt
        </button>
        <OutsideLink href={PATCHBAY_URL} label="Open Patchbay…" primary />
      </Channel>
      <Channel label="Email" detail={EMAIL}>
        <button type="button" className="cloak-btn-secondary" onClick={() => void copy(EMAIL, "email address")}>
          Copy Email
        </button>
        <OutsideLink href={emailUrl} label="Email…" />
      </Channel>
      <Channel label="X" detail="x.com/regents_sh">
        <OutsideLink href={X_URL} label="Open…" name="Open X" />
      </Channel>
      <Channel label="GitHub" detail="github.com/regents-ai/cloak">
        <OutsideLink href={GITHUB_URL} label="Open…" name="Open GitHub" />
      </Channel>

      <Channel
        label="Diagnostic Report"
        detail="Redacted local system and activity snapshot. Nothing is sent automatically."
        badge={crashNotice ? <StatusPill tone="amber">Crash found</StatusPill> : undefined}
      >
        <button type="button" className="cloak-btn-secondary" onClick={() => setReportOpen(true)}>
          Open Report…
        </button>
      </Channel>

      <p
        className="px-4 py-3 text-[12px]"
        style={{ borderTop: "1px solid var(--border-hairline)", color: "var(--text-muted)" }}
      >
        Posts on Patchbay, X, and GitHub are public. Leave out API keys, recovery phrases, wallet addresses, and chat transcripts.
      </p>

      <DiagnosticReportModal
        open={reportOpen}
        onAnnounce={onAnnounce}
        onClose={() => setReportOpen(false)}
      />
    </section>
  );
}

function Channel({
  label,
  detail,
  badge,
  children,
}: {
  label: string;
  detail: string;
  badge?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div
      className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
      style={{ borderTop: "1px solid var(--border-hairline)" }}
    >
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-2">
          <p className="text-[13.5px] font-medium">{label}</p>
          {badge}
        </div>
        <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>{detail}</p>
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

/** A link the opener plugin sends to the default browser or mail app. */
export function OutsideLink({
  href,
  label,
  name,
  primary = false,
}: {
  href: string;
  label: string;
  /** Spoken name when the visible label alone does not say where it goes. */
  name?: string;
  primary?: boolean;
}) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      aria-label={name}
      className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1 no-underline`}
    >
      {label}
      <ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" />
    </a>
  );
}
