import { useDeferredValue, useMemo, useState } from "react";
import { FolderKanban, Lock, Search, SquarePen, Trash2, X } from "lucide-react";
import type { ProjectProfileDto } from "../types/cloak";
import { chatTitle, type Chat } from "../lib/chatHistory";
import { sliceGraphemes } from "../lib/format";

export function ChatList({ chats, openId, newChatOpen, busy, projects, activeProjectId, exportedTraceIds, overlay = false, onCloseOverlay, onSelectProject, onManageProjects, onNewChat, onSelect, onDelete }: {
  chats: Chat[]; openId: string; newChatOpen: boolean; busy: boolean; projects: ProjectProfileDto[]; activeProjectId: string | null; exportedTraceIds?: ReadonlySet<string>;
  overlay?: boolean; onCloseOverlay?: () => void;
  onSelectProject: (id: string | null) => void; onManageProjects: () => void; onNewChat: () => void; onSelect: (id: string) => void; onDelete: (id: string) => void;
}) {
  const [query, setQuery] = useState(""), [visibleLimit, setVisibleLimit] = useState(50);
  const deferredQuery = useDeferredValue(query);
  const visible = useMemo(() => { const q = deferredQuery.trim().toLowerCase(); return q ? chats.filter((c) => !c.unreadable && (chatTitle(c).toLowerCase().includes(q) || c.messages.some((m) => m.text.toLowerCase().includes(q)))) : chats; }, [chats, deferredQuery]);
  const shown = visible.slice(0, visibleLimit), remaining = Math.max(0, visible.length - shown.length);
  return (
    <nav aria-label="Chats" className={`cloak-card flex w-[224px] max-w-[calc(100vw-88px)] shrink-0 flex-col gap-2 p-2 ${overlay ? "h-full shadow-[var(--shadow-float)] border-strong" : ""}`}>
      {overlay && onCloseOverlay && (
        <div className="flex items-center justify-between px-1"><span className="text-[12px] font-semibold text-sec">Chats</span><button type="button" aria-label="Close chats sidebar" onClick={onCloseOverlay} className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] text-sec hover:bg-hover hover:text-ink cursor-pointer"><X aria-hidden="true" className="h-3.5 w-3.5" /></button></div>
      )}
      <div className="relative flex items-center">
        <Search aria-hidden="true" className="pointer-events-none absolute start-2.5 h-3.5 w-3.5 text-muted" />
        <input type="search" aria-label="Search chats" value={query} onChange={(e) => { setQuery(e.target.value); setVisibleLimit(50); }} placeholder="Search" className="cloak-input w-full py-1 ps-8 pe-6 text-[12px]" />
        {query && <button type="button" aria-label="Clear search" onClick={() => setQuery("")} className="absolute end-1.5 inline-flex h-4 w-4 items-center justify-center rounded-full text-muted hover:text-ink cursor-pointer"><X aria-hidden="true" className="h-3 w-3" /></button>}
      </div>
      <button type="button" disabled={busy} onClick={onNewChat} title="Start a new chat (Ctrl+N)" aria-keyshortcuts="Control+N" aria-current={newChatOpen || undefined} className={`flex w-full items-center gap-2 rounded-[7px] border border-hairline px-2.5 py-1.5 text-[12.5px] font-medium cursor-pointer hover:bg-active hover:border-strong active:scale-[0.985] disabled:opacity-45 disabled:cursor-not-allowed ${newChatOpen ? "bg-active border-strong" : "bg-hover"}`}><SquarePen aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span className="flex-1 text-start">New Chat</span><span aria-hidden="true" className="text-[10.5px] font-normal text-muted">Ctrl+N</span></button>
      <div className="flex min-w-0 items-center gap-1">
        <label htmlFor="chat-project-select" className="sr-only">Active project</label>
        <select id="chat-project-select" value={activeProjectId ?? ""} className="cloak-input h-7 w-0 min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap py-0.5 text-[11.5px]" title={projects.find((p) => p.id === activeProjectId)?.name ?? "Scope local folders, private words, and local notes by project"} onChange={(e) => e.target.value === "__manage__" ? onManageProjects() : onSelectProject(e.target.value || null)}>
          <option value="">All folders</option>{projects.map((p) => <option key={p.id} value={p.id}>{sliceGraphemes(p.name, 40)}</option>)}<option value="__manage__">Manage projects…</option>
        </select>
        <button type="button" onClick={onManageProjects} aria-label="Manage projects" title="Manage projects" className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] border border-hairline text-sec cursor-pointer transition-colors hover:bg-hover"><FolderKanban aria-hidden="true" className="h-3.5 w-3.5" /></button>
      </div>
      <ul className="min-h-0 flex-1 space-y-0.5 overflow-y-auto overscroll-contain">
        {!visible.length && <li className="px-2.5 py-1.5 text-[12px] text-muted">{query.trim() ? "No matching chats" : "No chats yet"}</li>}
        {shown.map((chat) => {
          const open = chat.id === openId, title = chatTitle(chat), hasTrace = exportedTraceIds?.has(chat.id.toLowerCase()) ?? false;
          return (
            <li key={chat.id} data-chat-id={chat.id} className={`flex items-center gap-1 rounded-[7px] transition-colors duration-150 hover:bg-hover ${open ? "bg-active" : ""}`}>
              {chat.unreadable ? <span className="flex min-w-0 flex-1 items-center gap-1.5 py-1.5 ps-2.5 text-[12.5px] text-muted" title="Cloak can't open this chat for your account"><Lock aria-hidden="true" className="h-3 w-3 shrink-0" /><span className="truncate">Can&apos;t open</span></span> : (
                <button type="button" aria-current={open || undefined} title={title} onClick={() => { onSelect(chat.id); if (overlay) onCloseOverlay?.(); }} className="min-w-0 flex-1 py-1.5 ps-2.5 text-start cursor-pointer active:scale-[0.985]">
                  <span dir="auto" className="block truncate text-[12.5px]">{title}</span>
                  <div className="flex items-center gap-1.5">{!chat.stored && chat.pending === null && <span className="text-[10.5px] text-muted" title="This chat is gone when Cloak closes">Not saved</span>}{hasTrace && <span className="text-[10.5px] font-medium text-ok" title="Exported to NEAR Traces folder">Trace</span>}</div>
                </button>
              )}
              <button type="button" aria-label="Delete chat" title="Delete chat" disabled={busy} onClick={() => onDelete(chat.id)} className="me-1 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-muted cursor-pointer transition-colors duration-150 hover:bg-active hover:text-ink disabled:opacity-45 disabled:cursor-not-allowed"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
            </li>
          );
        })}
        {remaining > 0 && <li className="pt-1"><button type="button" onClick={() => setVisibleLimit((n) => n + 50)} className="cloak-btn-secondary w-full py-1 text-[11.5px]">Show {Math.min(50, remaining)} more ({remaining.toLocaleString()} left)</button></li>}
      </ul>
    </nav>
  );
}
