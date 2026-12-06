import { FolderKanban, Lock, SquarePen, Trash2 } from "lucide-react";
import type { ProjectProfileDto } from "../types/cloak";
import { chatTitle, type Chat } from "../lib/chatHistory";

/** The chats with messages, newest first, under a New Chat button and Project switcher. */
export function ChatList({
  chats,
  openId,
  newChatOpen,
  busy,
  projects,
  activeProjectId,
  exportedTraceIds,
  onSelectProject,
  onManageProjects,
  onNewChat,
  onSelect,
  onDelete,
}: {
  chats: Chat[];
  openId: string;
  newChatOpen: boolean;
  busy: boolean;
  projects: ProjectProfileDto[];
  activeProjectId: string | null;
  exportedTraceIds?: ReadonlySet<string>;
  onSelectProject: (id: string | null) => void;
  onManageProjects: () => void;
  onNewChat: () => void;
  onSelect: (id: string) => void;
  onDelete: (id: string) => void;
}) {
  return (
    <nav aria-label="Chats" className="cloak-card flex w-[198px] shrink-0 flex-col gap-2 p-2">
      <button
        type="button"
        disabled={busy}
        onClick={onNewChat}
        title="Start a new chat (Ctrl+N)"
        aria-keyshortcuts="Control+N"
        aria-current={newChatOpen || undefined}
        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)] disabled:opacity-45 disabled:cursor-not-allowed"
        style={{
          background: newChatOpen ? "var(--bg-active)" : "var(--bg-hover)",
          border: "1px solid var(--border-hairline)",
        }}
      >
        <SquarePen aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
        <span className="flex-1 text-left">New Chat</span>
        <span aria-hidden="true" className="text-[10.5px] font-normal" style={{ color: "var(--text-muted)" }}>
          Ctrl+N
        </span>
      </button>

      {/* Active Project Switcher (`ProjectProfile.swift`, row 25) */}
      <div className="flex items-center gap-1">
        <label htmlFor="chat-project-select" className="sr-only">
          Active project
        </label>
        <select
          id="chat-project-select"
          value={activeProjectId ?? ""}
          onChange={(e) => {
            if (e.target.value === "__manage__") {
              onManageProjects();
              return;
            }
            onSelectProject(e.target.value === "" ? null : e.target.value);
          }}
          className="cloak-input min-w-0 flex-1 py-1 text-[11.5px]"
          title="Scope local folders, private words, and local notes by project"
        >
          <option value="">All folders</option>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
          <option value="__manage__">Manage projects…</option>
        </select>
        <button
          type="button"
          onClick={onManageProjects}
          aria-label="Manage projects"
          title="Manage projects"
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors hover:bg-[var(--bg-hover)]"
          style={{ border: "1px solid var(--border-hairline)", color: "var(--text-secondary)" }}
        >
          <FolderKanban aria-hidden="true" className="h-3.5 w-3.5" />
        </button>
      </div>

      <ul className="min-h-0 flex-1 space-y-0.5 overflow-y-auto overscroll-contain">
        {chats.length === 0 && (
          <li className="px-2.5 py-1.5 text-[12px]" style={{ color: "var(--text-muted)" }}>
            No chats yet
          </li>
        )}
        {chats.map((chat) => {
          const open = chat.id === openId;
          const title = chatTitle(chat);
          const hasTrace = exportedTraceIds?.has(chat.id.toLowerCase()) ?? false;
          return (
            <li
              key={chat.id}
              data-chat-id={chat.id}
              className="flex items-center gap-1 rounded-[7px] transition-colors duration-150 hover:bg-[var(--bg-hover)]"
              style={open ? { background: "var(--bg-active)" } : undefined}
            >
              {chat.unreadable ? (
                <span
                  className="flex min-w-0 flex-1 items-center gap-1.5 py-1.5 pl-2.5 text-[12.5px]"
                  style={{ color: "var(--text-muted)" }}
                  title="Windows can't open this chat for your account"
                >
                  <Lock aria-hidden="true" className="h-3 w-3 shrink-0" />
                  <span className="truncate">Can't open</span>
                </span>
              ) : (
                <button
                  type="button"
                  aria-current={open || undefined}
                  title={title}
                  onClick={() => onSelect(chat.id)}
                  className="min-w-0 flex-1 py-1.5 pl-2.5 text-left cursor-pointer"
                >
                  <span className="block truncate text-[12.5px]">{title}</span>
                  <div className="flex items-center gap-1.5">
                    {!chat.stored && chat.pending === null && (
                      <span
                        className="text-[10.5px]"
                        style={{ color: "var(--text-muted)" }}
                        title="This chat is gone when Cloak closes"
                      >
                        Not saved
                      </span>
                    )}
                    {hasTrace && (
                      <span
                        className="text-[10.5px] font-medium"
                        style={{ color: "var(--status-green)" }}
                        title="Exported to NEAR Traces folder on this PC"
                      >
                        Trace
                      </span>
                    )}
                  </div>
                </button>
              )}
              <button
                type="button"
                aria-label="Delete chat"
                title="Delete chat"
                disabled={busy}
                onClick={() => onDelete(chat.id)}
                className="mr-1 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)] hover:text-[var(--text-primary)] disabled:opacity-45 disabled:cursor-not-allowed"
                style={{ color: "var(--text-muted)" }}
              >
                <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
