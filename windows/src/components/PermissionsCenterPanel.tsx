import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { BellRing, KeyRound, Lock, Plus, RefreshCw, ShieldBan, ShieldCheck, Trash2 } from "lucide-react";
import { formatMicroUsd, formatRelativeTime, parseUsdToMicro, type ConnectedAppDto, type ContextPermissionScope, type PermissionAuditEntry, type PermissionDuration, type PermissionGrant, type RagFolderDto } from "../types/cloak";
import { errText, formatDateTime, formatInt } from "../lib/format";
import { useKeyedAsync } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { CopySnippet, StatusPill } from "./Controls";
import { SectionCard, ShowMoreFooter } from "./primitives";

const GRANTABLE: Array<[ContextPermissionScope, string, string]> = [
  ["read_library_files", "Read approved library files", "POST /v1/context/search"], ["read_ai_profile", "Read Portable AI Profile", "GET /v1/context/profile"],
  ["read_memory", "Read local memory", "GET /v1/context/memory"], ["read_projects", "Read saved projects", "GET /v1/context/projects"], ["write_drafts", "Write drafts to approved output", "POST /v1/context/drafts"],
];
const HARD_BLOCKED: Array<[ContextPermissionScope, string, string]> = [
  ["read_financial_info", "Read financial & wallet info", "/v1/context/financial → 403"], ["external_publication", "Publish or post externally", "/v1/context/publish → 403"],
];

const ScopeList = ({ title, icon, items, blocked = false }: { title: string; icon: ReactNode; items: Array<[ContextPermissionScope, string, string]>; blocked?: boolean }) => (
  <div className={`rounded-[9px] p-3 space-y-1.5 ${blocked ? "cloak-tone-err" : "cloak-subtle"}`}>
    <p className={`flex items-center gap-1.5 text-[12px] font-semibold ${blocked ? "text-err" : ""}`}>{icon}{title}</p>
    <ul className="space-y-1 text-[11.5px] text-sec">{items.map(([id, label, ep]) => <li key={id} className="flex flex-wrap min-w-0 items-center justify-between gap-2"><span className="min-w-0 [overflow-wrap:anywhere]">{label}</span><code className={`font-mono-cloak min-w-0 [overflow-wrap:anywhere] text-[10.5px] ${blocked ? "text-err" : "text-muted"}`}>{ep}</code></li>)}</ul>
  </div>
);

