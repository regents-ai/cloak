import { useState } from "react";
import { AudioWaveform, FileText, Film, Image as ImageIcon, X } from "lucide-react";
import type { ChatAttachment, ChatAttachmentKind } from "../types/cloak";
import { Modal } from "./Controls";
import { CopyButton } from "./primitives";

const PHOTO_MAX_BYTES = 1_500_000;
const PHOTO_MAX_EDGE = 1600;
const KIND_ICON: Partial<Record<ChatAttachmentKind, typeof FileText>> = { image: ImageIcon, audio: AudioWaveform, video: Film, text: FileText };

/** Redraws a photo as a stripped JPEG <= 1600px / 1.5 MB for local vision models. */
export async function photoForLocalModel(file: ChatAttachment): Promise<ChatAttachment> {
  if (file.kind !== "image" || !file.imageDataBase64) return file;
  const bytes = Uint8Array.from(atob(file.imageDataBase64), (c) => c.charCodeAt(0));
  const bitmap = await createImageBitmap(new Blob([bytes], { type: file.imageMimeType ?? "image/png" })).catch(() => {
    throw new Error(`Couldn't read "${file.name}".`);
  });
  try {
    const scale = Math.min(1, PHOTO_MAX_EDGE / Math.max(bitmap.width, bitmap.height));
    const width = Math.max(1, Math.round(bitmap.width * scale));
    const height = Math.max(1, Math.round(bitmap.height * scale));
    const canvas = new OffscreenCanvas(width, height);
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error(`Couldn't read "${file.name}".`);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, width, height);
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(bitmap, 0, 0, width, height);
    for (const quality of [0.85, 0.72, 0.58]) {
      const jpeg = await canvas.convertToBlob({ type: "image/jpeg", quality });
      if (jpeg.size <= PHOTO_MAX_BYTES) {
        const b64 = await new Promise<string>((resolve, reject) => {
          const r = new FileReader();
          r.onload = () => { const u = String(r.result); resolve(u.slice(u.indexOf(",") + 1)); };
          r.onerror = () => reject(r.error);
          r.readAsDataURL(jpeg);
        });
        return { ...file, imageMimeType: "image/jpeg", imageDataBase64: b64 };
      }
    }
  } finally { bitmap.close(); }
  throw new Error(`"${file.name}" has too much detail to send. Try a smaller photo.`);
}

export function AttachmentChip({
  name, truncated, kind, detail, file, onRemove,
}: {
  name: string; truncated: boolean; kind?: ChatAttachmentKind; detail?: string | null;
  file: ChatAttachment | undefined; onRemove?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const effectiveKind = file?.kind ?? kind ?? "text";
  const effectiveDetail = file?.detail ?? detail ?? null;
  const imageSrc = effectiveKind === "image" && file?.imageDataBase64
    ? `data:${file.imageMimeType ?? "image/png"};base64,${file.imageDataBase64}`
    : null;
  const Icon = KIND_ICON[effectiveKind] ?? FileText;

  return (
    <>
      <span className="inline-flex max-w-full items-center gap-1 rounded-full bg-hover text-ink py-1 pr-1.5 pl-2 text-[11.5px]">
        <button type="button" disabled={!file} onClick={() => setOpen(true)}
          title={file ? undefined : "Cloak clears attached file contents when it closes. Attach it again to use it."}
          className="inline-flex min-w-0 items-center gap-1.5 cursor-pointer disabled:cursor-default">
          {imageSrc
            ? <img src={imageSrc} alt="" className="h-4 w-4 shrink-0 rounded-[3px] object-cover" />
            : <Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />}
          <span className="truncate font-medium">{name}</span>
          {effectiveDetail && <span className="text-muted">· {effectiveDetail}</span>}
          {truncated && <span className="text-muted">· excerpt</span>}
          {!file && <span className="font-medium text-warn">· Reattach to use</span>}
        </button>
        {onRemove && (
          <button type="button" aria-label={`Remove ${name}`} title="Remove" onClick={onRemove}
            className="inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-full cursor-pointer text-muted transition-colors duration-150 hover:bg-active">
            <X aria-hidden="true" className="h-3 w-3" />
          </button>
        )}
      </span>
      {open && file && <AttachmentPreview file={file} onClose={() => setOpen(false)} />}
    </>
  );
}

function AttachmentPreview({ file, onClose }: { file: ChatAttachment; onClose: () => void }) {
  const imageSrc = file.kind === "image" && file.imageDataBase64
    ? `data:${file.imageMimeType ?? "image/png"};base64,${file.imageDataBase64}`
    : null;
  const both = imageSrc !== null && file.text !== "";
  const subtitle = [file.detail, file.truncated ? "Excerpt" : null].filter(Boolean).join(" · ") || undefined;

  return (
    <Modal open title={file.name} subtitle={subtitle} onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-3 pt-3">
        {imageSrc && (
          <div className="flex items-center justify-center rounded-[8px] bg-subtle border border-hairline p-3">
            <img src={imageSrc} alt={file.name} className={`${both ? "max-h-[30vh]" : "max-h-[55vh]"} max-w-full rounded-[6px] object-contain`} />
          </div>
        )}
        {file.text && (
          <pre className={`font-mono-cloak ${both ? "max-h-[30vh]" : "max-h-[50vh]"} overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] bg-subtle border border-hairline p-3 text-[12px]`}>
            {file.text}
          </pre>
        )}
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11.5px] text-muted">Stays strictly on this PC. Never sent to cloud models.</span>
          {file.text && <CopyButton value={file.text} label="Copy Text" />}
        </div>
      </div>
    </Modal>
  );
}
