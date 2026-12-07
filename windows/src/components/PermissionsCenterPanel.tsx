import { useCallback, useEffect, useState } from "react";
import {
  BellRing,
  KeyRound,
  Lock,
  Plus,
  RefreshCw,
  ShieldBan,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import {
  formatMicroUsd,
  formatRelativeTime,
  parseUsdToMicro,
  type ConnectedAppDto,
  type ContextPermissionScope,
  type PermissionAuditEntry,
  type PermissionDuration,
  type PermissionGrant,
  type RagFolderDto,
} from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { parityIpc } from "../lib/parityIpc";
import { CopySnippet, StatusPill } from "./Controls";

const GRANTABLE_SCOPES: Array<{ id: ContextPermissionScope; title: string; endpoint: string }> = [
  { id: "read_library_files", title: "Read approved library files", endpoint: "POST /v1/context/search" },
  { id: "read_ai_profile", title: "Read Portable AI Profile", endpoint: "GET /v1/context/profile" },
  { id: "read_memory", title: "Read local memory", endpoint: "GET /v1/context/memory" },
  { id: "read_projects", title: "Read saved projects", endpoint: "GET /v1/context/projects" },
  { id: "write_drafts", title: "Write drafts to approved output", endpoint: "POST /v1/context/drafts" },
];

const HARD_BLOCKED_SCOPES: Array<{ id: ContextPermissionScope; title: string; endpoint: string }> = [
  { id: "read_financial_info", title: "Read financial & wallet info", endpoint: "/v1/context/financial → 403" },
  { id: "external_publication", title: "Publish or post externally", endpoint: "/v1/context/publish → 403" },
];

export function PermissionsCenterPanel({
  doorPort,
  apps,
  onPreviewHud,
  onAnnounce,
}: {
  doorPort: number;
  apps: ConnectedAppDto[];
  onPreviewHud: () => Promise<void>;
  onAnnounce: (msg: string) => void;
}) {
  const [grants, setGrants] = useState<PermissionGrant[]>([]);
  const [audit, setAudit] = useState<PermissionAuditEntry[]>([]);
  const [selectedAppId, setSelectedAppId] = useState(apps[0]?.id ?? "app-claude-code");
  const [selectedScope, setSelectedScope] = useState<ContextPermissionScope>("read_ai_profile");
  const [selectedDuration, setSelectedDuration] = useState<PermissionDuration>("one_hour");
  const [outputFolder, setOutputFolder] = useState("");
  const [budgetUsd, setBudgetUsd] = useState("");
  const [folders, setFolders] = useState<RagFolderDto[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void cloakIpc.listRagFolders().then(setFolders).catch(() => {});
  }, []);

  useEffect(() => {
    if (apps.length > 0 && !apps.some((a) => a.id === selectedAppId)) {
      setSelectedAppId(apps[0].id);
    }
  }, [apps, selectedAppId]);

  const load = useCallback(async () => {
    try {
      const [nextGrants, nextAudit] = await Promise.all([
        parityIpc.listPermissionGrants(),
        parityIpc.listPermissionAudit(),
      ]);
      setGrants(nextGrants);
      setAudit(nextAudit);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleGrant = async () => {
    setBusy(true);
    setError(null);
    try {
      let budgetMicroUsd: number | null = null;
      if (budgetUsd.trim()) {
        const parsed = parseUsdToMicro(budgetUsd.trim());
        if (parsed === null || parsed <= 0) {
          throw new Error("Enter a valid positive USD cap (e.g. 0.50) or leave blank.");
        }
        budgetMicroUsd = parsed;
      }
      const appName = apps.find((a) => a.id === selectedAppId)?.name ?? "Connected App";
      await parityIpc.grantContextPermission(
        selectedAppId,
        selectedScope,
        selectedDuration,
        [],
        appName,
        selectedScope === "write_drafts" && outputFolder ? outputFolder : null,
        budgetMicroUsd
      );
      setBudgetUsd("");
      await load();
      onAnnounce(`Granted ${selectedScope.replaceAll("_", " ")} to ${appName}.`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      {/* Local Context API & Streamable HTTP MCP */}
      <section aria-labelledby="context-api-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <div className="flex items-center gap-2">
              <KeyRound aria-hidden="true" className="h-4 w-4" style={{ color: "var(--status-blue)" }} />
              <h2 id="context-api-heading" className="text-[15px] font-semibold">
                Personal Permission Center &amp; Local Context API
              </h2>
              <StatusPill tone="green">Host Loopback Only</StatusPill>
            </div>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Connected coding agents can read approved local context over REST or Streamable HTTP MCP with your explicit approval. Never exposed inside the Sealed VM.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              onClick={() => void onPreviewHud()}
            >
              <BellRing aria-hidden="true" className="h-3.5 w-3.5" />
              Test Permission HUD
            </button>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1"
              onClick={() => void load()}
            >
              <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
              Refresh
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <CopySnippet
            label="Local Context REST base"
            value={`http://127.0.0.1:${doorPort}/v1/context/capabilities`}
          />
          <CopySnippet
            label="Streamable HTTP MCP endpoint"
            value={`http://127.0.0.1:${doorPort}/v1/context/mcp`}
          />
        </div>

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <div
            className="rounded-[9px] p-3 space-y-1.5"
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            <p className="flex items-center gap-1.5 text-[12px] font-semibold">
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
              Grantable scopes (prompted on demand)
            </p>
            <ul className="space-y-1 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              {GRANTABLE_SCOPES.map((s) => (
                <li key={s.id} className="flex items-center justify-between gap-2">
                  <span>{s.title}</span>
                  <code className="font-mono-cloak text-[10.5px]" style={{ color: "var(--text-muted)" }}>
                    {s.endpoint}
                  </code>
                </li>
              ))}
            </ul>
          </div>

          <div
            className="rounded-[9px] p-3 space-y-1.5"
            style={{ background: "var(--status-red-bg)", border: "1px solid var(--status-red-border)" }}
          >
            <p className="flex items-center gap-1.5 text-[12px] font-semibold" style={{ color: "var(--status-red)" }}>
              <ShieldBan aria-hidden="true" className="h-3.5 w-3.5" />
              Permanently hard-blocked scopes
            </p>
            <ul className="space-y-1 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              {HARD_BLOCKED_SCOPES.map((s) => (
                <li key={s.id} className="flex items-center justify-between gap-2">
                  <span>{s.title}</span>
                  <code className="font-mono-cloak text-[10.5px]" style={{ color: "var(--status-red)" }}>
                    {s.endpoint}
                  </code>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </section>

      {/* Active Grants + Manual Grant Form */}
      <section aria-labelledby="active-grants-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex items-center justify-between gap-2">
          <h3 id="active-grants-heading" className="text-[14px] font-semibold">
            Active Grants ({grants.length})
          </h3>
          <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
            Unmatched requests pop up the 25s fail-closed HUD.
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label="Connected app for permission grant"
            value={selectedAppId}
            onChange={(e) => setSelectedAppId(e.target.value)}
            className="cloak-input"
          >
            {apps.length > 0 ? (
              apps.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))
            ) : (
              <option value="app-claude-code">Claude Code</option>
            )}
          </select>
          <select
            aria-label="Permission scope to grant"
            value={selectedScope}
            onChange={(e) => setSelectedScope(e.target.value as ContextPermissionScope)}
            className="cloak-input"
          >
            {GRANTABLE_SCOPES.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
              </option>
            ))}
          </select>
          <select
            aria-label="Permission duration"
            value={selectedDuration}
            onChange={(e) => setSelectedDuration(e.target.value as PermissionDuration)}
            className="cloak-input"
          >
            <option value="once">Once (5m / 1 use)</option>
            <option value="one_hour">1 hour</option>
            <option value="until_revoked">Until revoked</option>
          </select>
          {selectedScope === "write_drafts" && (
            <select
              aria-label="Approved draft output folder"
              value={outputFolder}
              onChange={(e) => setOutputFolder(e.target.value)}
              className="cloak-input"
            >
              <option value="">Drafts → Private Inbox</option>
              {folders.map((f) => (
                <option key={f.id} value={f.path}>
                  Drafts → {f.name}
                </option>
              ))}
            </select>
          )}
          <input
            aria-label="Temporary inference spend cap in USD (optional)"
            value={budgetUsd}
            onChange={(e) => setBudgetUsd(e.target.value)}
            placeholder="Temp cap $ (e.g. 0.50)"
            className="cloak-input w-[150px] tabular-nums"
          />
          <button
            type="button"
            className="cloak-btn-primary inline-flex items-center gap-1"
            disabled={busy}
            onClick={() => void handleGrant()}
          >
            <Plus aria-hidden="true" className="h-3.5 w-3.5" />
            Grant
          </button>
        </div>

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        {grants.length === 0 ? (
          <p className="py-3 text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            No active grants. Connected apps must request permission interactively.
          </p>
        ) : (
          <ul className="space-y-2">
            {grants.map((g) => (
              <li
                key={g.id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-[9px] p-3"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[13px] font-semibold">{g.appName}</span>
                    <StatusPill tone="green">{g.scope.replaceAll("_", " ")}</StatusPill>
                    <StatusPill tone="neutral">{g.duration.replaceAll("_", " ")}</StatusPill>
                    {typeof g.inferenceBudgetMicroUsd === "number" && (
                      <StatusPill tone="amber">
                        Cap {formatMicroUsd(g.inferenceSpentMicroUsd ?? 0)} / {formatMicroUsd(g.inferenceBudgetMicroUsd)}
                      </StatusPill>
                    )}
                    {g.allowedOutputFolder && (
                      <StatusPill tone="neutral">Output folder pinned</StatusPill>
                    )}
                  </div>
                  <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    Granted {formatRelativeTime(g.grantedAt)}
                    {g.expiresAt ? ` · Expires ${new Date(g.expiresAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}` : " · Active until revoked"}
                  </p>
                </div>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                  onClick={() => {
                    void parityIpc.revokeContextPermission(g.id).then(async () => {
                      await load();
                      onAnnounce(`Revoked ${g.scope.replaceAll("_", " ")} for ${g.appName}.`);
                    });
                  }}
                >
                  <Trash2 aria-hidden="true" className="h-3 w-3" />
                  Revoke
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* Redacted Permission Audit Log */}
      <section aria-labelledby="perm-audit-heading" className="cloak-card p-5 space-y-3">
        <div className="flex items-center gap-2">
          <Lock aria-hidden="true" className="h-4 w-4" style={{ color: "var(--text-secondary)" }} />
          <h3 id="perm-audit-heading" className="text-[14px] font-semibold">
            Permission Audit Log ({audit.length})
          </h3>
        </div>
        {audit.length === 0 ? (
          <p className="text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            No permission events recorded yet.
          </p>
        ) : (
          <ul className="max-h-60 space-y-1.5 overflow-y-auto overscroll-contain">
            {audit.map((a) => (
              <li
                key={a.id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] px-3 py-2 text-[12px]"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-semibold">{a.appName}</span>
                    <StatusPill
                      tone={a.decision === "allowed" ? "green" : a.decision === "revoked" ? "amber" : "red"}
                    >
                      {a.decision.replaceAll("_", " ")}
                    </StatusPill>
                    <span className="font-mono-cloak text-[11px]" style={{ color: "var(--text-secondary)" }}>
                      {a.scope}
                    </span>
                  </div>
                  <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    {a.detail}
                  </p>
                </div>
                <span className="shrink-0 text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {formatRelativeTime(a.timestamp)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
