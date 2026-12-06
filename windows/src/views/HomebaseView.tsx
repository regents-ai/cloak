import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Archive,
  Check,
  CheckCircle2,
  Copy,
  FilePlus2,
  FolderOutput,
  Inbox,
  KeyRound,
  Lock,
  Plus,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  Upload,
  UserCheck,
  X,
} from "lucide-react";
import {
  formatMicroUsd,
  formatRelativeTime,
  parseUsdToMicro,
  type AppStateSnapshot,
  type ConnectedAppDto,
  type RagFolderDto,
} from "../types/cloak";
import {
  AI_PROFILE_CATEGORY_META,
  ALL_AI_PROFILE_CATEGORIES,
  GRANTABLE_PERMISSION_SCOPES,
  HARD_BLOCKED_PERMISSION_SCOPES,
  PERMISSION_SCOPE_META,
  type AIProfileCategory,
  type AgentPermissionScope,
  type FirewallDemoResultDto,
  type IntelligenceExportResultDto,
  type IntelligenceRestoreResultDto,
  type PermissionDuration,
  type PermissionGrantDto,
  type PermissionsSnapshotDto,
  type PrivateInboxItemDto,
  type ProfileSnapshotDto,
} from "../types/homebase";
import { buildContextMcpSnippet, homebaseIpc } from "../lib/homebaseIpc";
import { isTauriRuntime } from "../lib/ipc";
import {
  CopySnippet,
  Disclosure,
  SegmentedControl,
  StatusPill,
  Switch,
} from "../components/Controls";

type HomebaseTab = "profile" | "inbox" | "permissions" | "backup";

interface HomebaseViewProps {
  state: AppStateSnapshot;
  apps: ConnectedAppDto[];
  folders: RagFolderDto[];
  initialTab?: HomebaseTab;
  onRefreshAll: () => Promise<void>;
  onRefreshFolders: () => Promise<RagFolderDto[]>;
  onOpenApps: () => void;
  onAnnounce: (msg: string) => void;
}

function formatGrantStatus(grant: PermissionGrantDto): {
  active: boolean;
  label: string;
  tone: "green" | "amber" | "neutral";
} {
  if (grant.revokedAt) {
    return { active: false, label: "Revoked", tone: "neutral" };
  }
  if (typeof grant.remainingUses === "number" && grant.remainingUses <= 0) {
    return { active: false, label: "Used", tone: "neutral" };
  }
  if (grant.expiresAt && new Date(grant.expiresAt).getTime() <= Date.now()) {
    return { active: false, label: "Expired", tone: "neutral" };
  }
  if (typeof grant.remainingUses === "number") {
    return {
      active: true,
      label: `${grant.remainingUses} use left`,
      tone: "amber",
    };
  }
  if (grant.expiresAt) {
    const mins = Math.max(
      1,
      Math.ceil((new Date(grant.expiresAt).getTime() - Date.now()) / 60_000)
    );
    return { active: true, label: `Expires in ${mins}m`, tone: "green" };
  }
  return { active: true, label: "Until revoked", tone: "green" };
}

