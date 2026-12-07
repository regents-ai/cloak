import { useRef, useState } from "react";
import { Bug, Camera, Check, Copy, ExternalLink, ImagePlus, Mail, Send, ShieldAlert, Trash2, X } from "lucide-react";
import { Modal } from "./Controls";
import { buildPatchbayAgentPrompt, SUPPORT_URLS } from "./Feedback";
import { errText, formatBytes } from "../lib/format";
import { useAsyncAction, useCopyText } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";

const MAX_IMAGES = 4;
const MAX_IMAGE_BYTES = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES = 10 * 1024 * 1024;
const ALLOWED_MIME = new Set(["image/png", "image/jpeg", "image/webp"]);
const openExternal = (url: string) => { window.open(url, "_blank", "noopener,noreferrer"); };
interface AttachedImage { id: string; name: string; size: number; dataUrl: string; isCurrentScreen?: boolean }

const blobToDataUrl = (blob: Blob) => new Promise<string>((resolve, reject) => {
  const reader = new FileReader();
  reader.onload = () => (typeof reader.result === "string" ? resolve(reader.result) : reject(new Error("Could not encode image.")));
  reader.onerror = () => reject(new Error("Could not read image."));
  reader.readAsDataURL(blob);
});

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
  const [capturedScreen, setCapturedScreen] = useState<AttachedImage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [hasSecretBlock, setHasSecretBlock] = useState(false);
  const [sendReceipt, setSendReceipt] = useState<string | null>(null);
  const [screenReceipt, setScreenReceipt] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const { copiedKey, copy } = useCopyText(onAnnounce);

  const trimmed = feedbackText.trim();
  const totalBytes = attachments.reduce((sum, item) => sum + item.size, 0);
  const agentPrompt = buildPatchbayAgentPrompt({ version, note: feedbackText });
  const mailtoUrl = `mailto:${SUPPORT_URLS.email}?subject=${encodeURIComponent(`Cloak ${version} Feedback`)}&body=${encodeURIComponent(trimmed)}`;

  const handleFiles = async (files: FileList | null) => {
    if (!files?.length) return;
    setError(null);
    let running = totalBytes;
    const added: AttachedImage[] = [];
    for (const file of Array.from(files)) {
      if (attachments.length + added.length >= MAX_IMAGES) { setError(`Direct send supports at most ${MAX_IMAGES} images.`); break; }
      if (!ALLOWED_MIME.has(file.type)) { setError(`Skipped ${file.name}: only PNG, JPEG, or WebP images can be sent.`); continue; }
      if (file.size > MAX_IMAGE_BYTES) { setError(`Skipped ${file.name}: each image must be 4 MB or smaller.`); continue; }
      if (running + file.size > MAX_TOTAL_BYTES) { setError(`Skipped ${file.name}: total image attachments cannot exceed 10 MB.`); break; }
      try {
        const dataUrl = await blobToDataUrl(file);
        running += file.size;
        added.push({ id: `${Date.now()}-${Math.random().toString(36).slice(2)}`, name: file.name, size: file.size, dataUrl });
      } catch { setError(`Could not read ${file.name}.`); }
    }
    if (added.length) setAttachments((p) => [...p, ...added]);
    if (fileInputRef.current) fileInputRef.current.value = "";
  };

  const captureSnapshot = async (): Promise<AttachedImage> => {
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
    return { id: `screen-${Date.now()}`, name: `cloak-${version}-screen.png`, size: blob.size, dataUrl: await blobToDataUrl(blob), isCurrentScreen: true };
  };

  const onSendError = (m: unknown) => {
    const msg = errText(m);
    setHasSecretBlock(msg.toLowerCase().includes("detected possible secrets"));
    setError(msg);
  };

  const captureAction = useAsyncAction(async () => {
    setError(null);
    const shot = await captureSnapshot();
    if (totalBytes + shot.size > MAX_TOTAL_BYTES) return setError("Adding the screen image would exceed the 10 MB attachment limit.");
    setCapturedScreen(shot);
    setAttachments((p) => [shot, ...p.filter((i) => !i.isCurrentScreen)].slice(0, MAX_IMAGES));
    onAnnounce("Captured current Cloak screen image and attached to feedback.");
  }, (m) => setError(errText(m)));

  const sendFeedbackAction = useAsyncAction(async () => {
    setError(null); setHasSecretBlock(false); setSendReceipt(null);
    const hasScreen = attachments.some((i) => i.isCurrentScreen);
    const receipt = await cloakIpc.submitCloakFeedback({
      kind: hasScreen ? "bug_report" : "feedback",
      message: feedbackText,
      appVersion: version,
      activeView: currentScreenLabel,
      images: attachments.map((i) => ({ name: i.name, base64Data: i.dataUrl, isCurrentScreen: Boolean(i.isCurrentScreen) })),
    });
    setSendReceipt(`Sent to Regents (${receipt.id})${receipt.secretsRedacted ? " · secrets redacted" : ""}.`);
    setFeedbackText(""); setAttachments([]);
    onAnnounce(`Feedback sent (${receipt.id}).`);
  }, onSendError);

  const sendScreenAction = useAsyncAction(async () => {
    setError(null); setHasSecretBlock(false); setScreenReceipt(null);
    const shot = capturedScreen ?? (await captureSnapshot());
    setCapturedScreen(shot);
    const images = [shot, ...attachments.filter((i) => !i.isCurrentScreen).slice(0, MAX_IMAGES - 1)];
    const receipt = await cloakIpc.submitCloakFeedback({
      kind: trimmed ? "bug_report" : "screenshot",
      message: feedbackText,
      appVersion: version,
      activeView: currentScreenLabel,
      images: images.map((i) => ({ name: i.name, base64Data: i.dataUrl, isCurrentScreen: Boolean(i.isCurrentScreen) })),
    });
    setScreenReceipt(`Sent screen image (${receipt.id}).`);
    if (trimmed) { setFeedbackText(""); setAttachments([]); }
    onAnnounce(`Screen image sent (${receipt.id}).`);
  }, onSendError);

  const scrubSecrets = async () => {
    try {
      const res = await cloakIpc.scrubFeedbackSecrets(feedbackText);
      setFeedbackText(res.scrubbed); setHasSecretBlock(false); setError(null);
      onAnnounce(res.count > 0 ? `Scrubbed ${res.count} secret(s). Review and press Send.` : "No secrets found.");
    } catch { setError("Could not scrub secrets automatically; please remove them manually."); }
  };

  const removeAttachment = (id: string) => { setAttachments((p) => p.filter((i) => i.id !== id)); setError(null); };
  const busyAny = sendFeedbackAction.busy || sendScreenAction.busy;

  return (
    <Modal open={open} onClose={onClose} title="Feedback & Bug Report" maxWidth="max-w-[580px]">
      <div className="space-y-4">
        <div className="flex items-center justify-between gap-2 text-[12px] text-sec">
          <span className="inline-flex items-center gap-1.5"><Bug aria-hidden="true" className="h-3.5 w-3.5 text-warn" />Cloak v{version} · Nothing leaves your device without your action.</span>
          <a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExternal(SUPPORT_URLS.x); }} aria-label="Follow Regents on X (x.com/regents_sh)" title="Open x.com/regents_sh"
            className="inline-flex items-center gap-1.5 rounded-full border border-hairline px-2.5 py-1 text-[11.5px] font-medium text-ink hover:bg-hover transition-colors"><XBrandMark /><span>@regents_sh</span></a>
        </div>

        <section className="rounded-[10px] border border-hairline bg-subtle p-3.5 space-y-2.5">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-[13px] font-semibold text-ink">Feedback</h3>
            <span className={`text-[11px] tabular-nums ${totalBytes > MAX_TOTAL_BYTES ? "text-err" : "text-muted"}`}>{formatBytes(totalBytes)} / 10 MB ({attachments.length}/{MAX_IMAGES})</span>
          </div>
          <textarea value={feedbackText} onChange={(e) => setFeedbackText(e.target.value)} rows={4} placeholder="Share feedback, describe a bug, or suggest an improvement…" aria-label="Feedback details"
            className="w-full rounded-[8px] border border-hairline bg-canvas px-3 py-2 text-[12.5px] text-ink placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-cta/40" />
          <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp" multiple className="hidden" onChange={(e) => void handleFiles(e.target.files)} />
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" onClick={() => fileInputRef.current?.click()}><ImagePlus aria-hidden="true" className="h-3.5 w-3.5" />Attach Images…</button>
            <button type="button" disabled={!trimmed} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50" onClick={() => void copy(trimmed, "feedback text", "feedback")}><Copy aria-hidden="true" className="h-3.5 w-3.5" />Copy Text</button>
            <a href={mailtoUrl} onClick={(e) => { e.preventDefault(); openExternal(mailtoUrl); }} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"><Mail aria-hidden="true" className="h-3.5 w-3.5" />Email…</a>
            <button type="button" disabled={busyAny || (!trimmed && attachments.length === 0)} onClick={() => void sendFeedbackAction.run()} className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50">
              <Send aria-hidden="true" className="h-3.5 w-3.5" />{sendFeedbackAction.busy ? "Sending…" : "Send"}
            </button>
          </div>
          {error && (
            <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-warn/40 bg-warn/10 px-2.5 py-1.5 text-[11.5px] text-warn">
              <span className="inline-flex items-center gap-1.5"><ShieldAlert aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />{error}</span>
              {hasSecretBlock && <button type="button" onClick={() => void scrubSecrets()} className="cloak-btn-secondary text-[11px] px-2 py-0.5">Scrub Secrets</button>}
            </div>
          )}
          {sendReceipt && <p className="inline-flex items-center gap-1.5 text-[11.5px] text-ok"><Check aria-hidden="true" className="h-3.5 w-3.5" />{sendReceipt}</p>}
          {attachments.length > 0 && (
            <ul className="space-y-1.5 pt-1">
              {attachments.map((item) => (
                <li key={item.id} className="flex items-center justify-between gap-2 rounded-[7px] border border-hairline bg-canvas px-2.5 py-1.5 text-[12px]">
                  <div className="flex items-center gap-2 min-w-0">
                    <img src={item.dataUrl} alt={item.name} className="h-7 w-10 rounded object-cover border border-hairline shrink-0" />
                    <span className="truncate font-medium text-ink">{item.name}</span>
                    <span className="text-[11px] tabular-nums text-muted shrink-0">{formatBytes(item.size)}</span>
                  </div>
                  <button type="button" aria-label={`Remove ${item.name}`} onClick={() => removeAttachment(item.id)} className="inline-flex h-6 w-6 items-center justify-center rounded hover:bg-hover text-muted hover:text-ink cursor-pointer"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button>
                </li>
              ))}
            </ul>
          )}
          <p className="text-[11px] text-muted">Direct Send supports up to 4 PNG/JPEG/WebP images (4 MB each, 10 MB total) with metadata stripped before upload. Leave out keys, recovery phrases, and private chats.</p>
        </section>

        <section className="rounded-[10px] border border-hairline bg-subtle p-3.5 space-y-3">
          <h3 className="text-[13px] font-semibold text-ink">Bug Report</h3>
          <div className="space-y-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <p className="text-[12.5px] font-medium text-ink">Send current Cloak screen image</p>
                <p className="text-[11.5px] text-muted">{capturedScreen ? `Captured current Cloak screen (${formatBytes(capturedScreen.size)}).` : "Captures your current Cloak screen locally so you can send or attach it."}</p>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <button type="button" disabled={busyAny || captureAction.busy} onClick={() => void sendScreenAction.run()} className="cloak-btn-primary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"><Send aria-hidden="true" className="h-3.5 w-3.5" />{sendScreenAction.busy ? "Sending…" : "Send"}</button>
                <button type="button" disabled={captureAction.busy || busyAny} onClick={() => void captureAction.run()} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"><Camera aria-hidden="true" className="h-3.5 w-3.5" />{captureAction.busy ? "Capturing…" : "Attach Image"}</button>
              </div>
            </div>
            {screenReceipt && <p className="inline-flex items-center gap-1.5 text-[11.5px] text-ok"><Check aria-hidden="true" className="h-3.5 w-3.5" />{screenReceipt}</p>}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="flex items-center gap-2 min-w-0">
              <div className="min-w-0"><p className="text-[12.5px] font-medium text-ink">Post on regents.sh/patchbay board</p><p className="text-[11.5px] text-muted truncate">regents.sh/patchbay/cloak</p></div>
              <button type="button" aria-label="Copy Patchbay board URL" title={`Copy ${SUPPORT_URLS.patchbay}`} onClick={() => void copy(SUPPORT_URLS.patchbay, "Patchbay board URL", "url")}
                className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] border border-hairline text-sec hover:bg-hover hover:text-ink cursor-pointer shrink-0">
                {copiedKey === "url" ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
              </button>
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              <button type="button" onClick={() => void copy(agentPrompt, "agent prompt for Patchbay", "agent")} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" title="Copy a Patchbay prompt for your AI agent">
                {copiedKey === "agent" ? <Check aria-hidden="true" className="h-3.5 w-3.5 text-ok" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}<span>{copiedKey === "agent" ? "Copied" : "Agent copy"}</span>
              </button>
              <button type="button" onClick={() => openExternal(SUPPORT_URLS.patchbay)} className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]"><span>Open</span><ExternalLink aria-hidden="true" className="h-3 w-3" /></button>
            </div>
          </div>
        </section>

        <div className="flex items-center justify-between gap-2 pt-1 text-[11.5px] text-muted">
          <a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExternal(SUPPORT_URLS.x); }} className="inline-flex items-center gap-1.5 text-sec hover:text-ink transition-colors" aria-label="Open x.com/regents_sh"><XBrandMark /><span>x.com/regents_sh</span></a>
          <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" onClick={onClose}><X aria-hidden="true" className="h-3.5 w-3.5" />Done</button>
        </div>
      </div>
    </Modal>
  );
}
