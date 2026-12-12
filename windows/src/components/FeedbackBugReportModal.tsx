import { useLayoutEffect, useRef, useState } from "react";
import { Bug, Camera, Check, ExternalLink, ImagePlus, Mail, Send, ShieldAlert, Trash2, X } from "lucide-react";
import { Modal } from "./Controls";
import { AlertBanner, CopyButton, SubtlePanel } from "./primitives";
import { buildPatchbayAgentPrompt, SUPPORT_URLS } from "./Feedback";
import { formatBytes, formatInt } from "../lib/format";
import { useKeyedAsync } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";

const MAX_IMAGES = 4, MAX_IMAGE_BYTES = 4 * 1024 * 1024, MAX_TOTAL_BYTES = 10 * 1024 * 1024, MAX_MESSAGE_CHARS = 8000, ALLOWED_MIME = new Set(["image/png", "image/jpeg", "image/webp"]);
const openExt = (url: string) => { window.open(url, "_blank", "noopener,noreferrer"); };
interface AttachedImage { id: string; name: string; size: number; dataUrl: string; isCurrentScreen?: boolean }
const blobToDataUrl = (blob: Blob) => new Promise<string>((res, rej) => { const r = new FileReader(); r.onload = () => (typeof r.result === "string" ? res(r.result) : rej(new Error("Could not encode image."))); r.onerror = () => rej(new Error("Could not read image.")); r.readAsDataURL(blob); });
const XMark = () => <svg aria-hidden="true" viewBox="0 0 24 24" className="h-3.5 w-3.5 fill-current"><path d="M18.244 2.25h3.308l-7.227 8.26 8.502 11.24H16.17l-5.214-6.817L4.99 21.75H1.68l7.73-8.835L1.254 2.25H8.08l4.713 6.231zm-1.161 17.52h1.833L7.084 4.126H5.117z" /></svg>;

