import { useCallback, useEffect, useState } from "react";
import { Archive, BookOpen, Brain, ClipboardPaste, FilePlus2, Inbox, Plus, Trash2, UserCheck } from "lucide-react";
import { formatRelativeTime, type PrivateInboxItem, type PrivateInboxStatus, type RagFolderDto } from "../types/cloak";
import { cloakIpc, isTauriRuntime, pickLocalFile } from "../lib/ipc";
import { errText } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { SegmentedControl, StatusPill } from "./Controls";
import { SectionCard } from "./primitives";

type FilterValue = "all" | PrivateInboxStatus;

const PROMOTE_LABELS = {
  ai_profile: "staged in AI Profile review queue",
  memory: "appended to Local Memory (MEMORY.md)",
  library: "saved as Markdown in your Library folder",
} as const;

export function PrivateInboxPanel({
  folders, onPromoted, onAnnounce,
}: { folders: RagFolderDto[]; onPromoted?: () => void; onAnnounce: (msg: string) => void }) {
  const [items, setItems] = useState<PrivateInboxItem[]>([]);
  const [filter, setFilter] = useState<FilterValue>("inbox");
  const [titleDraft, setTitleDraft] = useState("");
  const [contentDraft, setContentDraft] = useState("");
  const [notice, setNotice] = useState<string | null>(null);

  const act = useAsyncAction(async (fn: () => Promise<string | void>) => {
    setNotice(null);
    const msg = await fn();
    if (msg) { setNotice(msg); onAnnounce(msg); }
  });

  const load = useCallback(async () => {
    try { setItems(await cloakIpc.listPrivateInbox()); } catch (err) { act.setError(errText(err)); }
  }, []);

  useEffect(() => { void load(); }, [load]);

  const handleAddNote = () => contentDraft.trim() && void act.run(async () => {
    await cloakIpc.addPrivateInboxItem(titleDraft.trim() || null, contentDraft, "note", null);
    setTitleDraft(""); setContentDraft("");
    await load();
    return "Saved note locally to Private Inbox.";
  });

  const handlePasteClipboard = () => void act.run(async () => {
    const text = await navigator.clipboard.readText();
    if (!text.trim()) throw new Error("Clipboard has no text to capture.");
    await cloakIpc.addPrivateInboxItem(null, text, "clipboard", "Clipboard");
    await load();
    return "Captured clipboard snippet into Private Inbox.";
  });

  const handlePickFile = () => void act.run(async () => {
    const chosen = isTauriRuntime() ? await pickLocalFile("Capture file into Private Inbox") : "meeting-notes.md";
    if (!chosen) return;
    await cloakIpc.addPrivateInboxFile(chosen);
    await load();
    return `Captured ${chosen.split(/[\\/]/).pop()} locally.`;
  });

  const handlePromote = (id: string, target: keyof typeof PROMOTE_LABELS) => void act.run(async () => {
    await cloakIpc.promoteInboxItem(id, target, undefined, folders[0]?.id ?? null);
    await load();
    onPromoted?.();
    return `Item ${PROMOTE_LABELS[target]}.`;
  });

  const visible = items.filter((i) => filter === "all" || i.status === filter);

  return (
    <div className="space-y-4">
      <SectionCard
        headingId="private-inbox-capture-heading"
        title="Capture locally to Private Inbox"
        subtitle={<>Stays strictly on this PC (<code className="font-mono-cloak">0600</code>). Automatically refuses <code className="font-mono-cloak">.env</code>, private key, and <code className="font-mono-cloak">.cloakvault</code> files.</>}
        className="p-5 space-y-3"
        actions={
          <>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={handlePasteClipboard}>
              <ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5" />Paste clipboard
            </button>
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={act.busy} onClick={handlePickFile}>
              <FilePlus2 aria-hidden="true" className="h-3.5 w-3.5" />Add file…
            </button>
          </>
        }
      >
        <div className="space-y-2">
          <input type="text" value={titleDraft} onChange={(e) => setTitleDraft(e.target.value)}
            placeholder="Optional title" aria-label="Private Inbox note title" className="cloak-input w-full" />
          <textarea rows={3} value={contentDraft} onChange={(e) => setContentDraft(e.target.value)}
            placeholder="Jot down a thought, excerpt, or research snippet to triage later…" aria-label="Private Inbox note content" className="cloak-input w-full resize-y" />
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11.5px] text-muted">Promote captured items to your AI Profile, Local Memory, or Library folders.</span>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={act.busy || !contentDraft.trim()} onClick={handleAddNote}>
              <Plus aria-hidden="true" className="h-3.5 w-3.5" />Save to Inbox
            </button>
          </div>
        </div>
        {notice && <p role="status" className="text-[12px] text-ok">{notice}</p>}
        {act.error && <p role="alert" className="text-[12px] text-err">{act.error}</p>}
      </SectionCard>

      <SectionCard
        headingId="private-inbox-items-heading"
        title={`Captured items (${visible.length})`}
        icon={<Inbox aria-hidden="true" className="h-4 w-4 text-sec" />}
        className="p-5 space-y-3.5"
        actions={
          <SegmentedControl ariaLabel="Filter Private Inbox status" value={filter} onChange={setFilter}
            options={[{ value: "inbox", label: "Inbox" }, { value: "triaged", label: "Triaged" }, { value: "archived", label: "Archived" }, { value: "all", label: "All" }]} />
        }
      >
        {visible.length === 0 ? (
          <p className="py-4 text-center text-[12.5px] text-muted">No items in this view yet.</p>
        ) : (
          <ul className="space-y-2.5">
            {visible.map((item) => (
              <li key={item.id} className="rounded-[9px] bg-subtle border border-hairline p-3.5 space-y-2">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[13px] font-semibold break-words">{item.title}</span>
                      <StatusPill tone={item.status === "inbox" ? "blue" : item.status === "triaged" ? "green" : "neutral"}>{item.status}</StatusPill>
                      {item.promotedTo.map((target) => <StatusPill key={target} tone="green">→ {target.replaceAll("_", " ")}</StatusPill>)}
                    </div>
                    <p className="mt-1 whitespace-pre-wrap break-words text-[12.5px] text-sec">{item.content}</p>
                  </div>
                  <span className="shrink-0 text-[11px] text-muted">{formatRelativeTime(item.createdAt)}</span>
                </div>
                <div className="flex flex-wrap items-center gap-1.5 pt-1">
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" disabled={act.busy} onClick={() => handlePromote(item.id, "ai_profile")}>
                    <UserCheck aria-hidden="true" className="h-3 w-3" />Stage in Profile
                  </button>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" disabled={act.busy} onClick={() => handlePromote(item.id, "memory")}>
                    <Brain aria-hidden="true" className="h-3 w-3" />Add to Memory
                  </button>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" disabled={act.busy || folders.length === 0}
                    title={folders.length === 0 ? "Add an approved Library folder first" : "Save as Markdown file in Library"} onClick={() => handlePromote(item.id, "library")}>
                    <BookOpen aria-hidden="true" className="h-3 w-3" />Save to Library
                  </button>
                  {item.status !== "archived" && (
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px] ml-auto" disabled={act.busy}
                      onClick={() => void cloakIpc.setPrivateInboxStatus(item.id, "archived").then(load)}>
                      <Archive aria-hidden="true" className="h-3 w-3" />Archive
                    </button>
                  )}
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" aria-label={`Delete ${item.title}`} disabled={act.busy}
                    onClick={() => void cloakIpc.deletePrivateInboxItem(item.id).then(load)}>
                    <Trash2 aria-hidden="true" className="h-3 w-3" />Delete
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </SectionCard>
    </div>
  );
}