export default function HomebaseView({
  state,
  apps,
  folders,
  initialTab = "profile",
  onRefreshAll,
  onRefreshFolders,
  onOpenApps,
  onAnnounce,
}: HomebaseViewProps) {
  const native = isTauriRuntime();
  const [tab, setTab] = useState<HomebaseTab>(initialTab);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Profile state
  const [profileSnap, setProfileSnap] = useState<ProfileSnapshotDto | null>(null);
  const [categoryFilter, setCategoryFilter] = useState<AIProfileCategory | "all">("all");
  const [newCategory, setNewCategory] = useState<AIProfileCategory>("how_i_work");
  const [newItemText, setNewItemText] = useState("");
  const [showDismissed, setShowDismissed] = useState(false);

  // Inbox state
  const [inboxItems, setInboxItems] = useState<PrivateInboxItemDto[]>([]);
  const [inboxTitle, setInboxTitle] = useState("");
  const [inboxBody, setInboxBody] = useState("");
  const [triageCategoryById, setTriageCategoryById] = useState<
    Record<string, AIProfileCategory>
  >({});
  const [triageFolderById, setTriageFolderById] = useState<Record<string, string>>({});

  // Permissions state
  const [permSnap, setPermSnap] = useState<PermissionsSnapshotDto | null>(null);
  const [grantAppId, setGrantAppId] = useState("");
  const [grantScopes, setGrantScopes] = useState<AgentPermissionScope[]>([
    "read_ai_profile",
    "read_library_files",
  ]);
  const [grantCategories, setGrantCategories] = useState<AIProfileCategory[]>([
    ...ALL_AI_PROFILE_CATEGORIES,
  ]);
  const [grantFolderPath, setGrantFolderPath] = useState("");
  const [grantOutputFolder, setGrantOutputFolder] = useState("");
  const [grantBudgetUsd, setGrantBudgetUsd] = useState("");
  const [grantPurpose, setGrantPurpose] = useState("");
  const [grantDuration, setGrantDuration] = useState<PermissionDuration>("one_hour");
  const [mcpOpen, setMcpOpen] = useState(false);
  const [auditOpen, setAuditOpen] = useState(false);

  // Backup + Demo 03 state
  const [backupPassword, setBackupPassword] = useState("");
  const [includeInbox, setIncludeInbox] = useState(true);
  const [mergeProfileOnRestore, setMergeProfileOnRestore] = useState(true);
  const [lastExport, setLastExport] = useState<IntelligenceExportResultDto | null>(null);
  const [lastRestore, setLastRestore] = useState<IntelligenceRestoreResultDto | null>(null);
  const [firewallDemo, setFirewallDemo] = useState<FirewallDemoResultDto | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const [prof, inbox, perms] = await Promise.all([
        homebaseIpc.getProfile(),
        homebaseIpc.listInbox(),
        homebaseIpc.getPermissions(),
      ]);
      setProfileSnap(prof);
      setInboxItems(inbox);
      setPermSnap(perms);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    if (!grantAppId && apps.length > 0) {
      setGrantAppId(apps[0].id);
    }
  }, [apps, grantAppId]);

  const runAction = useCallback(
    async (work: () => Promise<void>) => {
      if (busy) return;
      setBusy(true);
      setError(null);
      try {
        await work();
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [busy]
  );

  const pendingProfileItems = useMemo(
    () =>
      profileSnap?.profile.items.filter((i) => i.reviewState === "pending") ?? [],
    [profileSnap]
  );

  const approvedProfileItems = useMemo(() => {
    if (!profileSnap) return [];
    return profileSnap.profile.items.filter(
      (i) =>
        i.reviewState === "approved" &&
        (categoryFilter === "all" || i.category === categoryFilter)
    );
  }, [profileSnap, categoryFilter]);

  const dismissedProfileItems = useMemo(
    () =>
      profileSnap?.profile.items.filter((i) => i.reviewState === "dismissed") ?? [],
    [profileSnap]
  );

  const untriagedInboxCount = useMemo(
    () => inboxItems.filter((i) => i.status === "inbox").length,
    [inboxItems]
  );

  const activeGrantsCount = useMemo(
    () =>
      (permSnap?.grants ?? []).filter((g) => formatGrantStatus(g).active).length,
    [permSnap]
  );

  const mcpSnippet = useMemo(
    () =>
      buildContextMcpSnippet(
        permSnap?.mcpUrl ?? `http://127.0.0.1:${state.doorPort}/v1/context/mcp`
      ),
    [permSnap, state.doorPort]
  );

  const toggleSharedCategory = (cat: AIProfileCategory) => {
    if (!profileSnap) return;
    const current = new Set(profileSnap.sharedCategories);
    if (current.has(cat)) {
      current.delete(cat);
    } else {
      current.add(cat);
    }
    void runAction(async () => {
      const next = await homebaseIpc.updateProfileSettings({
        sharedCategories: Array.from(current),
      });
      setProfileSnap(next);
      onAnnounce("Updated shared AI Profile categories");
    });
  };

  const toggleGrantScope = (scope: AgentPermissionScope) => {
    setGrantScopes((prev) =>
      prev.includes(scope) ? prev.filter((s) => s !== scope) : [...prev, scope]
    );
  };

  const toggleGrantCategory = (cat: AIProfileCategory) => {
    setGrantCategories((prev) =>
      prev.includes(cat) ? prev.filter((c) => c !== cat) : [...prev, cat]
    );
  };

  return (
    <div className="mx-auto max-w-[880px] space-y-5 pb-10">
      {/* Header */}
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="space-y-1">
          <h1 className="text-[20px] font-semibold tracking-tight">AI Homebase</h1>
          <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            Own your Portable AI Profile, Private Inbox, Agent Permissions, and encrypted intelligence backups locally on this PC.
          </p>
        </div>
        <button
          type="button"
          className="cloak-btn-secondary inline-flex items-center gap-1.5"
          disabled={busy}
          onClick={() =>
            void runAction(async () => {
              await loadAll();
              onAnnounce("Refreshed AI Homebase");
            })
          }
        >
          <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
          <span>Refresh</span>
        </button>
      </div>

      {/* Primary Section Tabs */}
      <SegmentedControl<HomebaseTab>
        ariaLabel="AI Homebase sections"
        value={tab}
        onChange={setTab}
        options={[
          {
            value: "profile",
            label:
              profileSnap && profileSnap.pendingCount > 0
                ? `AI Profile (${profileSnap.pendingCount} review)`
                : "AI Profile",
          },
          {
            value: "inbox",
            label:
              untriagedInboxCount > 0
                ? `Private Inbox (${untriagedInboxCount})`
                : "Private Inbox",
          },
          {
            value: "permissions",
            label:
              activeGrantsCount > 0
                ? `Permissions (${activeGrantsCount})`
                : "Permissions",
          },
          { value: "backup", label: "v2 Backup & Verify" },
        ]}
      />

      {error && (
        <div
          role="alert"
          className="flex items-start justify-between gap-3 rounded-[8px] px-3.5 py-2.5 text-[12.5px]"
          style={{
            background: "var(--status-red-bg)",
            border: "1px solid var(--status-red-border)",
            color: "var(--status-red)",
          }}
        >
          <span>{error}</span>
          <button
            type="button"
            aria-label="Dismiss error"
            className="cursor-pointer opacity-80 hover:opacity-100"
            onClick={() => setError(null)}
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      )}

      {/* ================================================================= */}
      {/* TAB 1: PORTABLE AI PROFILE                                        */}
      {/* ================================================================= */}
      {tab === "profile" && (
        <div className="space-y-4">
          {/* Top summary & import bar */}
          <section className="cloak-card p-5 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <h2 className="text-[14.5px] font-semibold">Portable AI Profile</h2>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Stored locally in owner-only files. Imported ChatGPT &amp; Claude history always lands in the Review Queue first.
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={busy || !native}
                  onClick={() =>
                    void runAction(async () => {
                      const res = await homebaseIpc.importConversationsDialog();
                      if (res.cancelled) return;
                      setProfileSnap(res.snapshot);
                      onAnnounce(
                        `Imported ${res.conversationsParsed} conversations — ${res.candidatesStaged} staged for review`
                      );
                    })
                  }
                >
                  <Upload aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Import ChatGPT / Claude JSON…</span>
                </button>
                <button
                  type="button"
                  className="cloak-btn-secondary inline-flex items-center gap-1.5"
                  disabled={busy}
                  onClick={() =>
                    void runAction(async () => {
                      const md = await homebaseIpc.exportProfileMarkdown();
                      await navigator.clipboard.writeText(md);
                      onAnnounce("Copied approved AI Profile as Markdown");
                    })
                  }
                >
                  <Copy aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Copy Markdown</span>
                </button>
              </div>
            </div>

            {/* 5-Category Cards */}
            <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-5">
              {ALL_AI_PROFILE_CATEGORIES.map((cat) => {
                const meta = AI_PROFILE_CATEGORY_META[cat];
                const count = profileSnap?.categoryCounts[cat] ?? 0;
                const selected = categoryFilter === cat;
                const shared = profileSnap?.sharedCategories.includes(cat) ?? true;
                return (
                  <div
                    key={cat}
                    className="rounded-[8px] p-2.5 space-y-1.5 transition-colors"
                    style={{
                      background: selected ? "var(--bg-active)" : "var(--bg-card-subtle)",
                      border: `1px solid ${selected ? "var(--border-strong)" : "var(--border-hairline)"}`,
                    }}
                  >
                    <button
                      type="button"
                      onClick={() =>
                        setCategoryFilter((prev) => (prev === cat ? "all" : cat))
                      }
                      className="w-full text-left cursor-pointer"
                    >
                      <div className="flex items-baseline justify-between gap-1">
                        <span className="text-[12px] font-semibold truncate">
                          {meta.title}
                        </span>
                        <span className="text-[14px] font-semibold tabular-nums">
                          {count}
                        </span>
                      </div>
                      <p
                        className="text-[11px] line-clamp-2 mt-0.5"
                        style={{ color: "var(--text-muted)" }}
                      >
                        {meta.subtitle}
                      </p>
                    </button>
                    <label
                      className="flex items-center gap-1.5 pt-1 text-[11px] cursor-pointer"
                      style={{
                        borderTop: "1px solid var(--border-hairline)",
                        color: "var(--text-secondary)",
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={shared}
                        disabled={busy}
                        onChange={() => toggleSharedCategory(cat)}
                      />
                      <span>Shareable</span>
                    </label>
                  </div>
                );
              })}
            </div>

            {/* Local Chat Sharing Toggle */}
            <div
              className="flex items-center justify-between gap-4 rounded-[8px] px-3.5 py-2.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="min-w-0">
                <p className="text-[12.5px] font-medium">
                  Include approved shareable items in Local AI Chat
                </p>
                <p className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  Strictly local models only — never automatically attached to cloud providers.
                </p>
              </div>
              <Switch
                label="Include approved shareable items in Local AI Chat"
                checked={profileSnap?.shareProfileWithLocalChat ?? false}
                disabled={busy}
                onChange={(next) =>
                  void runAction(async () => {
                    const updated = await homebaseIpc.updateProfileSettings({
                      shareProfileWithLocalChat: next,
                    });
                    setProfileSnap(updated);
                    onAnnounce(
                      next
                        ? "Local AI Chat will include approved AI Profile items"
                        : "AI Profile excluded from Local AI Chat"
                    );
                  })
                }
              />
            </div>
          </section>

          {/* Mandatory Review Queue */}
          {pendingProfileItems.length > 0 && (
            <section
              className="cloak-card p-5 space-y-3"
              style={{ borderColor: "var(--status-amber-border)" }}
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Sparkles
                    aria-hidden="true"
                    className="h-4 w-4"
                    style={{ color: "var(--status-amber)" }}
                  />
                  <h2 className="text-[14px] font-semibold">
                    Review Queue ({pendingProfileItems.length} pending)
                  </h2>
                </div>
                <StatusPill tone="amber">Hidden from agents until approved</StatusPill>
              </div>

              <div className="space-y-2.5">
                {pendingProfileItems.map((item) => (
                  <article
                    key={item.id}
                    className="rounded-[8px] p-3 space-y-2"
                    style={{
                      background: "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <StatusPill tone="neutral">
                          {AI_PROFILE_CATEGORY_META[item.category].title}
                        </StatusPill>
                        <span
                          className="text-[11.5px]"
                          style={{ color: "var(--text-muted)" }}
                        >
                          Source: {item.provenance.kind}
                          {item.provenance.sourceTitle
                            ? ` · ${item.provenance.sourceTitle}`
                            : ""}
                        </span>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <button
                          type="button"
                          className="cloak-btn-primary inline-flex items-center gap-1 !px-2.5 !py-1 text-[12px]"
                          disabled={busy}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.setProfileItemState(
                                item.id,
                                "approved"
                              );
                              setProfileSnap(next);
                              onAnnounce("Approved profile item");
                            })
                          }
                        >
                          <Check className="h-3.5 w-3.5" />
                          <span>Approve</span>
                        </button>
                        <button
                          type="button"
                          className="cloak-btn-secondary !px-2.5 !py-1 text-[12px]"
                          disabled={busy}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.setProfileItemState(
                                item.id,
                                "dismissed"
                              );
                              setProfileSnap(next);
                              onAnnounce("Dismissed candidate");
                            })
                          }
                        >
                          Dismiss
                        </button>
                      </div>
                    </div>
                    <p className="text-[13px]">{item.text}</p>
                    {item.provenance.quote && (
                      <blockquote
                        className="rounded-[6px] px-2.5 py-1.5 text-[11.5px] italic"
                        style={{
                          background: "var(--bg-input)",
                          color: "var(--text-secondary)",
                          borderLeft: "2px solid var(--border-strong)",
                        }}
                      >
                        “{item.provenance.quote}”
                      </blockquote>
                    )}
                    {item.provenance.flags.length > 0 && (
                      <p
                        className="text-[11px]"
                        style={{ color: "var(--status-amber)" }}
                      >
                        {item.provenance.flags.join(" · ")}
                      </p>
                    )}
                  </article>
                ))}
              </div>
            </section>
          )}

          {/* Add Manual Profile Item */}
          <section className="cloak-card p-5 space-y-3">
            <h2 className="text-[14px] font-semibold">Add profile item</h2>
            <form
              className="space-y-2.5"
              onSubmit={(e) => {
                e.preventDefault();
                if (!newItemText.trim()) return;
                void runAction(async () => {
                  const next = await homebaseIpc.addProfileItem(
                    newCategory,
                    newItemText.trim()
                  );
                  setProfileSnap(next);
                  setNewItemText("");
                  onAnnounce("Added to Portable AI Profile");
                });
              }}
            >
              <div className="flex flex-wrap gap-2">
                <select
                  aria-label="Profile category"
                  className="cloak-input"
                  value={newCategory}
                  disabled={busy}
                  onChange={(e) =>
                    setNewCategory(e.target.value as AIProfileCategory)
                  }
                >
                  {ALL_AI_PROFILE_CATEGORIES.map((cat) => (
                    <option key={cat} value={cat}>
                      {AI_PROFILE_CATEGORY_META[cat].title}
                    </option>
                  ))}
                </select>
                <input
                  className="cloak-input min-w-[240px] flex-1"
                  value={newItemText}
                  disabled={busy}
                  onChange={(e) => setNewItemText(e.target.value)}
                  placeholder={AI_PROFILE_CATEGORY_META[newCategory].placeholder}
                />
                <button
                  type="submit"
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                  disabled={busy || !newItemText.trim()}
                >
                  <Plus aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Add</span>
                </button>
              </div>
            </form>
          </section>

          {/* Approved Items List */}
          <section className="cloak-card p-5 space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-[14px] font-semibold">
                Approved items ({approvedProfileItems.length})
                {categoryFilter !== "all"
                  ? ` · ${AI_PROFILE_CATEGORY_META[categoryFilter].title}`
                  : ""}
              </h2>
              {categoryFilter !== "all" && (
                <button
                  type="button"
                  className="cloak-btn-secondary !px-2.5 !py-1 text-[11.5px]"
                  onClick={() => setCategoryFilter("all")}
                >
                  Show all categories
                </button>
              )}
            </div>

            {approvedProfileItems.length === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-muted)" }}>
                No approved items in this view yet. Add one above or import a ChatGPT / Claude conversation export.
              </p>
            ) : (
              <div className="space-y-2">
                {approvedProfileItems.map((item) => (
                  <div
                    key={item.id}
                    className="flex items-start justify-between gap-3 rounded-[8px] px-3 py-2.5"
                    style={{
                      background: "var(--bg-card-subtle)",
                      border: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <StatusPill tone="neutral">
                          {AI_PROFILE_CATEGORY_META[item.category].title}
                        </StatusPill>
                        <span
                          className="text-[11px]"
                          style={{ color: "var(--text-muted)" }}
                        >
                          {formatRelativeTime(item.updatedAt)}
                        </span>
                      </div>
                      <p className="text-[13px] break-words">{item.text}</p>
                    </div>
                    <button
                      type="button"
                      aria-label="Delete profile item"
                      disabled={busy}
                      className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] cursor-pointer hover:bg-[var(--bg-hover)]"
                      style={{ color: "var(--text-muted)" }}
                      onClick={() =>
                        void runAction(async () => {
                          const next = await homebaseIpc.deleteProfileItem(item.id);
                          setProfileSnap(next);
                          onAnnounce("Deleted profile item");
                        })
                      }
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ))}
              </div>
            )}

            {dismissedProfileItems.length > 0 && (
              <Disclosure
                title={`Dismissed candidates (${dismissedProfileItems.length})`}
                open={showDismissed}
                onToggle={() => setShowDismissed((v) => !v)}
              >
                <div className="space-y-2">
                  {dismissedProfileItems.map((item) => (
                    <div
                      key={item.id}
                      className="flex items-center justify-between gap-2 text-[12px]"
                    >
                      <span
                        className="truncate"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        [{AI_PROFILE_CATEGORY_META[item.category].title}] {item.text}
                      </span>
                      <div className="flex shrink-0 gap-1.5">
                        <button
                          type="button"
                          className="cloak-btn-secondary !px-2 !py-0.5 text-[11px]"
                          disabled={busy}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.setProfileItemState(
                                item.id,
                                "approved"
                              );
                              setProfileSnap(next);
                              onAnnounce("Restored item to approved profile");
                            })
                          }
                        >
                          Approve
                        </button>
                        <button
                          type="button"
                          className="cloak-btn-secondary !px-2 !py-0.5 text-[11px]"
                          disabled={busy}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.deleteProfileItem(item.id);
                              setProfileSnap(next);
                            })
                          }
                        >
                          Remove
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </Disclosure>
            )}
          </section>
        </div>
      )}

      {/* ================================================================= */}
      {/* TAB 2: PRIVATE INBOX                                              */}
      {/* ================================================================= */}
      {tab === "inbox" && (
        <div className="space-y-4">
          <section className="cloak-card p-5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <h2 className="text-[14.5px] font-semibold">Capture into Private Inbox</h2>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Owner-only local staging area excluded from search indexing. Credential files (.env, .pem, .key, .p12) are automatically refused.
                </p>
              </div>
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                disabled={busy || !native}
                onClick={() =>
                  void runAction(async () => {
                    const next = await homebaseIpc.captureInboxFileDialog();
                    if (next) {
                      setInboxItems(next);
                      onAnnounce("Imported file into Private Inbox");
                    }
                  })
                }
              >
                <FilePlus2 aria-hidden="true" className="h-3.5 w-3.5" />
                <span>Import text file…</span>
              </button>
            </div>

            <form
              className="space-y-2.5"
              onSubmit={(e) => {
                e.preventDefault();
                if (!inboxBody.trim()) return;
                void runAction(async () => {
                  const next = await homebaseIpc.captureInboxNote(
                    inboxTitle.trim() || null,
                    inboxBody.trim()
                  );
                  setInboxItems(next);
                  setInboxTitle("");
                  setInboxBody("");
                  onAnnounce("Saved note to Private Inbox");
                });
              }}
            >
              <input
                className="cloak-input w-full"
                value={inboxTitle}
                disabled={busy}
                onChange={(e) => setInboxTitle(e.target.value)}
                placeholder="Optional title (auto-derived from first line if blank)"
              />
              <textarea
                rows={3}
                className="cloak-input w-full resize-y"
                value={inboxBody}
                disabled={busy}
                onChange={(e) => setInboxBody(e.target.value)}
                placeholder="Paste a rough note, meeting excerpt, or clipboard draft to triage later…"
              />
              <div className="flex justify-end">
                <button
                  type="submit"
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                  disabled={busy || !inboxBody.trim()}
                >
                  <Inbox aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Save to Private Inbox</span>
                </button>
              </div>
            </form>
          </section>

          <section className="cloak-card p-5 space-y-3">
            <h2 className="text-[14px] font-semibold">
              Inbox items ({inboxItems.length})
            </h2>
            {inboxItems.length === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-muted)" }}>
                Private Inbox is empty. Capture a note above or let an authorized agent write a draft via Context API.
              </p>
            ) : (
              <div className="space-y-3">
                {inboxItems.map((item) => {
                  const targetCat = triageCategoryById[item.id] ?? "what_ive_learned";
                  const targetFolder =
                    triageFolderById[item.id] ?? folders[0]?.id ?? "";
                  return (
                    <article
                      key={item.id}
                      className="rounded-[8px] p-3.5 space-y-2.5"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-2">
                            <h3 className="text-[13.5px] font-semibold break-words">
                              {item.title}
                            </h3>
                            <StatusPill
                              tone={item.status === "inbox" ? "amber" : "green"}
                            >
                              {item.status === "inbox" ? "Untriaged" : "Triaged"}
                            </StatusPill>
                            {item.detailBadge && (
                              <StatusPill tone="neutral">{item.detailBadge}</StatusPill>
                            )}
                          </div>
                          <p
                            className="text-[11px]"
                            style={{ color: "var(--text-muted)" }}
                          >
                            {item.source}
                            {item.sourceName ? ` · ${item.sourceName}` : ""} ·{" "}
                            {formatRelativeTime(item.createdAt)}
                          </p>
                        </div>
                        <button
                          type="button"
                          aria-label="Delete inbox item"
                          disabled={busy}
                          className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer hover:bg-[var(--bg-hover)]"
                          style={{ color: "var(--text-muted)" }}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.deleteInboxItem(item.id);
                              setInboxItems(next);
                              onAnnounce("Deleted inbox item");
                            })
                          }
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>

                      <p className="whitespace-pre-wrap break-words text-[12.5px]">
                        {item.body}
                      </p>

                      {item.promotedTo.length > 0 && (
                        <p
                          className="text-[11.5px]"
                          style={{ color: "var(--status-green)" }}
                        >
                          Promoted to: {item.promotedTo.join(" · ")}
                        </p>
                      )}

                      {/* Triage Action Bar */}
                      <div
                        className="flex flex-wrap items-center gap-2 pt-2"
                        style={{ borderTop: "1px solid var(--border-hairline)" }}
                      >
                        <div className="flex items-center gap-1.5">
                          <select
                            aria-label="Profile review category"
                            className="cloak-input !py-1 text-[12px]"
                            value={targetCat}
                            disabled={busy}
                            onChange={(e) =>
                              setTriageCategoryById((prev) => ({
                                ...prev,
                                [item.id]: e.target.value as AIProfileCategory,
                              }))
                            }
                          >
                            {ALL_AI_PROFILE_CATEGORIES.map((c) => (
                              <option key={c} value={c}>
                                {AI_PROFILE_CATEGORY_META[c].title}
                              </option>
                            ))}
                          </select>
                          <button
                            type="button"
                            className="cloak-btn-secondary !px-2.5 !py-1 text-[12px]"
                            disabled={busy}
                            onClick={() =>
                              void runAction(async () => {
                                const next = await homebaseIpc.triageInboxToProfile(
                                  item.id,
                                  targetCat
                                );
                                setInboxItems(next);
                                setProfileSnap(await homebaseIpc.getProfile());
                                onAnnounce("Staged into AI Profile Review Queue");
                              })
                            }
                          >
                            Stage to Profile
                          </button>
                        </div>

                        <button
                          type="button"
                          className="cloak-btn-secondary !px-2.5 !py-1 text-[12px]"
                          disabled={busy}
                          onClick={() =>
                            void runAction(async () => {
                              const next = await homebaseIpc.triageInboxToMemory(item.id);
                              setInboxItems(next);
                              onAnnounce("Appended to local MEMORY.md");
                            })
                          }
                        >
                          Append to MEMORY.md
                        </button>

                        {folders.length > 0 && (
                          <div className="flex items-center gap-1.5">
                            <select
                              aria-label="Approved Library folder"
                              className="cloak-input !py-1 text-[12px]"
                              value={targetFolder}
                              disabled={busy}
                              onChange={(e) =>
                                setTriageFolderById((prev) => ({
                                  ...prev,
                                  [item.id]: e.target.value,
                                }))
                              }
                            >
                              {folders.map((f) => (
                                <option key={f.id} value={f.id}>
                                  {f.name}
                                </option>
                              ))}
                            </select>
                            <button
                              type="button"
                              className="cloak-btn-secondary inline-flex items-center gap-1 !px-2.5 !py-1 text-[12px]"
                              disabled={busy || !targetFolder}
                              onClick={() =>
                                void runAction(async () => {
                                  const next = await homebaseIpc.triageInboxToLibrary(
                                    item.id,
                                    targetFolder
                                  );
                                  setInboxItems(next);
                                  await onRefreshFolders();
                                  onAnnounce("Saved collision-safe .md to Library");
                                })
                              }
                            >
                              <FolderOutput className="h-3.5 w-3.5" />
                              <span>Save to Library</span>
                            </button>
                          </div>
                        )}
                      </div>
                    </article>
                  );
                })}
              </div>
            )}
          </section>
        </div>
      )}

      {/* ================================================================= */}
      {/* TAB 3: PERSONAL PERMISSION CENTER & CONTEXT API                   */}
      {/* ================================================================= */}
      {tab === "permissions" && (
        <div className="space-y-4">
          {/* Context API + MCP Status */}
          <section className="cloak-card p-5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <h2 className="text-[14.5px] font-semibold">
                  Local Context API &amp; Streamable HTTP MCP
                </h2>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Enforced directly at CloakDoor’s execution boundary on loopback. Unapproved agents receive HTTP 403 fail-closed.
                </p>
              </div>
              <StatusPill
                tone={permSnap?.doorOpen ? "green" : "amber"}
                icon={
                  permSnap?.doorOpen ? (
                    <ShieldCheck className="h-3.5 w-3.5" />
                  ) : (
                    <ShieldAlert className="h-3.5 w-3.5" />
                  )
                }
              >
                {permSnap?.doorOpen
                  ? `Listening on :${permSnap.doorPort}`
                  : "Door paused or stopped"}
              </StatusPill>
            </div>

            <div className="grid gap-2 sm:grid-cols-2">
              <div className="space-y-1">
                <p className="text-[11.5px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  REST Base URL
                </p>
                <CopySnippet
                  value={
                    permSnap?.contextBaseUrl ??
                    `http://127.0.0.1:${state.doorPort}/v1/context`
                  }
                  label="Context REST URL"
                  onCopied={onAnnounce}
                />
              </div>
              <div className="space-y-1">
                <p className="text-[11.5px] font-medium" style={{ color: "var(--text-secondary)" }}>
                  Streamable HTTP MCP Endpoint
                </p>
                <CopySnippet
                  value={
                    permSnap?.mcpUrl ??
                    `http://127.0.0.1:${state.doorPort}/v1/context/mcp`
                  }
                  label="Context MCP URL"
                  onCopied={onAnnounce}
                />
              </div>
            </div>

            <Disclosure
              title="MCP client configuration snippet"
              subtitle="Claude Code, Cursor, OpenCode, or custom MCP clients"
              open={mcpOpen}
              onToggle={() => setMcpOpen((v) => !v)}
            >
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Create a Connected App key in Apps &amp; Firewall, replace the bearer placeholder below, and grant explicit scopes underneath.
              </p>
              <CopySnippet
                value={mcpSnippet}
                label="Context MCP config"
                multiline
                onCopied={onAnnounce}
              />
            </Disclosure>
          </section>

          {/* Hard-Blocked Boundaries */}
          <section className="cloak-card p-5 space-y-2.5">
            <div className="flex items-center gap-2">
              <Lock
                aria-hidden="true"
                className="h-4 w-4"
                style={{ color: "var(--status-red)" }}
              />
              <h2 className="text-[14px] font-semibold">Hard-blocked boundaries</h2>
            </div>
            <div className="grid gap-2.5 sm:grid-cols-2">
              {HARD_BLOCKED_PERMISSION_SCOPES.map((scope) => (
                <div
                  key={scope}
                  className="rounded-[8px] px-3 py-2.5 space-y-1"
                  style={{
                    background: "var(--status-red-bg)",
                    border: "1px solid var(--status-red-border)",
                  }}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[12.5px] font-semibold">
                      {PERMISSION_SCOPE_META[scope].title}
                    </span>
                    <StatusPill tone="red">Not permitted</StatusPill>
                  </div>
                  <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    {PERMISSION_SCOPE_META[scope].summary}
                  </p>
                </div>
              ))}
            </div>
          </section>

          {/* Grant Scoped Permission Composer */}
          <section className="cloak-card p-5 space-y-3.5">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-[14px] font-semibold">Approve agent permission grant</h2>
              {apps.length === 0 && (
                <button
                  type="button"
                  className="cloak-btn-secondary !px-2.5 !py-1 text-[12px]"
                  onClick={onOpenApps}
                >
                  Create Connected App first
                </button>
              )}
            </div>

            {apps.length === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-muted)" }}>
                Add a Connected App in Apps &amp; Firewall to issue scoped Context API grants and optional temporary inference spend budgets.
              </p>
            ) : (
              <form
                className="space-y-3.5"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (!grantAppId || grantScopes.length === 0) return;
                  const parsedBudget = grantBudgetUsd.trim()
                    ? parseUsdToMicro(grantBudgetUsd.trim())
                    : null;
                  if (grantBudgetUsd.trim() && (parsedBudget === null || parsedBudget <= 0)) {
                    setError("Enter a valid positive USD budget (e.g. 0.50) or leave blank.");
                    return;
                  }
                  void runAction(async () => {
                    const next = await homebaseIpc.grantPermission({
                      appId: grantAppId,
                      scopes: grantScopes,
                      allowedProfileCategories: grantCategories,
                      allowedFolders: grantFolderPath ? [grantFolderPath] : [],
                      allowedOutputFolder: grantOutputFolder || null,
                      inferenceBudgetMicroUsd: parsedBudget,
                      purpose: grantPurpose.trim() || null,
                      duration: grantDuration,
                    });
                    setPermSnap(next);
                    setGrantPurpose("");
                    setGrantBudgetUsd("");
                    onAnnounce("Issued scoped agent permission grant");
                  });
                }}
              >
                <div className="grid gap-3 sm:grid-cols-2">
                  <label className="block space-y-1">
                    <span className="text-[12px] font-medium">Connected App</span>
                    <select
                      className="cloak-input w-full"
                      value={grantAppId}
                      disabled={busy}
                      onChange={(e) => setGrantAppId(e.target.value)}
                    >
                      {apps.map((app) => (
                        <option key={app.id} value={app.id}>
                          {app.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="block space-y-1">
                    <span className="text-[12px] font-medium">Duration</span>
                    <select
                      className="cloak-input w-full"
                      value={grantDuration}
                      disabled={busy}
                      onChange={(e) =>
                        setGrantDuration(e.target.value as PermissionDuration)
                      }
                    >
                      <option value="once">Allow once (1 use, 5 min max)</option>
                      <option value="one_hour">Allow for 1 hour</option>
                      <option value="until_revoked">Allow until revoked</option>
                    </select>
                  </label>
                </div>

                {/* Scopes */}
                <fieldset className="space-y-1.5">
                  <legend className="text-[12px] font-medium">Requested scopes</legend>
                  <div className="grid gap-2 sm:grid-cols-2">
                    {GRANTABLE_PERMISSION_SCOPES.map((scope) => (
                      <label
                        key={scope}
                        className="flex items-start gap-2 rounded-[7px] px-3 py-2 cursor-pointer"
                        style={{
                          background: "var(--bg-card-subtle)",
                          border: "1px solid var(--border-hairline)",
                        }}
                      >
                        <input
                          type="checkbox"
                          className="mt-0.5"
                          checked={grantScopes.includes(scope)}
                          disabled={busy}
                          onChange={() => toggleGrantScope(scope)}
                        />
                        <span className="min-w-0">
                          <span className="block text-[12.5px] font-medium">
                            {PERMISSION_SCOPE_META[scope].title}
                          </span>
                          <span
                            className="block text-[11px]"
                            style={{ color: "var(--text-muted)" }}
                          >
                            {PERMISSION_SCOPE_META[scope].summary}
                          </span>
                        </span>
                      </label>
                    ))}
                  </div>
                </fieldset>

                {grantScopes.includes("read_ai_profile") && (
                  <fieldset className="space-y-1.5">
                    <legend className="text-[12px] font-medium">
                      Allowed AI Profile categories
                    </legend>
                    <div className="flex flex-wrap gap-2">
                      {ALL_AI_PROFILE_CATEGORIES.map((cat) => (
                        <label
                          key={cat}
                          className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[11.5px] cursor-pointer"
                          style={{
                            background: "var(--bg-card-subtle)",
                            border: "1px solid var(--border-hairline)",
                          }}
                        >
                          <input
                            type="checkbox"
                            checked={grantCategories.includes(cat)}
                            disabled={busy}
                            onChange={() => toggleGrantCategory(cat)}
                          />
                          <span>{AI_PROFILE_CATEGORY_META[cat].title}</span>
                        </label>
                      ))}
                    </div>
                  </fieldset>
                )}

                <div className="grid gap-3 sm:grid-cols-3">
                  <label className="block space-y-1">
                    <span className="text-[12px] font-medium">
                      Restrict Library search (optional)
                    </span>
                    <select
                      className="cloak-input w-full"
                      value={grantFolderPath}
                      disabled={busy}
                      onChange={(e) => setGrantFolderPath(e.target.value)}
                    >
                      <option value="">All approved Library folders</option>
                      {folders.map((f) => (
                        <option key={f.id} value={f.path}>
                          {f.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="block space-y-1">
                    <span className="text-[12px] font-medium">
                      Draft output target (optional)
                    </span>
                    <select
                      className="cloak-input w-full"
                      value={grantOutputFolder}
                      disabled={busy || !grantScopes.includes("write_drafts")}
                      onChange={(e) => setGrantOutputFolder(e.target.value)}
                    >
                      <option value="">Private Inbox (default)</option>
                      {folders.map((f) => (
                        <option key={f.id} value={f.path}>
                          Folder: {f.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="block space-y-1">
                    <span className="text-[12px] font-medium">
                      Temp inference cap USD (optional)
                    </span>
                    <input
                      className="cloak-input w-full tabular-nums"
                      value={grantBudgetUsd}
                      disabled={busy}
                      onChange={(e) => setGrantBudgetUsd(e.target.value)}
                      placeholder="e.g. 0.50"
                    />
                  </label>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <input
                    className="cloak-input min-w-[220px] flex-1"
                    value={grantPurpose}
                    disabled={busy}
                    onChange={(e) => setGrantPurpose(e.target.value)}
                    placeholder="Purpose (optional, e.g. Prepare weekly project report)"
                  />
                  <button
                    type="submit"
                    className="cloak-btn-primary inline-flex items-center gap-1.5"
                    disabled={busy || !grantAppId || grantScopes.length === 0}
                  >
                    <UserCheck aria-hidden="true" className="h-3.5 w-3.5" />
                    <span>Approve grant</span>
                  </button>
                </div>
              </form>
            )}
          </section>

          {/* Active & Recent Grants */}
          <section className="cloak-card p-5 space-y-3">
            <h2 className="text-[14px] font-semibold">
              Permission grants ({permSnap?.grants.length ?? 0})
            </h2>
            {(permSnap?.grants.length ?? 0) === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-muted)" }}>
                No active grants. All Context API requests are denied by default until you approve one above.
              </p>
            ) : (
              <div className="space-y-2.5">
                {(permSnap?.grants ?? []).map((grant) => {
                  const st = formatGrantStatus(grant);
                  return (
                    <div
                      key={grant.id}
                      className="rounded-[8px] p-3 space-y-2"
                      style={{
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                        opacity: st.active ? 1 : 0.65,
                      }}
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-[13px] font-semibold">
                            {grant.appName}
                          </span>
                          <StatusPill tone={st.tone}>{st.label}</StatusPill>
                          {typeof grant.inferenceBudgetMicroUsd === "number" && (
                            <StatusPill tone="neutral">
                              Budget: {formatMicroUsd(grant.inferenceSpentMicroUsd)} /{" "}
                              {formatMicroUsd(grant.inferenceBudgetMicroUsd)}
                            </StatusPill>
                          )}
                        </div>
                        {st.active && (
                          <button
                            type="button"
                            className="cloak-btn-secondary !px-2.5 !py-1 text-[12px]"
                            disabled={busy}
                            onClick={() =>
                              void runAction(async () => {
                                const next = await homebaseIpc.revokePermission(grant.id);
                                setPermSnap(next);
                                onAnnounce(`Revoked grant for ${grant.appName}`);
                              })
                            }
                          >
                            Revoke
                          </button>
                        )}
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {grant.scopes.map((s) => (
                          <StatusPill key={s} tone="neutral">
                            {PERMISSION_SCOPE_META[s]?.title ?? s}
                          </StatusPill>
                        ))}
                      </div>
                      {grant.purpose && (
                        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                          Purpose: {grant.purpose}
                        </p>
                      )}
                    </div>
                  );
                })}
              </div>
            )}

            <Disclosure
              title={`Redacted access audit log (${permSnap?.auditLog.length ?? 0})`}
              open={auditOpen}
              onToggle={() => setAuditOpen((v) => !v)}
            >
              {(permSnap?.auditLog.length ?? 0) === 0 ? (
                <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                  No Context API requests recorded yet.
                </p>
              ) : (
                <div className="space-y-1.5 max-h-[260px] overflow-y-auto">
                  {(permSnap?.auditLog ?? []).map((ev) => (
                    <div
                      key={ev.id}
                      className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] px-2.5 py-1.5 text-[11.5px]"
                      style={{
                        background: "var(--bg-input)",
                        border: "1px solid var(--border-hairline)",
                      }}
                    >
                      <div className="min-w-0">
                        <span className="font-semibold">{ev.appName}</span>{" "}
                        <code className="font-mono-cloak text-[11px]">{ev.endpoint}</code>
                        <span style={{ color: "var(--text-muted)" }}> — {ev.detail}</span>
                      </div>
                      <div className="flex items-center gap-2">
                        <StatusPill
                          tone={
                            ev.verdict.startsWith("allowed")
                              ? "green"
                              : ev.verdict === "revoked"
                                ? "neutral"
                                : "red"
                          }
                        >
                          {ev.verdict}
                        </StatusPill>
                        <span style={{ color: "var(--text-muted)" }}>
                          {formatRelativeTime(ev.timestamp)}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </Disclosure>
          </section>
        </div>
      )}

      {/* ================================================================= */}
      {/* TAB 4: ENCRYPTED v2 INTELLIGENCE BACKUP & FIREWALL DEMO 03        */}
      {/* ================================================================= */}
      {tab === "backup" && (
        <div className="space-y-4">
          <section className="cloak-card p-5 space-y-4">
            <div className="space-y-1">
              <div className="flex items-center gap-2">
                <Archive aria-hidden="true" className="h-4 w-4" />
                <h2 className="text-[14.5px] font-semibold">
                  Encrypted v2 Intelligence Backup (.cloaklibrary)
                </h2>
              </div>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Seals your Portable AI Profile, local Memory (USER.md &amp; MEMORY.md), Projects, Recipes, and optional Private Inbox into a password-encrypted archive wire-compatible across macOS, Windows, and Linux.
              </p>
            </div>

            <label className="block space-y-1">
              <span className="text-[12px] font-medium">
                Archive passphrase (at least 12 characters)
              </span>
              <input
                type="password"
                autoComplete="off"
                className="cloak-input w-full max-w-md"
                value={backupPassword}
                disabled={busy}
                onChange={(e) => setBackupPassword(e.target.value)}
                placeholder="Enter a strong passphrase…"
              />
            </label>

            <div className="flex flex-wrap gap-5 text-[12.5px]">
              <label className="inline-flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={includeInbox}
                  disabled={busy}
                  onChange={(e) => setIncludeInbox(e.target.checked)}
                />
                <span>Include Private Inbox captures on export</span>
              </label>
              <label className="inline-flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={mergeProfileOnRestore}
                  disabled={busy}
                  onChange={(e) => setMergeProfileOnRestore(e.target.checked)}
                />
                <span>Merge profile items on restore (uncheck to replace)</span>
              </label>
            </div>

            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                className="cloak-btn-primary inline-flex items-center gap-1.5"
                disabled={busy || !native || backupPassword.length < 12}
                onClick={() =>
                  void runAction(async () => {
                    const res = await homebaseIpc.exportIntelligenceBackup(
                      backupPassword,
                      includeInbox
                    );
                    if (res.saved) {
                      setLastExport(res);
                      setBackupPassword("");
                      onAnnounce("Encrypted v2 intelligence backup saved");
                    }
                  })
                }
              >
                <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />
                <span>Export intelligence backup…</span>
              </button>
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                disabled={busy || !native || !backupPassword}
                onClick={() =>
                  void runAction(async () => {
                    const res = await homebaseIpc.restoreIntelligenceBackup(
                      backupPassword,
                      mergeProfileOnRestore
                    );
                    if (res.restored) {
                      setLastRestore(res);
                      setBackupPassword("");
                      await Promise.all([loadAll(), onRefreshAll()]);
                      onAnnounce("Restored encrypted intelligence backup");
                    }
                  })
                }
              >
                <Upload aria-hidden="true" className="h-3.5 w-3.5" />
                <span>Restore intelligence backup…</span>
              </button>
            </div>

            {lastExport && (
              <div
                className="rounded-[8px] px-3.5 py-2.5 text-[12px]"
                style={{
                  background: "var(--status-green-bg)",
                  border: "1px solid var(--status-green-border)",
                }}
              >
                Saved v2 archive: {lastExport.profileItems} profile items ·{" "}
                {lastExport.projects} projects · {lastExport.recipes} recipes ·{" "}
                {lastExport.inboxItems} inbox captures.
              </div>
            )}

            {lastRestore && (
              <div
                className="rounded-[8px] px-3.5 py-2.5 text-[12px]"
                style={{
                  background: "var(--status-green-bg)",
                  border: "1px solid var(--status-green-border)",
                }}
              >
                Restored v{lastRestore.archiveVersion} archive:{" "}
                {lastRestore.profileItemsRestored} profile items ·{" "}
                {lastRestore.memoryRestored ? "Memory restored · " : ""}
                {lastRestore.projectsRestored} projects · {lastRestore.recipesRestored}{" "}
                recipes · {lastRestore.inboxItemsRestored} inbox captures.
              </div>
            )}
          </section>

          {/* Zero-Network Firewall Verification (Demo 03) */}
          <section className="cloak-card p-5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div>
                <h2 className="text-[14.5px] font-semibold">
                  Verify Firewall Secret Block &amp; Alias Masking (Demo 03)
                </h2>
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  Zero-network local verification: tests synthetic credential blocking (0 bytes sent) plus reversible entity masking.
                </p>
              </div>
              <button
                type="button"
                className="cloak-btn-secondary inline-flex items-center gap-1.5"
                disabled={busy}
                onClick={() =>
                  void runAction(async () => {
                    const res = await homebaseIpc.runFirewallDemo();
                    setFirewallDemo(res);
                    onAnnounce(
                      res.passed
                        ? "Firewall Demo 03 passed — 0 bytes sent"
                        : "Firewall check failed"
                    );
                  })
                }
              >
                <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
                <span>Test Secret Block</span>
              </button>
            </div>

            {firewallDemo && (
              <div
                className="rounded-[8px] p-3.5 space-y-2 text-[12px]"
                style={{
                  background: firewallDemo.passed
                    ? "var(--status-green-bg)"
                    : "var(--status-red-bg)",
                  border: `1px solid ${
                    firewallDemo.passed
                      ? "var(--status-green-border)"
                      : "var(--status-red-border)"
                  }`,
                }}
              >
                <div className="flex flex-wrap items-center gap-2">
                  <StatusPill
                    tone={firewallDemo.passed ? "green" : "red"}
                    icon={<CheckCircle2 className="h-3.5 w-3.5" />}
                  >
                    {firewallDemo.passed ? "Passed · 0 bytes sent" : "Failed"}
                  </StatusPill>
                  <span>
                    Blocked: {firewallDemo.detectedSecretKinds.join(", ")} · Masked{" "}
                    {firewallDemo.maskedEntityCount} entities
                  </span>
                </div>
                <p>
                  <strong>Outbound masked:</strong>{" "}
                  <code className="font-mono-cloak text-[11.5px]">
                    {firewallDemo.maskedOutboundPrompt}
                  </code>
                </p>
                <p>
                  <strong>Restored locally:</strong> {firewallDemo.restoredLocalReply}
                </p>
              </div>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
