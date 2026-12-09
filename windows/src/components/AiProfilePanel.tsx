import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { Check, Download, History, Plus, Trash2, Upload, UserCheck, X } from "lucide-react";
import { AI_PROFILE_CATEGORIES, type AiProfileCategory, type AiProfileData } from "../types/cloak";
import { cloakIpc, isTauriRuntime, pickLocalFile, plural, triggerTextDownload } from "../lib/ipc";
import { errText, formatInt, sliceGraphemes } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { StatusPill, Switch } from "./Controls";
import { SectionCard, ShowMoreFooter } from "./primitives";

const KnowledgeHistoryModal = lazy(() => import("./KnowledgeHistoryModal").then((m) => ({ default: m.KnowledgeHistoryModal })));

export function AiProfilePanel({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [profile, setProfile] = useState<AiProfileData>({ enabledCategories: AI_PROFILE_CATEGORIES.map((c) => c.id), entries: [] });
  const [category, setCategory] = useState<AiProfileCategory>("how_i_work"), [activeFilter, setActiveFilter] = useState<AiProfileCategory>("how_i_work");
  const [textDraft, setTextDraft] = useState(""), [notice, setNotice] = useState<string | null>(null), [showHistory, setShowHistory] = useState(false);
  const [pendingLimit, setPendingLimit] = useState(50), [approvedLimit, setApprovedLimit] = useState(50);

  const act = useAsyncAction(async (fn: () => Promise<string | void>) => { setNotice(null); const msg = await fn(); if (msg) { setNotice(msg); onAnnounce(msg); } });
  const load = useCallback(async () => { try { setProfile(await cloakIpc.getAiProfile()); } catch (err) { act.setError(errText(err)); } }, []);
  useEffect(() => { void load(); }, [load]);

  const handleAdd = () => textDraft.trim() && void act.run(async () => { await cloakIpc.addAiProfileEntry(category, textDraft); setTextDraft(""); await load(); return "Added approved entry to your Portable AI Profile."; });
  const handleImport = () => void act.run(async () => { const chosen = isTauriRuntime() ? await pickLocalFile("Import ChatGPT/Claude Export or Markdown", ["json", "md", "txt"]) : "chatgpt-export.json"; if (!chosen) return; const staged = await cloakIpc.importAiProfileFile(chosen); await load(); return `Staged ${plural(staged.length, "secret-scrubbed candidate", "secret-scrubbed candidates")} in the Pending Review Queue.`; });
  const handleExport = (fmt: "markdown" | "json") => void act.run(async () => { const exp = await cloakIpc.exportAiProfile(fmt); triggerTextDownload(exp); return `Exported Portable AI Profile to ${exp.filename}.`; });

  const pending = profile.entries.filter((e) => e.status === "pending"), approved = profile.entries.filter((e) => e.status === "approved");
  const cat = AI_PROFILE_CATEGORIES.find((c) => c.id === activeFilter) ?? AI_PROFILE_CATEGORIES[0], catEnabled = profile.enabledCategories.includes(cat.id), catEntries = approved.filter((e) => e.category === cat.id);

  return (
    <div className="space-y-4">
      <SectionCard headingId="ai-profile-header" title="AI Profile" icon={<UserCheck aria-hidden="true" className="h-4 w-4 text-sec" />}
        subtitle="Used in Local AI chats on this PC, and shared with connected apps only when you grant permission." className="p-5 space-y-3.5"
        actions={<>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={handleImport}><Upload aria-hidden="true" className="h-3.5 w-3.5" />Import…</button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => handleExport("markdown")}><Download aria-hidden="true" className="h-3.5 w-3.5" />Export MD…</button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => handleExport("json")}><Download aria-hidden="true" className="h-3.5 w-3.5" />Export JSON…</button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" onClick={() => setShowHistory(true)}><History aria-hidden="true" className="h-3.5 w-3.5" />History…</button>
        </>}>
        <div className="space-y-1">
          <div className="flex flex-wrap gap-2">
            <select aria-label="Profile category" value={category} onChange={(e) => setCategory(e.target.value as AiProfileCategory)} className="cloak-input">{AI_PROFILE_CATEGORIES.map((c) => <option key={c.id} value={c.id}>{c.title}</option>)}</select>
            <input type="text" dir="auto" maxLength={1200} value={textDraft} onChange={(e) => setTextDraft(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && textDraft.trim()) handleAdd(); }} placeholder="Add an approved preference, project note, or instruction…" aria-label="New AI profile item" className="cloak-input min-w-0 w-full sm:w-auto sm:min-w-[240px] flex-1" />
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1" disabled={act.busy || !textDraft.trim()} onClick={handleAdd}><Plus aria-hidden="true" className="h-3.5 w-3.5" />Add</button>
          </div>
          <p className="text-right text-[11px] tabular-nums text-muted">{textDraft.length.toLocaleString()} / 1,200</p>
        </div>
        {notice && <p role="status" className="text-[12px] text-ok">{notice}</p>}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
      </SectionCard>

      {pending.length > 0 && (
        <SectionCard headingId="pending-profile-heading" title={`Pending Review Queue (${formatInt(pending.length)})`} badge={<StatusPill tone="amber">Not active until approved</StatusPill>}
          subtitle="Imported and Inbox-promoted candidates are scrubbed for secrets and wait here until you explicitly approve them." className="border-warn-border p-5 space-y-3">
          <ul className="space-y-2">{pending.slice(0, pendingLimit).map((entry) => (
            <li key={entry.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[9px] bg-subtle border border-hairline p-3">
              <div className="min-w-0 flex-1 space-y-0.5"><div className="flex flex-wrap items-center gap-1.5"><StatusPill tone="neutral">{AI_PROFILE_CATEGORIES.find((c) => c.id === entry.category)?.title ?? entry.category}</StatusPill><span className="min-w-0 text-[11px] text-muted [overflow-wrap:anywhere]">from {entry.source}</span></div><p dir="auto" className="text-[12.5px] [overflow-wrap:anywhere]">{entry.text}</p></div>
              <div className="flex items-center gap-1.5">
                <button type="button" className="cloak-btn-primary inline-flex items-center gap-1 text-[11.5px]" onClick={() => void act.run(async () => { await cloakIpc.approveAiProfileEntry(entry.id); await load(); return "Approved profile item."; })}><Check aria-hidden="true" className="h-3 w-3" />Approve</button>
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" aria-label="Reject pending profile candidate" onClick={() => void act.run(async () => { await cloakIpc.deleteAiProfileEntry(entry.id); await load(); })}><X aria-hidden="true" className="h-3 w-3" />Reject</button>
              </div>
            </li>
          ))}</ul>
          <ShowMoreFooter shown={Math.min(pendingLimit, pending.length)} total={pending.length} onMore={() => setPendingLimit((n) => n + 50)} />
        </SectionCard>
      )}

      <section aria-label="AI profile categories" className="cloak-card p-5 space-y-3.5">
        <div role="tablist" aria-label="Profile categories" className="flex items-center gap-1.5 overflow-x-auto pb-1">
          {AI_PROFILE_CATEGORIES.map((c) => { const count = approved.filter((e) => e.category === c.id).length, sel = activeFilter === c.id, on = profile.enabledCategories.includes(c.id); return (
            <button key={c.id} type="button" role="tab" aria-selected={sel} onClick={() => { setActiveFilter(c.id); setCategory(c.id); setApprovedLimit(50); }} className={`inline-flex shrink-0 items-center gap-1.5 rounded-[7px] px-2.5 py-1.5 text-[12px] font-medium cursor-pointer ${sel ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.14)]" : `bg-subtle border border-hairline hover:bg-hover hover:border-strong hover:text-ink ${on ? "text-ink" : "text-muted"}`}`}><span className="whitespace-nowrap">{c.title}</span><span className="tabular-nums opacity-75">({formatInt(count)})</span></button>
          ); })}
        </div>
        <div className="space-y-3">
          <div className="flex items-center justify-between gap-3"><div><h3 className="text-[13.5px] font-semibold">{cat.title}</h3><p className="text-[11.5px] text-sec">{cat.hint}</p></div><Switch id={`profile-cat-${cat.id}`} label={`Enable ${cat.title}`} checked={catEnabled} onChange={(next) => void act.run(async () => { setProfile(await cloakIpc.toggleAiProfileCategory(cat.id, next)); })} /></div>
          {!catEntries.length ? <p className="py-3 text-[12px] text-muted">No items saved in {cat.title} yet.</p> : (
            <>
              <ul className="divide-y divide-hairline rounded-[8px] border border-hairline">{catEntries.slice(0, approvedLimit).map((entry) => (
                <li key={entry.id} className="flex items-center justify-between gap-2 px-3 py-2 text-[12.5px]"><span dir="auto" className="min-w-0 flex-1 [overflow-wrap:anywhere]">{entry.text}</span><button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1 text-[11.5px]" aria-label={`Remove profile item ${sliceGraphemes(entry.text, 24)}`} onClick={() => void act.run(async () => { await cloakIpc.deleteAiProfileEntry(entry.id); await load(); })}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Remove</button></li>
              ))}</ul>
              <ShowMoreFooter shown={Math.min(approvedLimit, catEntries.length)} total={catEntries.length} onMore={() => setApprovedLimit((n) => n + 50)} />
            </>
          )}
        </div>
      </section>
      {showHistory && <Suspense fallback={null}><KnowledgeHistoryModal open onClose={() => setShowHistory(false)} onRestored={() => { void load(); onAnnounce("Restored knowledge snapshot."); }} /></Suspense>}
    </div>
  );
}