export default function FeedbackBugReportModal({ open, version, currentScreenLabel, onClose, onAnnounce }: { open: boolean; version: string; currentScreenLabel: string; onClose: () => void; onAnnounce: (msg: string) => void }) {
  const [text, setText] = useState(""), [attachments, setAttachments] = useState<AttachedImage[]>([]);
  const [receipt, setReceipt] = useState<{ kind: "feedback" | "screen"; text: string } | null>(null);
  const latest = useRef({ text, attachments }), fileRef = useRef<HTMLInputElement | null>(null);
  useLayoutEffect(() => { latest.current = { text, attachments }; }, [text, attachments]);
  const action = useKeyedAsync(), { busy, error, setError } = action;
  const screen = attachments.find((i) => i.isCurrentScreen), totalBytes = attachments.reduce((s, i) => s + i.size, 0);
  const full = attachments.length >= MAX_IMAGES || totalBytes >= MAX_TOTAL_BYTES;
  const screenFull = !screen && full;
  // The native sender trims whitespace and counts Unicode code points, not UTF-16 units.
  const trimmed = text.trim(), characters = Array.from(trimmed);
  const remaining = MAX_MESSAGE_CHARS - characters.length;
  const limit = formatInt(MAX_MESSAGE_CHARS);
  const agentPrompt = buildPatchbayAgentPrompt({ version, note: text }), mailtoUrl = `mailto:${SUPPORT_URLS.email}?subject=${encodeURIComponent(`Cloak ${version} Feedback`)}&body=${encodeURIComponent(trimmed)}`;

  const handleFiles = async (files: FileList | null) => {
    if (!files?.length) return; let running = totalBytes; const added: AttachedImage[] = [];
    for (const f of Array.from(files)) {
      if (attachments.length + added.length >= MAX_IMAGES) { setError(`Direct send supports at most ${MAX_IMAGES} images.`); break; }
      if (!ALLOWED_MIME.has(f.type)) { setError(`Skipped ${f.name}: only PNG, JPEG, or WebP images can be sent.`); continue; }
      if (!f.size || f.size > MAX_IMAGE_BYTES) { setError(`Skipped ${f.name}: choose a nonempty image up to 4 MB.`); continue; }
      if (running + f.size > MAX_TOTAL_BYTES) { setError(`Skipped ${f.name}: total image attachments cannot exceed 10 MB.`); break; }
      try { added.push({ id: `${Date.now()}-${Math.random().toString(36).slice(2)}`, name: f.name, size: f.size, dataUrl: await blobToDataUrl(f) }); running += f.size; } catch { setError(`Could not read ${f.name}.`); }
    }
    if (added.length) { setAttachments([...attachments, ...added]); setReceipt(null); }
    if (fileRef.current) fileRef.current.value = "";
  };

  const captureSnapshot = async (): Promise<AttachedImage> => {
    const canvas = document.createElement("canvas"), [w, h] = [Math.min(window.innerWidth || 960, 1280), Math.min(window.innerHeight || 640, 800)];
    canvas.width = w; canvas.height = h; const ctx = canvas.getContext("2d");
    if (ctx) {
      const cs = getComputedStyle(document.documentElement);
      const bg = cs.getPropertyValue("--bg-canvas").trim() || "#14161a";
      const fgPrimary = cs.getPropertyValue("--text-primary").trim() || "#e5e7eb";
      const fgSecondary = cs.getPropertyValue("--text-secondary").trim() || "#9ca3af";
      ctx.fillStyle = bg; ctx.fillRect(0, 0, w, h);
      const heading = document.querySelector("main h1")?.textContent?.trim();
      for (const [y, color, font, line] of [[46, fgPrimary, "600 18px system-ui, -apple-system, sans-serif", `Regents Cloak v${version} · ${currentScreenLabel}`], [72, fgSecondary, "13px system-ui, -apple-system, sans-serif", `Captured locally (${w}×${h}) · ${new Date().toISOString()}`], ...(heading ? [[102, fgSecondary, "13px system-ui, -apple-system, sans-serif", `Active view: ${heading}`]] : [])] as Array<[number, string, string, string]>) { ctx.fillStyle = color; ctx.font = font; ctx.fillText(line, 28, y); }
    }
    const blob = await new Promise<Blob | null>((res) => canvas.toBlob(res, "image/png")); if (!blob) throw new Error("Could not encode screen PNG.");
    return { id: `screen-${Date.now()}`, name: `cloak-${version}-screen.png`, size: blob.size, dataUrl: await blobToDataUrl(blob), isCurrentScreen: true };
  };

  const withScreen = async () => {
    const shot = await captureSnapshot();
    const others = attachments.filter((i) => !i.isCurrentScreen);
    if (shot.size > MAX_IMAGE_BYTES || totalBytes - (screen?.size ?? 0) + shot.size > MAX_TOTAL_BYTES) {
      throw new Error("The screen image must fit within 4 MB per image and 10 MB total. Remove an image or send without the screen.");
    }
    return [shot, ...others];
  };
  const attachScreen = async () => {
    setAttachments(await withScreen());
    setReceipt(null);
    onAnnounce("Attached a summary image of this view.");
  };
  const send = (kind: "feedback" | "screen") => action.run(kind, async () => {
    setReceipt(null);
    const includeScreen = kind === "screen";
    const list = includeScreen && !screen ? await withScreen() : attachments;
    const changed = () => latest.current.text !== text || latest.current.attachments !== attachments;
    const res = await cloakIpc.submitCloakFeedback({
      kind: includeScreen ? (trimmed ? "bug_report" : "screenshot") : screen ? "bug_report" : "feedback",
      message: remaining < 0 ? characters.slice(0, MAX_MESSAGE_CHARS).join("") : trimmed, appVersion: version, activeView: currentScreenLabel,
      images: list.map((i) => ({ name: i.name, base64Data: i.dataUrl, isCurrentScreen: Boolean(i.isCurrentScreen) })),
    }).catch((e) => {
      if (changed()) throw new Error("The earlier draft could not be sent. Your edits are still here.");
      throw e;
    });
    const edited = changed();
    if (!res?.ok) throw new Error(edited ? "No confirmation for the earlier draft. Your edits are still here." : res?.message || "No delivery confirmation. Your draft is still here.");
    const countMatches = res.attachmentCount === list.length;
    let message = edited ? `Sent the earlier draft (${res.id}). Your edits are still here.`
      : `${includeScreen ? "Screen image" : "Feedback"} sent (${res.id}).`;
    if (remaining < 0) message += ` Only the first ${limit} characters were sent. Full draft kept.`;
    if (!countMatches) message += " The receipt shows a different image count. Draft kept.";
    else if (!edited && remaining >= 0 && (!includeScreen || trimmed)) { setText(""); setAttachments([]); }
    if (res.secretsRedacted) message += " Secrets redacted.";
    setReceipt({ kind, text: message });
    onAnnounce(message);
  });
  const scrub = () => action.run("scrub", async () => {
    const result = await cloakIpc.scrubFeedbackSecrets(text).catch((e) => {
      if (latest.current.text === text) throw e;
    });
    if (!result || latest.current.text !== text) return;
    setText(result.scrubbed);
    onAnnounce(result.count > 0 ? `Scrubbed ${plural(result.count, "secret", "secrets")}. Review and press Send.` : "No secrets found.");
  });

  return (
    <Modal open={open} busy={busy} editing={Boolean(trimmed || attachments.length)} onClose={onClose} title="Feedback & Bug Report" maxWidth="max-w-[580px]">
      <div className="space-y-4">
        <div className="flex items-center justify-between gap-2 text-[12px] text-sec">
          <span className="inline-flex items-center gap-1.5"><Bug aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-warn" />Cloak v{version} · Nothing leaves your device without your action.</span>
          <a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExt(SUPPORT_URLS.x); }} aria-label="Follow Regents on X (x.com/regents_sh)" title="Open x.com/regents_sh" className="inline-flex items-center gap-1.5 rounded-full border border-hairline px-2.5 py-1 text-[11.5px] font-medium text-ink hover:bg-hover transition-colors"><XMark /><span>@regents_sh</span></a>
        </div>
        <SubtlePanel className="rounded-[10px] p-3.5 space-y-2.5">
          <div className="flex items-center justify-between gap-2"><h3 className="text-[13px] font-semibold text-ink">Feedback</h3><span className={`text-[11px] tabular-nums ${totalBytes > MAX_TOTAL_BYTES ? "text-err" : "text-muted"}`}>{formatBytes(totalBytes)} / 10 MB ({attachments.length}/{MAX_IMAGES})</span></div>
          <textarea value={text} aria-describedby="feedback-length" onChange={(e) => { setText(e.target.value); setReceipt(null); if (!busy) setError(null); }} rows={4} placeholder="Share feedback, describe a bug, or suggest an improvement…" aria-label="Feedback details" className="w-full rounded-[8px] border border-hairline bg-canvas px-3 py-2 text-[12.5px] text-ink placeholder:text-muted focus:outline-none focus:ring-2 focus:ring-cta/40" />
          <p id="feedback-length" className={`text-right text-[11px] tabular-nums ${remaining < 0 ? "text-warn" : "text-muted"}`}>
            {remaining < 0 ? `Only the first ${limit} characters will be sent. Your full draft will stay here.` : `${plural(remaining, "character", "characters")} remaining`}
          </p>
          <input ref={fileRef} type="file" accept="image/png,image/jpeg,image/webp" multiple className="hidden" disabled={busy || full} onChange={(e) => { const files = e.target.files; void action.run("files", () => handleFiles(files)); }} />
          <div className="flex flex-wrap items-center gap-2">
            <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]" disabled={busy || full} onClick={() => fileRef.current?.click()}><ImagePlus aria-hidden="true" className="h-3.5 w-3.5" />{action.isBusy("files") ? "Reading…" : "Attach Images…"}</button>
            {trimmed && <CopyButton value={trimmed} label="Copy Text" onAnnounce={onAnnounce} announceMsg="Copied feedback text" className="cloak-btn-secondary text-[12px]" />}
            <a href={mailtoUrl} onClick={(e) => { e.preventDefault(); openExt(mailtoUrl); }} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"><Mail aria-hidden="true" className="h-3.5 w-3.5" />Email…</a>
            <button type="button" disabled={busy || (!trimmed && !attachments.length)} onClick={() => void send("feedback")} className="cloak-btn-primary ml-auto inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"><Send aria-hidden="true" className="h-3.5 w-3.5" />{action.isBusy("feedback") ? "Sending…" : "Send"}</button>
          </div>
          {error && <AlertBanner tone="warn" role="alert" icon={<ShieldAlert aria-hidden="true" className="h-3.5 w-3.5" />} actions={error.toLowerCase().includes("detected possible secrets") ? <button type="button" disabled={busy} onClick={() => void scrub()} className="cloak-btn-secondary text-[11px] px-2 py-0.5">Scrub Secrets</button> : undefined}><p className="text-[11.5px] [overflow-wrap:anywhere]">{error}</p></AlertBanner>}
          {receipt?.kind === "feedback" && <p role="status" className="inline-flex items-center gap-1.5 text-[11.5px] text-ok [overflow-wrap:anywhere]"><Check aria-hidden="true" className="h-3.5 w-3.5" />{receipt.text}</p>}
          {attachments.length > 0 && (
            <ul className="space-y-1.5 pt-1">{attachments.map((i) => (
              <li key={i.id} className="flex items-center justify-between gap-2 rounded-[7px] border border-hairline bg-canvas px-2.5 py-1.5 text-[12px]">
                <div className="flex items-center gap-2 min-w-0">
                  <img src={i.dataUrl} alt={i.name} className="h-7 w-10 rounded object-cover border border-hairline shrink-0" />
                  <span className="truncate font-medium text-ink" title={i.name}>{i.name}</span>
                  <span className="text-[11px] tabular-nums text-muted shrink-0">{formatBytes(i.size)}</span>
                </div>
                <button type="button" disabled={action.isBusy("files") || action.isBusy("capture")} aria-label={`Remove ${i.name}`} onClick={() => { setAttachments((p) => p.filter((x) => x.id !== i.id)); setError(null); setReceipt(null); }} className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-hover text-muted hover:text-ink cursor-pointer">
                  <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                </button>
              </li>
            ))}</ul>
          )}
          <p className="text-[11px] text-muted">Direct Send supports up to 4 PNG/JPEG/WebP images (4 MB each, 10 MB total). Leave out keys, recovery phrases, and private chats.</p>
        </SubtlePanel>
        <SubtlePanel className="rounded-[10px] p-3.5 space-y-3">
          <h3 className="text-[13px] font-semibold text-ink">Bug Report</h3>
          <div className="space-y-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0"><p className="text-[12.5px] font-medium text-ink">Send a summary image of this view</p><p className="text-[11.5px] text-muted">{screen ? `Attached screen summary (${formatBytes(screen.size)}).` : "Includes the view name, time and image size with your feedback and attached images."}</p></div>
              <div className="flex flex-wrap items-center gap-1.5"><button type="button" aria-label="Send screen image" disabled={busy || screenFull} onClick={() => void send("screen")} className="cloak-btn-primary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"><Send aria-hidden="true" className="h-3.5 w-3.5" />{action.isBusy("screen") ? "Sending…" : "Send"}</button><button type="button" disabled={busy || screenFull} onClick={() => void action.run("capture", attachScreen)} className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px] disabled:opacity-50"><Camera aria-hidden="true" className="h-3.5 w-3.5" />{action.isBusy("capture") ? "Capturing…" : screen ? "Replace Image" : "Attach Image"}</button></div>
            </div>
            {screenFull && <p className="text-[11.5px] text-warn">Remove an image to include the screen. The limit is 4 images and 10 MB total.</p>}
            {receipt?.kind === "screen" && <p role="status" className="inline-flex items-center gap-1.5 text-[11.5px] text-ok [overflow-wrap:anywhere]"><Check aria-hidden="true" className="h-3.5 w-3.5" />{receipt.text}</p>}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-hairline bg-canvas px-3 py-2.5">
            <div className="min-w-0"><p className="text-[12.5px] font-medium text-ink">Post on regents.sh/patchbay board</p><p className="text-[11.5px] text-muted truncate">regents.sh/patchbay/cloak</p></div>
              <div className="flex flex-wrap items-center gap-1.5">
                <CopyButton value={SUPPORT_URLS.patchbay} label="Copy URL" ariaLabel="Copy Patchbay board URL" onAnnounce={onAnnounce} announceMsg="Copied Patchbay board URL" className="cloak-btn-secondary text-[12px]" />
                <CopyButton value={agentPrompt} label="Agent copy" onAnnounce={onAnnounce} announceMsg="Copied agent prompt for Patchbay" className="cloak-btn-secondary text-[12px]" />
                <button type="button" onClick={() => openExt(SUPPORT_URLS.patchbay)} className="cloak-btn-primary inline-flex items-center gap-1 text-[12px]"><span>Open</span><ExternalLink aria-hidden="true" className="h-3 w-3" /></button>
              </div>
          </div>
        </SubtlePanel>
        <div className="flex items-center justify-between gap-2 pt-1 text-[11.5px] text-muted"><a href={SUPPORT_URLS.x} onClick={(e) => { e.preventDefault(); openExt(SUPPORT_URLS.x); }} className="inline-flex items-center gap-1.5 text-sec hover:text-ink transition-colors" aria-label="Open x.com/regents_sh"><XMark /><span>x.com/regents_sh</span></a><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[12px]" disabled={busy} onClick={onClose}><X aria-hidden="true" className="h-3.5 w-3.5" />Done</button></div>
      </div>
    </Modal>
  );
}
