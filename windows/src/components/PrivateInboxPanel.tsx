import { useCallback, useEffect, useState } from "react";
import { Archive, BookOpen, Brain, ClipboardPaste, FilePlus2, Inbox, Plus, Trash2, UserCheck } from "lucide-react";
import { formatRelativeTime, type PrivateInboxItem, type PrivateInboxStatus, type RagFolderDto } from "../types/cloak";
import { cloakIpc, isTauriRuntime, pickLocalFile } from "../lib/ipc";
import { errText, formatInt } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { SegmentedControl, StatusPill } from "./Controls";
import { SectionCard, ShowMoreFooter } from "./primitives";

type FilterValue = "all" | PrivateInboxStatus;
const INBOX_TEXT_EXTS = ["txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "log", "xml", "html", "htm", "rst", "rs", "ts", "tsx", "js", "jsx", "py", "go", "swift", "c", "cpp", "h", "sh", "sql"];
const BINARY_FILE_RE = /\.(docx?|xlsx?|pptx?|png|jpe?g|gif|webp|bmp|ico|zip|tar|gz|7z|exe|dll|so|bin|mp3|mp4|wav|mov)$/i;
const PROMOTE_TARGETS = [
  { id: "ai_profile" as const, btn: "Stage in Profile", Icon: UserCheck, done: "staged in AI Profile review queue" },
  { id: "memory" as const, btn: "Add to Memory", Icon: Brain, done: "appended to Local Memory (MEMORY.md)" },
  { id: "library" as const, btn: "Save to Library", Icon: BookOpen, done: "saved as Markdown in your Library folder" },
];

export function PrivateInboxPanel({ folders, onPromoted, onAnnounce }: { folders: RagFolderDto[]; onPromoted?: () => void; onAnnounce: (msg: string) => void }) {
  const [items, setItems] = useState<PrivateInboxItem[]>([]), [filter, setFilter] = useState<FilterValue>("inbox"), [limit, setLimit] = useState(50);
  const [titleDraft, setTitleDraft] = useState(""), [contentDraft, setContentDraft] = useState(""), [notice, setNotice] = useState<string | null>(null), [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const act = useAsyncAction(async (fn: () => Promise<string | void>) => { setNotice(null); const msg = await fn(); if (msg) { setNotice(msg); onAnnounce(msg); } });
  const load = useCallback(async () => { try { setItems(await cloakIpc.listPrivateInbox()); } catch (err) { act.setError(errText(err)); } }, []);
  useEffect(() => { void load(); }, [load]);

  const visible = items.filter((i) => filter === "all" || i.status === filter);

  return (
    <div className="space-y-4">
      <SectionCard headingId="private-inbox-capture-heading" title="Capture locally to Private Inbox" className="p-5 space-y-3"
        subtitle={<>Plain-text files only (<code className="font-mono-cloak">.txt</code>, <code className="font-mono-cloak">.md</code>, <code className="font-mono-cloak">.json</code>, <code className="font-mono-cloak">.csv</code>, code). Stays on this PC (<code className="font-mono-cloak">0600</code>) and refuses <code className="font-mono-cloak">.env</code>, private keys, and <code className="font-mono-cloak">.cloakvault</code>.</>}
        actions={<>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={() => void act.run(async () => { const text = await navigator.clipboard.readText(); if (!text.trim()) throw new Error("Clipboard has no text to capture."); await cloakIpc.addPrivateInboxItem(null, text, "clipboard", "Clipboard"); await load(); return "Captured clipboard snippet into Private Inbox."; })}><ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5" />Paste clipboard</button>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={() => void act.run(async () => { const chosen = isTauriRuntime() ? await pickLocalFile("Capture plain-text file into Private Inbox", INBOX_TEXT_EXTS) : "meeting-notes.md"; if (!chosen) return; if (BINARY_FILE_RE.test(chosen)) throw new Error("Private Inbox supports plain-text files only. Copy or extract text from Office documents, images, or binaries instead."); await cloakIpc.addPrivateInboxFile(chosen); await load(); return `Captured ${chosen.split(/[\\/]/).pop()} locally.`; })}><FilePlus2 aria-hidden="true" className="h-3.5 w-3.5" />Add text file…</button>
        </>}>
        <div className="space-y-2">
          <input type="text" maxLength={200} value={titleDraft} onChange={(e) => setTitleDraft(e.target.value)} placeholder="Optional title" aria-label="Private Inbox note title" className="cloak-input w-full" />
          <textarea dir="auto" rows={3} maxLength={64000} value={contentDraft} onChange={(e) => setContentDraft(e.target.value)} placeholder="Jot down a thought, excerpt, or research snippet to triage later…" aria-label="Private Inbox note content" className="cloak-input w-full resize-y" />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[11.5px] text-muted">Promote captured items to your AI Profile, Local Memory, or Library folders. <span className="tabular-nums">({formatInt(contentDraft.length)} / 64,000)</span></span>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={act.busy || !contentDraft.trim()} onClick={() => contentDraft.trim() && void act.run(async () => { await cloakIpc.addPrivateInboxItem(titleDraft.trim() || null, contentDraft, "note", null); setTitleDraft(""); setContentDraft(""); await load(); return "Saved note locally to Private Inbox."; })}><Plus aria-hidden="true" className="h-3.5 w-3.5" />Save to Inbox</button>
          </div>
        </div>
        {notice && <p role="status" className="text-[12px] text-ok">{notice}</p>}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
      </SectionCard>

      <SectionCard headingId="private-inbox-items-heading" title={`Captured items (${formatInt(visible.length)})`} icon={<Inbox aria-hidden="true" className="h-4 w-4 text-sec" />} className="p-5 space-y-3.5"
        actions={<SegmentedControl ariaLabel="Filter Private Inbox status" value={filter} onChange={(next) => { setFilter(next); setLimit(50); }} options={[{ value: "inbox", label: "Inbox" }, { value: "triaged", label: "Triaged" }, { value: "archived", label: "Archived" }, { value: "all", label: "All" }]} />}>
        {!visible.length ? <p className="py-4 text-center text-[12.5px] text-muted">No items in this view yet.</p> : (
          <>
            <ul className="space-y-2.5">{visible.slice(0, limit).map((item) => {
              const expanded = Boolean(expandedIds[item.id]), isLong = item.content.length > 220 || item.content.includes("\n");
              const displayContent = !expanded && item.content.length > 800 ? `${item.content.slice(0, 800)}…` : item.content;
              return (
                <li key={item.id} className="rounded-[9px] bg-subtle border border-hairline p-3.5 space-y-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span dir="auto" className="text-[13px] font-semibold [overflow-wrap:anywhere]">{item.title}</span>
                        <StatusPill tone={item.status === "inbox" ? "blue" : item.status === "triaged" ? "green" : "neutral"}>{item.status}</StatusPill>
                        {(item.content.match(/\uFFFD/g)?.length ?? 0) > 2 && <StatusPill tone="amber">Unreadable text</StatusPill>}
                        {item.promotedTo.map((t) => <StatusPill key={t} tone="green">→ {t.replaceAll("_", " ")}</StatusPill>)}
                      </div>
                      <p dir="auto" className={`mt-1 whitespace-pre-wrap [overflow-wrap:anywhere] text-[12.5px] text-sec ${expanded ? "" : "line-clamp-3"}`}>{displayContent}</p>
                      {isLong && <button type="button" onClick={() => setExpandedIds((p) => ({ ...p, [item.id]: !p[item.id] }))} className="mt-1 text-[11.5px] font-medium text-info hover:underline cursor-pointer">{expanded ? "Show less" : "Show more"}</button>}
                    </div>
                    <span className="shrink-0 text-[11px] text-muted">{formatRelativeTime(item.createdAt)}</span>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5 pt-1">
                    {PROMOTE_TARGETS.map(({ id, btn, Icon, done }) => (
                      <button key={id} type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" disabled={act.busy || (id === "library" && !folders.length)} title={id === "library" ? (!folders.length ? "Add an approved Library folder first" : "Save as Markdown file in Library") : undefined}
                        onClick={() => void act.run(async () => { await cloakIpc.promoteInboxItem(item.id, id, undefined, folders[0]?.id ?? null); await load(); onPromoted?.(); return `Item ${done}.`; })}><Icon aria-hidden="true" className="h-3 w-3" />{btn}</button>
                    ))}
                    {item.status !== "archived" && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px] ml-auto" disabled={act.busy} onClick={() => void act.run(async () => { await cloakIpc.setPrivateInboxStatus(item.id, "archived"); await load(); })}><Archive aria-hidden="true" className="h-3 w-3" />Archive</button>}
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" aria-label={`Delete ${item.title}`} disabled={act.busy} onClick={() => void act.run(async () => { await cloakIpc.deletePrivateInboxItem(item.id); await load(); })}><Trash2 aria-hidden="true" className="h-3 w-3" />Delete</button>
                  </div>
                </li>
              );
            })}</ul>
            <ShowMoreFooter shown={Math.min(limit, visible.length)} total={visible.length} onMore={() => setLimit((n) => n + 50)} />
          </>
        )}
      </SectionCard>
    </div>
  );
}
