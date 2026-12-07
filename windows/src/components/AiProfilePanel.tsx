import { useCallback, useEffect, useState } from "react";
import {
  Check,
  Download,
  History,
  Plus,
  Trash2,
  Upload,
  UserCheck,
  X,
} from "lucide-react";
import {
  AI_PROFILE_CATEGORIES,
  type AiProfileCategory,
  type AiProfileData,
} from "../types/cloak";
import { parityIpc, pickLocalFile, triggerTextDownload } from "../lib/parityIpc";
import { isTauriRuntime } from "../lib/ipc";
import { StatusPill, Switch } from "./Controls";
import { KnowledgeHistoryModal } from "./KnowledgeHistoryModal";

export function AiProfilePanel({
  onAnnounce,
}: {
  onAnnounce: (msg: string) => void;
}) {
  const [profile, setProfile] = useState<AiProfileData>({
    enabledCategories: AI_PROFILE_CATEGORIES.map((c) => c.id),
    entries: [],
  });
  const [category, setCategory] = useState<AiProfileCategory>("how_i_work");
  const [activeFilter, setActiveFilter] = useState<AiProfileCategory>("how_i_work");
  const [textDraft, setTextDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);

  const load = useCallback(async () => {
    try {
      setProfile(await parityIpc.getAiProfile());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleAdd = async () => {
    if (!textDraft.trim()) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await parityIpc.addAiProfileEntry(category, textDraft);
      setTextDraft("");
      await load();
      setNotice("Added approved entry to your Portable AI Profile.");
      onAnnounce("Added Portable AI Profile entry.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleImport = async () => {
    setError(null);
    setNotice(null);
    const chosen = isTauriRuntime()
      ? await pickLocalFile("Import ChatGPT/Claude Export or Markdown", ["json", "md", "txt"])
      : "chatgpt-export.json";
    if (!chosen) return;
    setBusy(true);
    try {
      const staged = await parityIpc.importAiProfileFile(chosen);
      await load();
      const msg = `Staged ${staged.length} secret-scrubbed candidate(s) in the Pending Review Queue.`;
      setNotice(msg);
      onAnnounce(msg);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async (format: "markdown" | "json") => {
    setError(null);
    try {
      const exported = await parityIpc.exportAiProfile(format);
      triggerTextDownload(exported);
      const msg = `Exported Portable AI Profile to ${exported.filename}.`;
      setNotice(msg);
      onAnnounce(msg);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const pendingEntries = profile.entries.filter((e) => e.status === "pending");
  const approvedEntries = profile.entries.filter((e) => e.status === "approved");

  return (
    <div className="space-y-4">
      <section aria-labelledby="ai-profile-header" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <div className="flex items-center gap-2">
              <UserCheck aria-hidden="true" className="h-4 w-4" style={{ color: "var(--text-secondary)" }} />
              <h2 id="ai-profile-header" className="text-[15px] font-semibold">
                AI Profile
              </h2>
            </div>
            <p className="mt-0.5 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Used in Local AI chats on this PC, and shared with connected apps only when you grant permission.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              disabled={busy}
              onClick={() => void handleImport()}
            >
              <Upload aria-hidden="true" className="h-3.5 w-3.5" />
              Import…
            </button>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              onClick={() => void handleExport("markdown")}
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              Export MD…
            </button>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              onClick={() => void handleExport("json")}
            >
              <Download aria-hidden="true" className="h-3.5 w-3.5" />
              Export JSON…
            </button>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              onClick={() => setShowHistory(true)}
            >
              <History aria-hidden="true" className="h-3.5 w-3.5" />
              History…
            </button>
          </div>
        </div>

        {/* Manual Add Form */}
        <div className="flex flex-wrap gap-2">
          <select
            aria-label="Profile category"
            value={category}
            onChange={(e) => setCategory(e.target.value as AiProfileCategory)}
            className="cloak-input"
          >
            {AI_PROFILE_CATEGORIES.map((c) => (
              <option key={c.id} value={c.id}>
                {c.title}
              </option>
            ))}
          </select>
          <input
            type="text"
            value={textDraft}
            onChange={(e) => setTextDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && textDraft.trim()) void handleAdd();
            }}
            placeholder="Add an approved preference, project note, or instruction…"
            aria-label="New AI profile item"
            className="cloak-input min-w-[240px] flex-1"
          />
          <button
            type="button"
            className="cloak-btn-primary inline-flex items-center gap-1"
            disabled={busy || !textDraft.trim()}
            onClick={() => void handleAdd()}
          >
            <Plus aria-hidden="true" className="h-3.5 w-3.5" />
            Add
          </button>
        </div>

        {notice && (
          <p role="status" className="text-[12px]" style={{ color: "var(--status-green)" }}>
            {notice}
          </p>
        )}
        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}
      </section>

      {/* Pending Review Queue */}
      {pendingEntries.length > 0 && (
        <section
          aria-labelledby="pending-profile-heading"
          className="cloak-card p-5 space-y-3"
          style={{ borderColor: "var(--status-amber-border)" }}
        >
          <div className="flex items-center justify-between gap-2">
            <h3 id="pending-profile-heading" className="text-[14px] font-semibold">
              Pending Review Queue ({pendingEntries.length})
            </h3>
            <StatusPill tone="amber">Not active until approved</StatusPill>
          </div>
          <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Imported and Inbox-promoted candidates are scrubbed for secrets and wait here until you explicitly approve them.
          </p>
          <ul className="space-y-2">
            {pendingEntries.map((entry) => (
              <li
                key={entry.id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-[9px] p-3"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-1.5">
                    <StatusPill tone="neutral">
                      {AI_PROFILE_CATEGORIES.find((c) => c.id === entry.category)?.title ?? entry.category}
                    </StatusPill>
                    <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                      from {entry.source}
                    </span>
                  </div>
                  <p className="text-[12.5px] break-words">{entry.text}</p>
                </div>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    className="cloak-btn-primary inline-flex items-center gap-1 text-[11.5px]"
                    onClick={() => {
                      void parityIpc.approveAiProfileEntry(entry.id).then(async () => {
                        await load();
                        onAnnounce("Approved profile item.");
                      });
                    }}
                  >
                    <Check aria-hidden="true" className="h-3 w-3" />
                    Approve
                  </button>
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    aria-label="Reject pending profile candidate"
                    onClick={() => {
                      void parityIpc.deleteAiProfileEntry(entry.id).then(load);
                    }}
                  >
                    <X aria-hidden="true" className="h-3 w-3" />
                    Reject
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* Compact Horizontal Category Filter Strip + Single Hairline List */}
      <section aria-label="AI profile categories" className="cloak-card p-5 space-y-3.5">
        <div
          role="tablist"
          aria-label="Profile categories"
          className="flex items-center gap-1.5 overflow-x-auto pb-1"
        >
          {AI_PROFILE_CATEGORIES.map((cat) => {
            const count = approvedEntries.filter((e) => e.category === cat.id).length;
            const selected = activeFilter === cat.id;
            const enabled = profile.enabledCategories.includes(cat.id);
            return (
              <button
                key={cat.id}
                type="button"
                role="tab"
                aria-selected={selected}
                onClick={() => {
                  setActiveFilter(cat.id);
                  setCategory(cat.id);
                }}
                className="inline-flex shrink-0 items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors"
                style={
                  selected
                    ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                    : {
                        background: "var(--bg-card-subtle)",
                        border: "1px solid var(--border-hairline)",
                        color: enabled ? "var(--text-primary)" : "var(--text-muted)",
                      }
                }
              >
                <span className="whitespace-nowrap">{cat.title}</span>
                <span className="tabular-nums opacity-75">({count})</span>
              </button>
            );
          })}
        </div>

        {(() => {
          const cat =
            AI_PROFILE_CATEGORIES.find((c) => c.id === activeFilter) ?? AI_PROFILE_CATEGORIES[0];
          const enabled = profile.enabledCategories.includes(cat.id);
          const catEntries = approvedEntries.filter((e) => e.category === cat.id);
          return (
            <div className="space-y-3">
              <div className="flex items-center justify-between gap-3">
                <div>
                  <h3 className="text-[13.5px] font-semibold">{cat.title}</h3>
                  <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                    {cat.hint}
                  </p>
                </div>
                <Switch
                  id={`profile-cat-${cat.id}`}
                  label={`Enable ${cat.title}`}
                  checked={enabled}
                  onChange={(next) => {
                    void parityIpc.toggleAiProfileCategory(cat.id, next).then(setProfile);
                  }}
                />
              </div>

              {catEntries.length === 0 ? (
                <p className="py-3 text-[12px]" style={{ color: "var(--text-muted)" }}>
                  No items saved in {cat.title} yet.
                </p>
              ) : (
                <ul
                  className="divide-y rounded-[8px]"
                  style={{ border: "1px solid var(--border-hairline)" }}
                >
                  {catEntries.map((entry) => (
                    <li
                      key={entry.id}
                      className="flex items-center justify-between gap-2 px-3 py-2 text-[12.5px]"
                      style={{ borderColor: "var(--border-hairline)" }}
                    >
                      <span className="min-w-0 flex-1 break-words">{entry.text}</span>
                      <button
                        type="button"
                        className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1 text-[11.5px]"
                        aria-label={`Remove profile item ${entry.text.slice(0, 24)}`}
                        onClick={() => {
                          void parityIpc.deleteAiProfileEntry(entry.id).then(load);
                        }}
                      >
                        <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                        Remove
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          );
        })()}
      </section>

      <KnowledgeHistoryModal
        open={showHistory}
        onClose={() => setShowHistory(false)}
        onRestored={() => {
          void load();
          onAnnounce("Restored knowledge snapshot.");
        }}
      />
    </div>
  );
}
