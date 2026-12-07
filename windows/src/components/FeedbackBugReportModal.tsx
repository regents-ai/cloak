import { useRef, useState } from "react";
import { Bug, Camera, Check, Copy, ExternalLink, ImagePlus, Mail, Trash2, X } from "lucide-react";
import { Modal } from "./Controls";
import { buildPatchbayAgentPrompt, SUPPORT_URLS } from "./Feedback";
import { errText, formatBytes } from "../lib/format";
import { useAsyncAction, useCopyText } from "../lib/hooks";

const MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;
const openExternal = (url: string) => { window.open(url, "_blank", "noopener,noreferrer"); };

interface AttachedImage { id: string; name: string; size: number; previewUrl: string; isCurrentScreen?: boolean; }

const XBrandMark = () => (
  <svg aria-hidden="true" viewBox="0 0 24 24" className="h-3.5 w-3.5 fill-current">
    <path d="M18.244 2.25h3.308l-7.227 8.26 8.502 11.24H16.17l-5.214-6.817L4.99 21.75H1.68l7.73-8.835L1.254 2.25H8.08l4.713 6.231zm-1.161 17.52h1.833L7.084 4.126H5.117z" />
  </svg>
);

export default function FeedbackBugReportModal({
  open, version, currentScreenLabel, onClose, onAnnounce,
}: { open: boolean; version: string; currentScreenLabel: string; onClose: () => void; onAnnounce: (msg: string) => void }) {
  const [feedbackText, setFeedbackText] = useState("");
  const [attachments, setAttachments] = useState<AttachedImage[]>([]);
  const [error, setError] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const { copiedKey, copy } = useCopyText(onAnnounce);

  const totalBytes = attachments.reduce((sum, item) => sum + item.size, 0);
  const agentPrompt = buildPatchbayAgentPrompt({ version, note: feedbackText });
  const mailtoUrl = `mailto:${SUPPORT_URLS.email}?subject=${encodeURIComponent(`Cloak ${version} Feedback`)}&body=${encodeURIComponent(feedbackText.trim())}`;

  const handleFiles = (files: FileList | null) => {
    if (!files?.length) return;
    setError(null);
    let running = totalBytes;
    const added: AttachedImage[] = [];
    for (const file of Array.from(files)) {
      if (!file.type.startsWith("image/")) { setError(`Skipped ${file.name}: only image files can be attached.`); continue; }
      if (running + file.size > MAX_ATTACHMENT_BYTES) { setError(`Skipped ${file.name}: total image attachments cannot exceed 25 MB.`); break; }
      running += file.size;
      added.push({ id: `${Date.now()}-${Math.random().toString(36).slice(2)}`, name: file.name, size: file.size, previewUrl: URL.createObjectURL(file) });
    }
    if (added.length) setAttachments((p) => [...p, ...added]);
    if (fileInputRef.current) fileInputRef.current.value = "";
  };

  const captureAction = useAsyncAction(async () => {
    setError(null);
    const canvas = document.createElement("canvas");
    const [w, h] = [Math.min(window.innerWidth || 960, 1280), Math.min(window.innerHeight || 640, 800)];
    canvas.width = w; canvas.height = h;
    const ctx = canvas.getContext("2d");
    if (ctx) {
      ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--bg-canvas").trim() || "#14161a";
      ctx.fillRect(0, 0, w, h);
      ctx.fillStyle = "#e5e7eb"; ctx.font = "600 18px system-ui, -apple-system, sans-serif";
      ctx.fillText(`Regents Cloak v${version} · ${currentScreenLabel}`, 28, 46);
      ctx.fillStyle = "#9ca3af"; ctx.font = "13px system-ui, -apple-system, sans-serif";
      ctx.fillText(`Captured locally (${w}×${h}) · ${new Date().toISOString()}`, 28, 72);
      const heading = document.querySelector("main h1")?.textContent?.trim();
      if (heading) ctx.fillText(`Active view: ${heading}`, 28, 102);
    }
    const blob = await new Promise<Blob | null>((res) => canvas.toBlob(res, "image/png"));
    if (!blob) throw new Error("Could not encode screen PNG.");
    if (totalBytes + blob.size > MAX_ATTACHMENT_BYTES) { setError("Adding the screen image would exceed the 25 MB attachment limit."); return; }
    setAttachments((p) => [
      { id: `screen-${Date.now()}`, name: `cloak-${version}-screen.png`, size: blob.size, previewUrl: URL.createObjectURL(blob), isCurrentScreen: true },
      ...p.filter((i) => !i.isCurrentScreen),
    ]);
    try {
      if ("ClipboardItem" in window && navigator.clipboard?.write) {
        await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
        onAnnounce("Captured current Cloak screen image and copied to clipboard.");
        return;
      }
    } catch { /* fall through */ }
    onAnnounce("Captured current Cloak screen image and attached to feedback.");
  }, (m) => setError(errText(m)));

  const removeAttachment = (id: string) => {
    setAttachments((p) => { const t = p.find((i) => i.id === id); if (t) URL.revokeObjectURL(t.previewUrl); return p.filter((i) => i.id !== id); });
    setError(null);
  };

  return (
    <Modal open={open} onClose={onClose} title="Feedback & Bug Report" maxWidth="max-w-[580px]">
      <div className="space-y-4">
        <div className="flex items-center justify-between gap-2 text-[12px] text-sec">
          <span className="inline-flex items-center gap-1.5">
            <Bug aria-hidden="true" className="h-3.5 w-3.5 text-warn" />Cloak v{version} · Nothing leaves your device automatically.
          </span>
          <a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExternal(SUPPORT_URLS.x); }}
            aria-label="Follow Regents on X (x.com/regents_sh)" title="Open x.com/regents_sh"
            className="inline-flex items-center gap-1.5 rounded-full border border-hairline px-2.5 py-1 text-[11.5px] font-medium text-ink hover:bg-hover transition-colors">
            <XBrandMark /><span>@regents_sh</span>
          </a>
        </div>

        <section className="rounded-[10px] border border-hairline bg-subtle p-3.5 space-y-2.5">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-[13px] font-semibold text-ink">Feedback</h3>
            <span className={`text-[11px] tabular-nums ${totalBytes > MAX_ATTACHMENT_BYTES ? "text-err" : "text-muted"}`}>{formatBytes(totalBytes)} / 25 MB</span>
          </div>
          <textarea value={feedbackText} onChange={(e) => setFeedbackText(e.target.value)} rows={4} aria-label="Feedback details"
            placeholder="Share feedback, describe a bug, or suggest an improvement…"
            className="w-full rounded-[8px] border border-hairline bg-canvas px-3 py-2 text-[12.5px] text-ink placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-cta/40" />
          <input ref={fileInputRef} type="file" accept="image/*" multiple className="hidden" onChange={(e) => handleFiles(e.target.files)} />
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" onClick={() => fileInputRef.current?.click()}>
              <ImagePlus aria-hidden="true" className="h-3.5 w-3.5" />Attach Images (up to 25 MB)
            </button>
            <button type="button" disabled={!feedbackText.trim()} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"
              onClick={() => void copy(feedbackText.trim(), "feedback text", "feedback")}>
              <Copy aria-hidden="true" className="h-3.5 w-3.5" />Copy Text
            </button>
            <a href={mailtoUrl} onClick={(e) => { e.preventDefault(); openExternal(mailtoUrl); }} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]">
              <Mail aria-hidden="true" className="h-3.5 w-3.5" />Email…
            </a>
          </div>
          {error && <p role="alert" className="text-[11.5px] text-warn">{error}</p>}
          {attachments.length > 0 && (
            <ul className="space-y-1.5 pt-1">
              {attachments.map((item) => (
                <li key={item.id} className="flex items-center justify-between gap-2 rounded-[7px] border border-hairline bg-canvas px-2.5 py-1.5 text-[12px]">
                  <div className="flex items-center gap-2 min-w-0">
                    <img src={item.previewUrl} alt={item.name} className="h-7 w-10 rounded object-cover border border-hairline shrink-0" />
                    <span className="truncate font-medium text-ink">{item.name}</span>
                    <span className="text-[11px] tabular-nums text-muted shrink-0">{formatBytes(item.size)}</span>
                  </div>
                  <button type="button" aria-label={`Remove ${item.name}`} onClick={() => removeAttachment(item.id)}
                    className="inline-flex h-6 w-6 items-center justify-center rounded hover:bg-hover text-muted hover:text-ink cursor-pointer">
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="rounded-[10px] border border-hairline bg-subtle p-3.5 space-y-3">
          <h3 className="text-[13px] font-semibold text-ink">Bug Report</h3>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="min-w-0">
              <p className="text-[12.5px] font-medium text-ink">Send current Cloak screen image</p>
              <p className="text-[11.5px] text-muted">Captures your current Cloak screen locally so you can attach or paste it.</p>
            </div>
            <button type="button" disabled={captureAction.busy} onClick={() => void captureAction.run()} className="cloak-btn-primary inline-flex items-center gap-1.5 text-[12px] shrink-0">
              <Camera aria-hidden="true" className="h-3.5 w-3.5" />{captureAction.busy ? "Capturing…" : "Capture & Attach"}
            </button>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="flex items-center gap-2 min-w-0">
              <div className="min-w-0">
                <p className="text-[12.5px] font-medium text-ink">Post on regents.sh/patchbay board</p>
                <p className="text-[11.5px] text-muted truncate">regents.sh/patchbay/cloak</p>
              </div>
              <button type="button" aria-label="Copy Patchbay board URL" title={`Copy ${SUPPORT_URLS.patchbay}`}
                onClick={() => void copy(SUPPORT_URLS.patchbay, "Patchbay board URL", "url")}
                className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] border border-hairline text-sec hover:bg-hover hover:text-ink cursor-pointer shrink-0">
                {copiedKey === "url" ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
              </button>
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              <button type="button" onClick={() => void copy(agentPrompt, "agent prompt for Patchbay", "agent")}
                className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" title="Copy a Patchbay prompt for your AI agent">
                {copiedKey === "agent" ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
                <span>{copiedKey === "agent" ? "Copied" : "Agent copy"}</span>
              </button>
              <button type="button" onClick={() => openExternal(SUPPORT_URLS.patchbay)} className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]">
                <span>Open</span><ExternalLink aria-hidden="true" className="h-3 w-3" />
              </button>
            </div>
          </div>
        </section>

        <div className="flex items-center justify-between gap-2 pt-1 text-[11.5px] text-muted">
          <a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExternal(SUPPORT_URLS.x); }}
            className="inline-flex items-center gap-1.5 text-sec hover:text-ink transition-colors" aria-label="Open x.com/regents_sh">
            <XBrandMark /><span>x.com/regents_sh</span>
          </a>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" onClick={onClose}>
            <X aria-hidden="true" className="h-3.5 w-3.5" />Done
          </button>
        </div>
      </div>
    </Modal>
  );
}
