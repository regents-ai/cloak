import { useCallback, useEffect, useState } from "react";
import { Check, Download, History, Plus, Trash2, Upload, UserCheck, X } from "lucide-react";
import { AI_PROFILE_CATEGORIES, type AiProfileCategory, type AiProfileData } from "../types/cloak";
import { cloakIpc, isTauriRuntime, pickLocalFile, triggerTextDownload } from "../lib/ipc";
import { errText } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { StatusPill, Switch } from "./Controls";
import { SectionCard } from "./primitives";
import { KnowledgeHistoryModal } from "./KnowledgeHistoryModal";

export function AiProfilePanel({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [profile, setProfile] = useState<AiProfileData>({ enabledCategories: AI_PROFILE_CATEGORIES.map((c) => c.id), entries: [] });
  const [category, setCategory] = useState<AiProfileCategory>("how_i_work");
  const [activeFilter, setActiveFilter] = useState<AiProfileCategory>("how_i_work");
  const [textDraft, setTextDraft] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);

  const act = useAsyncAction(async (fn: () => Promise<string | void>) => {
    setNotice(null);
    const msg = await fn();
    if (msg) { setNotice(msg); onAnnounce(msg); }
  });

  const load = useCallback(async () => {
    try { setProfile(await cloakIpc.getAiProfile()); } catch (err) { act.setError(errText(err)); }
  }, []);

  useEffect(() => { void load(); }, [load]);

  const handleAdd = () => textDraft.trim() && void act.run(async () => {
    await cloakIpc.addAiProfileEntry(category, textDraft);
    setTextDraft("");
    await load();
    return "Added approved entry to your Portable AI Profile.";
  });

  const handleImport = () => void act.run(async () => {
    const chosen = isTauriRuntime() ? await pickLocalFile("Import ChatGPT/Claude Export or Markdown", ["json", "md", "txt"]) : "chatgpt-export.json";
    if (!chosen) return;
    const staged = await cloakIpc.importAiProfileFile(chosen);
    await load();
    return `Staged ${staged.length} secret-scrubbed candidate(s) in the Pending Review Queue.`;
  });

  const handleExport = (format: "markdown" | "json") => void act.run(async () => {
    const exported = await cloakIpc.exportAiProfile(format);
    triggerTextDownload(exported);
    return `Exported Portable AI Profile to ${exported.filename}.`;
  });

  const pendingEntries = profile.entries.filter((e) => e.status === "pending");
  const approvedEntries = profile.entries.filter((e) => e.status === "approved");
  const cat = AI_PROFILE_CATEGORIES.find((c) => c.id === activeFilter) ?? AI_PROFILE_CATEGORIES[0];
  const catEnabled = profile.enabledCategories.includes(cat.id);
  const catEntries = approvedEntries.filter((e) => e.category === cat.id);

  return (
    <div className="space-y-4">
      <SectionCard
        headingId="ai-profile-header"
        title="AI Profile"
        icon={<UserCheck aria-hidden="true" className="h-4 w-4 text-sec" />}
        subtitle="Used in Local AI chats on this PC, and shared with connected apps only when you grant permission."
        className="p-5 space-y-3.5"
        actions={
          <>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={handleImport}>
              <Upload aria-hidden="true" className="h-3.5 w-3.5" />Import…
            </button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => handleExport("markdown")}>
              <Download aria-hidden="true" className="h-3.5 w-3.5" />Export MD…
            </button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => handleExport("json")}>
              <Download aria-hidden="true" className="h-3.5 w-3.5" />Export JSON…
            </button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setShowHistory(true)}>
              <History aria-hidden="true" className="h-3.5 w-3.5" />History…
            </button>
          </>
        }
      >
        <div className="flex flex-wrap gap-2">
          <select aria-label="Profile category" value={category} onChange={(e) => setCategory(e.target.value as AiProfileCategory)} className="cloak-input">
            {AI_PROFILE_CATEGORIES.map((c) => <option key={c.id} value={c.id}>{c.title}</option>)}
          </select>
          <input type="text" value={textDraft} onChange={(e) => setTextDraft(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter" && textDraft.trim()) handleAdd(); }}
            placeholder="Add an approved preference, project note, or instruction…" aria-label="New AI profile item" className="cloak-input min-w-[240px] flex-1" />
          <button type="button" className="cloak-btn-primary inline-flex items-center gap-1" disabled={act.busy || !textDraft.trim()} onClick={handleAdd}>
            <Plus aria-hidden="true" className="h-3.5 w-3.5" />Add
          </button>
        </div>
        {notice && <p role="status" className="text-[12px] text-ok">{notice}</p>}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
      </SectionCard>

      {pendingEntries.length > 0 && (
        <section aria-labelledby="pending-profile-heading" className="cloak-card border-warn-border p-5 space-y-3">
          <div className="flex items-center justify-between gap-2">
            <h3 id="pending-profile-heading" className="text-[14px] font-semibold">Pending Review Queue ({pendingEntries.length})</h3>
            <StatusPill tone="amber">Not active until approved</StatusPill>
          </div>
          <p className="text-[12px] text-sec">
            Imported and Inbox-promoted candidates are scrubbed for secrets and wait here until you explicitly approve them.
          </p>
          <ul className="space-y-2">
            {pendingEntries.map((entry) => (
              <li key={entry.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[9px] bg-subtle border border-hairline p-3">
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="flex items-center gap-1.5">
                    <StatusPill tone="neutral">{AI_PROFILE_CATEGORIES.find((c) => c.id === entry.category)?.title ?? entry.category}</StatusPill>
                    <span className="text-[11px] text-muted">from {entry.source}</span>
                  </div>
                  <p className="text-[12.5px] break-words">{entry.text}</p>
                </div>
                <div className="flex items-center gap-1.5">
                  <button type="button" className="cloak-btn-primary inline-flex items-center gap-1 text-[11.5px]"
                    onClick={() => void cloakIpc.approveAiProfileEntry(entry.id).then(async () => { await load(); onAnnounce("Approved profile item."); })}>
                    <Check aria-hidden="true" className="h-3 w-3" />Approve
                  </button>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    aria-label="Reject pending profile candidate" onClick={() => void cloakIpc.deleteAiProfileEntry(entry.id).then(load)}>
                    <X aria-hidden="true" className="h-3 w-3" />Reject
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section aria-label="AI profile categories" className="cloak-card p-5 space-y-3.5">
        <div role="tablist" aria-label="Profile categories" className="flex items-center gap-1.5 overflow-x-auto pb-1">
          {AI_PROFILE_CATEGORIES.map((c) => {
            const count = approvedEntries.filter((e) => e.category === c.id).length;
            const selected = activeFilter === c.id;
            const enabled = profile.enabledCategories.includes(c.id);
            return (
              <button key={c.id} type="button" role="tab" aria-selected={selected}
                onClick={() => { setActiveFilter(c.id); setCategory(c.id); }}
                className={`inline-flex shrink-0 items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer transition-colors ${
                  selected ? "bg-cta text-cta-text" : `bg-subtle border border-hairline ${enabled ? "text-ink" : "text-muted"}`
                }`}>
                <span className="whitespace-nowrap">{c.title}</span>
                <span className="tabular-nums opacity-75">({count})</span>
              </button>
            );
          })}
        </div>

        <div className="space-y-3">
          <div className="flex items-center justify-between gap-3">
            <div>
              <h3 className="text-[13.5px] font-semibold">{cat.title}</h3>
              <p className="text-[11.5px] text-sec">{cat.hint}</p>
            </div>
            <Switch id={`profile-cat-${cat.id}`} label={`Enable ${cat.title}`} checked={catEnabled}
              onChange={(next) => void cloakIpc.toggleAiProfileCategory(cat.id, next).then(setProfile)} />
          </div>

          {catEntries.length === 0 ? (
            <p className="py-3 text-[12px] text-muted">No items saved in {cat.title} yet.</p>
          ) : (
            <ul className="divide-y divide-hairline rounded-[8px] border border-hairline">
              {catEntries.map((entry) => (
                <li key={entry.id} className="flex items-center justify-between gap-2 px-3 py-2 text-[12.5px]">
                  <span className="min-w-0 flex-1 break-words">{entry.text}</span>
                  <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1 text-[11.5px]"
                    aria-label={`Remove profile item ${entry.text.slice(0, 24)}`} onClick={() => void cloakIpc.deleteAiProfileEntry(entry.id).then(load)}>
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Remove
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>

      <KnowledgeHistoryModal open={showHistory} onClose={() => setShowHistory(false)}
        onRestored={() => { void load(); onAnnounce("Restored knowledge snapshot."); }} />
    </div>
  );
}