export function PermissionsCenterPanel({ doorPort, apps, doorPaused = false, onPreviewHud, onGrantsChanged, onAnnounce }: { doorPort: number; apps: ConnectedAppDto[]; doorPaused?: boolean; onPreviewHud: () => Promise<void>; onGrantsChanged?: () => void; onAnnounce: (msg: string) => void }) {
  const [grants, setGrants] = useState<PermissionGrant[]>([]), [audit, setAudit] = useState<PermissionAuditEntry[]>([]), [folders, setFolders] = useState<RagFolderDto[]>([]);
  const [grantsLimit, setGrantsLimit] = useState(50), [auditLimit, setAuditLimit] = useState(50);
  const [form, setForm] = useState({ appId: apps[0]?.id ?? "app-claude-code", scope: "read_ai_profile" as ContextPermissionScope, duration: "one_hour" as PermissionDuration, folder: "", budget: "" });
  const loadSeqRef = useRef(0), op = useKeyedAsync();
  const load = useCallback(async () => {
    const seq = ++loadSeqRef.current;
    const [g, a] = await Promise.all([cloakIpc.listPermissionGrants(), cloakIpc.listPermissionAudit()]);
    if (loadSeqRef.current !== seq) return;
    setGrants(g); setAudit(a);
  }, []);

  useEffect(() => { void cloakIpc.listRagFolders().then(setFolders).catch(() => {}); }, []);
  useEffect(() => { if (apps.length > 0 && !apps.some((a) => a.id === form.appId)) setForm((p) => ({ ...p, appId: apps[0].id })); }, [apps, form.appId]);
  useEffect(() => { void load().catch((e) => op.setError(errText(e))); }, [load]);

  const handleGrant = () => void op.run("grant", async () => {
    let budgetMicroUsd: number | null = null;
    if (form.budget.trim()) { const parsed = parseUsdToMicro(form.budget.trim()); if (parsed === null || parsed <= 0) throw new Error("Enter a valid positive USD cap (e.g. 0.50) or leave blank."); budgetMicroUsd = parsed; }
    const appName = apps.find((a) => a.id === form.appId)?.name ?? "Connected App";
    await cloakIpc.grantContextPermission(form.appId, form.scope, form.duration, [], appName, form.scope === "write_drafts" && form.folder ? form.folder : null, budgetMicroUsd);
    setForm((p) => ({ ...p, budget: "" })); await load(); onGrantsChanged?.(); onAnnounce(`Granted ${form.scope.replaceAll("_", " ")} to ${appName}.`);
  });

  return (
    <div className="space-y-4">
      <SectionCard headingId="context-api-heading" title="Personal Permission Center & Local Context API" icon={<KeyRound aria-hidden="true" className="h-4 w-4 text-info" />}
        badge={<StatusPill tone="green">Host Loopback Only</StatusPill>} className="p-5 space-y-3.5"
        subtitle="Connected coding agents can read approved local context over REST or Streamable HTTP MCP with your explicit approval. Never exposed inside the Sealed VM."
        actions={<><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => void onPreviewHud()}><BellRing aria-hidden="true" className="h-3.5 w-3.5" />Test Permission HUD</button><button type="button" disabled={op.isBusy("load")} className="cloak-btn-secondary inline-flex items-center gap-1" onClick={() => void op.run("load", load)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${op.isBusy("load") ? "animate-spin" : ""}`} />Refresh</button></>}>
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <CopySnippet label="Local Context REST base" value={`http://127.0.0.1:${doorPort}/v1/context/capabilities`} />
          <CopySnippet label="Streamable HTTP MCP endpoint" value={`http://127.0.0.1:${doorPort}/v1/context/mcp`} />
        </div>
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <ScopeList title="Grantable scopes (prompted on demand)" icon={<ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 text-ok" />} items={GRANTABLE} />
          <ScopeList title="Permanently hard-blocked scopes" icon={<ShieldBan aria-hidden="true" className="h-3.5 w-3.5" />} items={HARD_BLOCKED} blocked />
        </div>
      </SectionCard>

      <SectionCard headingId="active-grants-heading" title={`Active Grants (${formatInt(grants.length)})`} actions={<span className="text-[11.5px] text-muted">Unmatched requests pop up the 25s fail-closed HUD.</span>} className="p-5 space-y-3.5">
        <div className="flex flex-wrap items-center gap-2">
          <select aria-label="Connected app for permission grant" value={form.appId} onChange={(e) => setForm((p) => ({ ...p, appId: e.target.value }))} className="cloak-input max-w-full w-full sm:w-auto">{apps.length > 0 ? apps.map((a) => <option key={a.id} value={a.id}>{a.name}</option>) : <option value="app-claude-code">Claude Code</option>}</select>
          <select aria-label="Permission scope to grant" value={form.scope} onChange={(e) => setForm((p) => ({ ...p, scope: e.target.value as ContextPermissionScope }))} className="cloak-input max-w-full w-full sm:w-auto">{GRANTABLE.map(([id, t]) => <option key={id} value={id}>{t}</option>)}</select>
          <select aria-label="Permission duration" value={form.duration} onChange={(e) => setForm((p) => ({ ...p, duration: e.target.value as PermissionDuration }))} className="cloak-input max-w-full w-full sm:w-auto"><option value="once">Once (5m / 1 use)</option><option value="one_hour">1 hour</option><option value="until_revoked">Until revoked</option></select>
          {form.scope === "write_drafts" && <select aria-label="Approved draft output folder" value={form.folder} onChange={(e) => setForm((p) => ({ ...p, folder: e.target.value }))} className="cloak-input max-w-full w-full sm:w-auto"><option value="">Drafts → Private Inbox</option>{folders.map((f) => <option key={f.id} value={f.path}>Drafts → {f.name}</option>)}</select>}
          <input aria-label="Temporary inference spend cap in USD (optional)" value={form.budget} onChange={(e) => setForm((p) => ({ ...p, budget: e.target.value }))} placeholder="Temp cap $ (e.g. 0.50)" className="cloak-input max-w-full w-full sm:w-[150px] tabular-nums" />
          <button type="button" className="cloak-btn-primary inline-flex items-center gap-1" disabled={op.isBusy("grant")} onClick={handleGrant}><Plus aria-hidden="true" className="h-3.5 w-3.5" />Grant</button>
        </div>
        {op.error && <p role="alert" className="text-[12px] text-err">{op.error}</p>}
        {!grants.length ? <p className="py-3 text-[12.5px] text-muted">No active grants. Connected apps must request permission interactively.</p> : (
          <>
            <ul className="space-y-2">{grants.slice(0, grantsLimit).map((g) => (
              <li key={g.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[9px] bg-subtle border border-hairline p-3">
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="min-w-0 [overflow-wrap:anywhere] text-[13px] font-semibold" title={g.appName}>{g.appName}</span>
                    <StatusPill tone="green">{g.scope.replaceAll("_", " ")}</StatusPill>
                    <StatusPill tone="neutral">{g.duration.replaceAll("_", " ")}</StatusPill>
                    {doorPaused ? <StatusPill tone="amber">Incognito paused</StatusPill> : apps.find((a) => a.id === g.appId)?.paused && <StatusPill tone="amber">App paused</StatusPill>}
                    {typeof g.inferenceBudgetMicroUsd === "number" && <StatusPill tone="amber">Cap {formatMicroUsd(g.inferenceSpentMicroUsd ?? 0)} / {formatMicroUsd(g.inferenceBudgetMicroUsd)}</StatusPill>}
                    {g.allowedOutputFolder && <StatusPill tone="neutral">Output folder pinned</StatusPill>}
                  </div>
                  <p className="text-[11.5px] text-sec">Granted {formatRelativeTime(g.grantedAt)}{g.expiresAt ? ` · Expires ${formatDateTime(g.expiresAt)}` : " · Active until revoked"}</p>
                </div>
                <button type="button" disabled={op.isBusy(`revoke:${g.id}`) || op.isBusy("grant")} className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1 text-[11.5px]" onClick={() => void op.run(`revoke:${g.id}`, async () => { await cloakIpc.revokeContextPermission(g.id); await load(); onGrantsChanged?.(); onAnnounce(`Revoked ${g.scope.replaceAll("_", " ")} for ${g.appName}.`); })}><Trash2 aria-hidden="true" className="h-3 w-3" />Revoke</button>
              </li>
            ))}</ul>
            <ShowMoreFooter shown={grantsLimit} total={grants.length} onMore={() => setGrantsLimit((n) => n + 50)} />
          </>
        )}
      </SectionCard>

      <SectionCard headingId="perm-audit-heading" title={`Permission Audit Log (${formatInt(audit.length)})`} icon={<Lock aria-hidden="true" className="h-4 w-4 text-sec" />} className="p-5 space-y-3">
        {!audit.length ? <p className="text-[12.5px] text-muted">No permission events recorded yet.</p> : (
          <>
            <ul className="max-h-60 space-y-1.5 overflow-y-auto overscroll-contain">{audit.slice(0, auditLimit).map((a) => (
              <li key={a.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] bg-subtle border border-hairline px-3 py-2 text-[12px]">
                <div className="min-w-0 flex-1"><div className="flex flex-wrap items-center gap-1.5"><span className="min-w-0 [overflow-wrap:anywhere] font-semibold" title={a.appName}>{a.appName}</span><StatusPill tone={a.decision === "allowed" ? "green" : a.decision === "revoked" ? "amber" : "red"}>{a.decision.replaceAll("_", " ")}</StatusPill><span className="font-mono-cloak text-[11px] text-sec">{a.scope}</span></div><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]" title={a.detail}>{a.detail}</p></div>
                <span className="shrink-0 text-[11px] text-muted">{formatRelativeTime(a.timestamp)}</span>
              </li>
            ))}</ul>
            <ShowMoreFooter shown={auditLimit} total={audit.length} onMore={() => setAuditLimit((n) => n + 50)} />
          </>
        )}
      </SectionCard>
    </div>
  );
}
