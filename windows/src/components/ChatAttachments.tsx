import { useCallback, useState } from "react";
import { Check, Copy, FileText, X } from "lucide-react";
import type { ChatAttachment } from "../types/cloak";
import { Modal } from "./Controls";

/**
 * A file on a message, or waiting to be sent with the next one. While Cloak
 * holds its text, it opens to show it (`ChatView.swift:1746`).
 */
export function AttachmentChip({
  name,
  truncated,
  file,
  onRemove,
}: {
  name: string;
  truncated: boolean;
  /** The file with its text; missing once Cloak no longer holds it. */
  file: ChatAttachment | undefined;
  onRemove?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  return (
    <>
    <span
      className="inline-flex max-w-full items-center gap-1 rounded-full py-1 pr-1.5 pl-2.5 text-[11.5px]"
      style={{ background: "var(--bg-hover)", color: "var(--text-primary)" }}
    >
      <button
        type="button"
        disabled={!file}
        onClick={() => setOpen(true)}
        title={file ? undefined : "Cloak clears attached text when it closes. Attach the file again to use it."}
        className="inline-flex min-w-0 items-center gap-1.5 cursor-pointer disabled:cursor-default"
      >
        <FileText aria-hidden="true" className="h-3 w-3 shrink-0" style={{ color: "var(--text-muted)" }} />
        <span className="truncate font-medium">{name}</span>
        {truncated && <span style={{ color: "var(--text-muted)" }}>· excerpt</span>}
        {!file && (
          <span className="font-medium" style={{ color: "var(--status-amber)" }}>
            · Reattach to use
          </span>
        )}
      </button>
      {onRemove && (
        <button
          type="button"
          aria-label={`Remove ${name}`}
          title="Remove"
          onClick={onRemove}
          className="inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-full cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-active)]"
          style={{ color: "var(--text-muted)" }}
        >
          <X aria-hidden="true" className="h-3 w-3" />
        </button>
      )}
    </span>
    {open && file && <AttachmentText file={file} onClose={close} />}
    </>
  );
}

/** An attached file's text, with Copy Text (`ChatView.swift:1823`). */
function AttachmentText({ file, onClose }: { file: ChatAttachment; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    navigator.clipboard.writeText(file.text).then(() => setCopied(true), () => setCopied(false));
  };
  return (
    <Modal open title={file.name} subtitle={file.truncated ? "Excerpt" : undefined} onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-3 pt-3">
        <pre
          className="font-mono-cloak max-h-[50vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] p-3 text-[12px]"
          style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
        >
          {file.text}
        </pre>
        <div className="flex justify-end">
          <button type="button" onClick={copy} className="cloak-btn-secondary inline-flex items-center gap-1.5">
            {copied ? (
              <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
            ) : (
              <Copy aria-hidden="true" className="h-3.5 w-3.5" />
            )}
            {copied ? "Copied" : "Copy Text"}
          </button>
        </div>
      </div>
    </Modal>
  );
}
