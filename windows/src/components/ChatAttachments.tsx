import { useCallback, useState } from "react";
import { AudioWaveform, Check, Copy, FileText, Film, Image as ImageIcon, X } from "lucide-react";
import type { ChatAttachment, ChatAttachmentKind } from "../types/cloak";
import { Modal } from "./Controls";

/** The Mac's photo limits for local models (`LocalContext.maxVisionImageBytes`, `maxVisionImageEdge`). */
const PHOTO_MAX_BYTES = 1_500_000;
const PHOTO_MAX_EDGE = 1600;

/**
 * A photo redrawn as a JPEG at most 1600 px on its longest side and 1.5 MB, the copy the
 * Mac gives local models (`LocalContext.encodeImageForVision`). Redrawing also leaves out
 * the location and camera details stored in the original. Other files pass through.
 */
export async function photoForLocalModel(file: ChatAttachment): Promise<ChatAttachment> {
  if (file.kind !== "image" || !file.imageDataBase64) return file;
  const raw = atob(file.imageDataBase64);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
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
        return { ...file, imageMimeType: "image/jpeg", imageDataBase64: await base64Of(jpeg) };
      }
    }
  } finally {
    bitmap.close();
  }
  throw new Error(`"${file.name}" has too much detail to send. Try a smaller photo.`);
}

function base64Of(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

/**
 * A file, photo or recording on a message, or waiting to be sent with the next one.
 * While Cloak holds its contents in memory, clicking opens a preview (`ChatView.swift:1746`).
 */
export function AttachmentChip({
  name,
  truncated,
  kind,
  detail,
  file,
  onRemove,
}: {
  name: string;
  truncated: boolean;
  kind?: ChatAttachmentKind;
  detail?: string | null;
  /** The file with its text, transcript or base64 photo; missing once Cloak no longer holds it. */
  file: ChatAttachment | undefined;
  onRemove?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  const effectiveKind = file?.kind ?? kind ?? "text";
  const effectiveDetail = file?.detail ?? detail ?? null;
  const imageSrc =
    effectiveKind === "image" && file?.imageDataBase64
      ? `data:${file.imageMimeType ?? "image/png"};base64,${file.imageDataBase64}`
      : null;

  return (
    <>
      <span
        className="inline-flex max-w-full items-center gap-1 rounded-full py-1 pr-1.5 pl-2 text-[11.5px]"
        style={{ background: "var(--bg-hover)", color: "var(--text-primary)" }}
      >
        <button
          type="button"
          disabled={!file}
          onClick={() => setOpen(true)}
          title={
            file
              ? undefined
              : "Cloak clears attached file contents when it closes. Attach it again to use it."
          }
          className="inline-flex min-w-0 items-center gap-1.5 cursor-pointer disabled:cursor-default"
        >
          {imageSrc ? (
            <img
              src={imageSrc}
              alt=""
              className="h-4 w-4 shrink-0 rounded-[3px] object-cover"
            />
          ) : effectiveKind === "image" ? (
            <ImageIcon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
          ) : effectiveKind === "audio" ? (
            <AudioWaveform aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
          ) : effectiveKind === "video" ? (
            <Film aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
          ) : (
            <FileText aria-hidden="true" className="h-3 w-3 shrink-0" style={{ color: "var(--text-muted)" }} />
          )}
          <span className="truncate font-medium">{name}</span>
          {effectiveDetail && (
            <span style={{ color: "var(--text-muted)" }}>· {effectiveDetail}</span>
          )}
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
      {open && file && <AttachmentPreview file={file} onClose={close} />}
    </>
  );
}

/** Preview modal for an attached photo, then the text Cloak read in the file or photo (`ChatView.swift:1749`). */
function AttachmentPreview({ file, onClose }: { file: ChatAttachment; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  const imageSrc =
    file.kind === "image" && file.imageDataBase64
      ? `data:${file.imageMimeType ?? "image/png"};base64,${file.imageDataBase64}`
      : null;
  const both = imageSrc !== null && file.text !== "";

  const copy = () => {
    navigator.clipboard.writeText(file.text).then(() => setCopied(true), () => setCopied(false));
  };

  const subtitle = [file.detail, file.truncated ? "Excerpt" : null].filter(Boolean).join(" · ") || undefined;

  return (
    <Modal open title={file.name} subtitle={subtitle} onClose={onClose} maxWidth="max-w-2xl">
      <div className="space-y-3 pt-3">
        {imageSrc && (
          <div
            className="flex items-center justify-center rounded-[8px] p-3"
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            <img
              src={imageSrc}
              alt={file.name}
              className={`${both ? "max-h-[30vh]" : "max-h-[55vh]"} max-w-full rounded-[6px] object-contain`}
            />
          </div>
        )}
        {file.text && (
          <pre
            className={`font-mono-cloak ${both ? "max-h-[30vh]" : "max-h-[50vh]"} overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] p-3 text-[12px]`}
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            {file.text}
          </pre>
        )}
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
            Stays strictly on this PC. Never sent to cloud models.
          </span>
          {file.text && (
            <button type="button" onClick={copy} className="cloak-btn-secondary inline-flex items-center gap-1.5">
              {copied ? (
                <Check aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
              ) : (
                <Copy aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              {copied ? "Copied" : "Copy Text"}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
