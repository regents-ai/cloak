import { useCallback, useEffect, useState } from "react";
import {
  Archive,
  BookOpen,
  Brain,
  ClipboardPaste,
  FilePlus2,
  Inbox,
  Plus,
  Trash2,
  UserCheck,
} from "lucide-react";
import {
  formatRelativeTime,
  type PrivateInboxItem,
  type PrivateInboxStatus,
  type RagFolderDto,
} from "../types/cloak";
import { parityIpc, pickLocalFile } from "../lib/parityIpc";
import { isTauriRuntime } from "../lib/ipc";
import { SegmentedControl, StatusPill } from "./Controls";

type FilterValue = "all" | PrivateInboxStatus;

export function PrivateInboxPanel({
  folders,
  onPromoted,
  onAnnounce,
}: {
  folders: RagFolderDto[];
  onPromoted?: () => void;
  onAnnounce: (msg: string) => void;
}) {
  const [items, setItems] = useState<PrivateInboxItem[]>([]);
  const [filter, setFilter] = useState<FilterValue>("inbox");
  const [titleDraft, setTitleDraft] = useState("");
  const [contentDraft, setContentDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setItems(await parityIpc.listPrivateInbox());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleAddNote = async () => {
    if (!contentDraft.trim()) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await parityIpc.addPrivateInboxItem(titleDraft.trim() || null, contentDraft, "note", null);
      setTitleDraft("");
      setContentDraft("");
      await load();
      setNotice("Saved note locally to Private Inbox.");
      onAnnounce("Saved note to Private Inbox.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePasteClipboard = async () => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const text = await navigator.clipboard.readText();
      if (!text.trim()) {
        setError("Clipboard has no text to capture.");
        return;
      }
      await parityIpc.addPrivateInboxItem(null, text, "clipboard", "Clipboard");
      await load();
      setNotice("Captured clipboard snippet into Private Inbox.");
      onAnnounce("Captured clipboard snippet.");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not read clipboard.");
    } finally {
      setBusy(false);
    }
  };

  const handlePickFile = async () => {
    setError(null);
    setNotice(null);
    const chosen = isTauriRuntime()
      ? await pickLocalFile("Capture file into Private Inbox")
      : "meeting-notes.md";
    if (!chosen) return;
    setBusy(true);
    try {
      await parityIpc.addPrivateInboxFile(chosen);
      await load();
      setNotice(`Captured ${chosen.split(/[\\/]/).pop()} locally.`);
      onAnnounce("Captured file into Private Inbox.");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePromote = async (id: string, target: "ai_profile" | "memory" | "library") => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await parityIpc.promoteInboxItem(id, target, undefined, folders[0]?.id ?? null);
      await load();
      onPromoted?.();
      const label =
        target === "ai_profile"
          ? "staged in AI Profile review queue"
          : target === "memory"
            ? "appended to Local Memory (MEMORY.md)"
            : "saved as Markdown in your Library folder";
      setNotice(`Item ${label}.`);
      onAnnounce(`Promoted inbox item (${label}).`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const visible = items.filter((i) => filter === "all" || i.status === filter);

  return (
    <div className="space-y-4">
      <section aria-labelledby="private-inbox-capture-heading" className="cloak-card p-5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 id="private-inbox-capture-heading" className="text-[15px] font-semibold">
              Capture locally to Private Inbox
            </h2>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Stays strictly on this PC (<code className="font-mono-cloak">0600</code>). Automatically refuses <code className="font-mono-cloak">.env</code>, private key, and <code className="font-mono-cloak">.cloakvault</code> files.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              disabled={busy}
              onClick={() => void handlePasteClipboard()}
            >
              <ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5" />
              Paste clipboard
            </button>
            <button
              type="button"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
              disabled={busy}
              onClick={() => void handlePickFile()}
            >
              <FilePlus2 aria-hidden="true" className="h-3.5 w-3.5" />
              Add file…
            </button>
          </div>
        </div>

        <div className="space-y-2">
          <input
            type="text"
            value={titleDraft}
            onChange={(e) => setTitleDraft(e.target.value)}
            placeholder="Optional title"
            aria-label="Private Inbox note title"
            className="cloak-input w-full"
          />
          <textarea
            rows={3}
            value={contentDraft}
            onChange={(e) => setContentDraft(e.target.value)}
            placeholder="Jot down a thought, excerpt, or research snippet to triage later…"
            aria-label="Private Inbox note content"
            className="cloak-input w-full resize-y"
          />
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
              Promote captured items to your AI Profile, Local Memory, or Library folders.
            </span>
            <button
              type="button"
              className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={busy || !contentDraft.trim()}
              onClick={() => void handleAddNote()}
            >
              <Plus aria-hidden="true" className="h-3.5 w-3.5" />
              Save to Inbox
            </button>
          </div>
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

      <section aria-labelledby="private-inbox-items-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Inbox aria-hidden="true" className="h-4 w-4" style={{ color: "var(--text-secondary)" }} />
            <h2 id="private-inbox-items-heading" className="text-[14px] font-semibold">
              Captured items ({visible.length})
            </h2>
          </div>
          <SegmentedControl
            ariaLabel="Filter Private Inbox status"
            value={filter}
            options={[
              { value: "inbox", label: "Inbox" },
              { value: "triaged", label: "Triaged" },
              { value: "archived", label: "Archived" },
              { value: "all", label: "All" },
            ]}
            onChange={setFilter}
          />
        </div>

        {visible.length === 0 ? (
          <p className="py-4 text-center text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            No items in this view yet.
          </p>
        ) : (
          <ul className="space-y-2.5">
            {visible.map((item) => (
              <li
                key={item.id}
                className="rounded-[9px] p-3.5 space-y-2"
                style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[13px] font-semibold break-words">{item.title}</span>
                      <StatusPill
                        tone={item.status === "inbox" ? "blue" : item.status === "triaged" ? "green" : "neutral"}
                      >
                        {item.status}
                      </StatusPill>
                      {item.promotedTo.map((target) => (
                        <StatusPill key={target} tone="green">
                          → {target.replaceAll("_", " ")}
                        </StatusPill>
                      ))}
                    </div>
                    <p className="mt-1 whitespace-pre-wrap break-words text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                      {item.content}
                    </p>
                  </div>
                  <span className="shrink-0 text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {formatRelativeTime(item.createdAt)}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-1.5 pt-1">
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    disabled={busy}
                    onClick={() => void handlePromote(item.id, "ai_profile")}
                  >
                    <UserCheck aria-hidden="true" className="h-3 w-3" />
                    Stage in Profile
                  </button>
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    disabled={busy}
                    onClick={() => void handlePromote(item.id, "memory")}
                  >
                    <Brain aria-hidden="true" className="h-3 w-3" />
                    Add to Memory
                  </button>
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    disabled={busy || folders.length === 0}
                    title={folders.length === 0 ? "Add an approved Library folder first" : "Save as Markdown file in Library"}
                    onClick={() => void handlePromote(item.id, "library")}
                  >
                    <BookOpen aria-hidden="true" className="h-3 w-3" />
                    Save to Library
                  </button>
                  {item.status !== "archived" && (
                    <button
                      type="button"
                      className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px] ml-auto"
                      disabled={busy}
                      onClick={() => {
                        void parityIpc.setPrivateInboxStatus(item.id, "archived").then(load);
                      }}
                    >
                      <Archive aria-hidden="true" className="h-3 w-3" />
                      Archive
                    </button>
                  )}
                  <button
                    type="button"
                    className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                    aria-label={`Delete ${item.title}`}
                    disabled={busy}
                    onClick={() => {
                      void parityIpc.deletePrivateInboxItem(item.id).then(load);
                    }}
                  >
                    <Trash2 aria-hidden="true" className="h-3 w-3" />
                    Delete
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
