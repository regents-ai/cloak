import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy, X } from "lucide-react";

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  disabled?: boolean;
}

/** WAI-ARIA radiogroup segmented control with Left/Right arrow navigation. */
export function SegmentedControl<T extends string>({
  ariaLabel,
  options,
  value,
  onChange,
}: {
  ariaLabel: string;
  options: Array<SegmentedOption<T>>;
  value: T | null;
  onChange: (next: T) => void;
}) {
  const buttonsRef = useRef<Array<HTMLButtonElement | null>>([]);
  const handleKeyDown = (index: number, e: React.KeyboardEvent) => {
    const enabled = options.map((opt, idx) => ({ opt, idx })).filter(({ opt }) => !opt.disabled);
    if (!enabled.length) return;
    const pos = enabled.findIndex((x) => x.idx === index);
    const delta = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!delta) return;
    e.preventDefault();
    const target = enabled[(pos + delta + enabled.length) % enabled.length];
    onChange(target.opt.value);
    buttonsRef.current[target.idx]?.focus();
  };

  return (
    <div
      role="radiogroup"
      aria-label={ariaLabel}
      className="flex max-w-full overflow-x-auto items-center gap-1 rounded-[7px] p-1 bg-subtle border border-hairline"
    >
      {options.map((opt, idx) => {
        const selected = value === opt.value;
        return (
          <button
            key={opt.value}
            ref={(el) => { buttonsRef.current[idx] = el; }}
            type="button"
            role="radio"
            aria-checked={selected}
            disabled={opt.disabled}
            tabIndex={selected || (value === null && idx === 0) ? 0 : -1}
            onKeyDown={(e) => handleKeyDown(idx, e)}
            onClick={() => !opt.disabled && onChange(opt.value)}
            className={`flex-1 shrink-0 whitespace-nowrap rounded-[5px] px-3 py-1.5 text-[12.5px] font-medium cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed ${
              selected ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.12)]" : "bg-transparent text-sec"
            }`}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/** Accessible toggle switch (`role="switch"`). */
export function Switch({
  checked,
  onChange,
  label,
  disabled = false,
  id,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
  id?: string;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => !disabled && onChange(!checked)}
      className={`relative inline-flex h-[22px] w-[40px] shrink-0 items-center rounded-full transition-colors duration-150 ease-[var(--ease-out)] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed ${
        checked ? "bg-ok" : "bg-strong"
      }`}
    >
      <span
        aria-hidden="true"
        className={`inline-block h-[16px] w-[16px] rounded-full bg-white shadow-xs transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${
          checked ? "translate-x-[21px]" : "translate-x-[3px]"
        }`}
      />
    </button>
  );
}

/** Progressive-disclosure accordion row. */
export function Disclosure({
  title,
  subtitle,
  open,
  onToggle,
  children,
}: {
  title: string;
  subtitle?: string;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const panelId = useId();
  return (
    <div className="cloak-subtle">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={onToggle}
        className="flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-left text-[13px] font-medium cursor-pointer rounded-[8px] transition-colors duration-150 text-ink"
      >
        <span className="flex items-center gap-2 min-w-0">
          <ChevronRight
            aria-hidden="true"
            className={`h-4 w-4 shrink-0 text-muted transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${open ? "rotate-90" : ""}`}
          />
          <span className="truncate">{title}</span>
          {subtitle && <span className="hidden sm:inline truncate text-[12px] font-normal text-muted">{subtitle}</span>}
        </span>
      </button>
      {open && (
        <div id={panelId} className="cloak-disclosure-panel px-3.5 pb-3.5 pt-2 space-y-3 border-t border-hairline">
          {children}
        </div>
      )}
    </div>
  );
}

/** Monospace copyable code snippet with visual checkmark feedback. */
export function CopySnippet({
  value,
  label,
  onCopied,
  multiline = false,
  autoFocus = false,
}: {
  value: string;
  label?: string;
  onCopied?: (msg: string) => void;
  multiline?: boolean;
  autoFocus?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      onCopied?.(label ? `Copied ${label}` : "Copied to clipboard");
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      onCopied?.("Select text to copy manually");
    }
  };

  return (
    <div className={`flex justify-between gap-2 rounded-[6px] px-2.5 py-1.5 bg-input border border-hairline ${multiline ? "items-start" : "items-center"}`}>
      <code
        className={`font-mono-cloak min-w-0 flex-1 text-[12px] select-all ${
          multiline ? "max-h-[8lh] overflow-y-auto whitespace-pre-wrap leading-[1.5] [overflow-wrap:anywhere]" : "truncate"
        }`}
      >
        {value}
      </code>
      <button
        type="button"
        autoFocus={autoFocus}
        onClick={handleCopy}
        aria-label={label ? `Copy ${label}` : "Copy snippet"}
        className={`inline-flex shrink-0 items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 ${
          copied ? "bg-ok-bg text-ok" : "bg-hover text-sec"
        }`}
      >
        {copied ? <Check aria-hidden="true" className="h-3.5 w-3.5" /> : <Copy aria-hidden="true" className="h-3.5 w-3.5" />}
        <span>{copied ? "Copied" : "Copy"}</span>
      </button>
    </div>
  );
}

const PILL_CLASS = {
  green: "text-ok bg-ok-bg border-ok-border",
  amber: "text-warn bg-warn-bg border-warn-border",
  red: "text-err bg-err-bg border-err-border",
  blue: "text-info cloak-tone-info",
  neutral: "text-sec bg-hover border-hairline",
} as const;

/** Status pill that always pairs an icon/dot and visible text (WCAG 1.4.1). */
export function StatusPill({
  tone,
  icon,
  children,
}: {
  tone: "green" | "amber" | "red" | "blue" | "neutral";
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <span className={`inline-flex shrink-0 whitespace-nowrap items-center gap-1 rounded-full border px-2 py-0.5 text-[11.5px] font-semibold leading-tight ${PILL_CLASS[tone]}`}>
      {icon}
      <span>{children}</span>
    </span>
  );
}

/** Accessible modal dialog backed by native `<dialog>`. */
export function Modal({
  open, title, subtitle, onClose, children, maxWidth = "max-w-lg",
  id, hideHeader = false, bodyClassName, variant = "modal", titleIcon, headerActions, closeLabel = "Close dialog",
}: {
  open: boolean; title?: string; subtitle?: string; onClose: () => void; children: ReactNode;
  maxWidth?: string; id?: string; hideHeader?: boolean; bodyClassName?: string;
  variant?: "modal" | "drawer"; titleIcon?: ReactNode; headerActions?: ReactNode; closeLabel?: string;
}) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!open || !dialog) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) dialog.showModal();
    (dialog.querySelector<HTMLElement>("[data-autofocus]") ?? dialog).focus();
    return () => opener?.focus();
  }, [open]);
  if (!open) return null;
  const frame = variant === "drawer"
    ? `cloak-drawer m-0 ml-auto h-screen max-h-screen w-full ${maxWidth} overflow-hidden bg-card text-ink border-l border-strong shadow-[var(--shadow-float)] p-0`
    : `cloak-modal m-auto w-[calc(100vw-2rem)] ${maxWidth} max-h-[85vh] overflow-y-auto overscroll-contain rounded-[12px] ${hideHeader ? "flex flex-col p-0" : "p-5"} bg-card text-ink border border-strong shadow-[var(--shadow-float)]`;
  return (
    <dialog
      id={id}
      ref={dialogRef}
      aria-labelledby={hideHeader ? undefined : titleId}
      tabIndex={-1}
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onClose={onClose}
      onMouseDown={(e) => {
        const box = e.currentTarget.getBoundingClientRect();
        if (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom) onClose();
      }}
      className={`${frame} backdrop:bg-[rgba(10,10,10,0.45)] backdrop:backdrop-blur-[3px]`}
    >
      <div className={variant === "drawer" ? "flex h-full flex-col" : ""}>
        {!hideHeader && (
          <div className={`flex items-start justify-between gap-3 border-b border-hairline ${variant === "drawer" ? "px-5 py-4 shrink-0" : "pb-3"}`}>
            <div className="min-w-0">
              <h2 id={titleId} className="flex items-center gap-2 text-[15px] font-semibold tracking-tight">{titleIcon}<span>{title}</span></h2>
              {subtitle && <p className="mt-0.5 text-[12px] text-sec">{subtitle}</p>}
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              {headerActions}
              <button
                type="button"
                onClick={onClose}
                aria-label={closeLabel}
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-[6px] cursor-pointer text-sec bg-hover"
              >
                <X aria-hidden="true" className="h-4 w-4" />
              </button>
            </div>
          </div>
        )}
        <div className={bodyClassName ?? (variant === "drawer" ? "min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 py-4" : hideHeader ? "" : "pt-4")}>{children}</div>
      </div>
    </dialog>
  );
}

export function ConfirmModal({ open, title, body, confirmLabel, busyLabel, cancelLabel = "Cancel", busy = false, danger = false, onConfirm, onClose }: {
  open: boolean; title: string; body: ReactNode; confirmLabel: string; busyLabel?: string; cancelLabel?: string;
  busy?: boolean; danger?: boolean; onConfirm: () => void; onClose: () => void;
}) {
  return (
    <Modal open={open} title={title} onClose={() => !busy && onClose()} maxWidth="max-w-md">
      <div className="space-y-4">
        <div className="text-[13px] text-sec leading-relaxed">{body}</div>
        <div className="flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onClose}>{cancelLabel}</button>
          <button type="button" className={danger ? "cloak-btn-danger" : "cloak-btn-primary"} disabled={busy} onClick={onConfirm}>{busy ? (busyLabel ?? `${confirmLabel}…`) : confirmLabel}</button>
        </div>
      </div>
    </Modal>
  );
}

/** High-stakes destructive confirmation button with asymmetric press-and-hold timing. */
export function HoldToConfirmButton({
  onConfirm, children, holdingLabel, durationMs = 1500, disabled = false, className = "cloak-btn-danger",
}: {
  onConfirm: () => void | Promise<void>; children: ReactNode; holdingLabel?: ReactNode;
  durationMs?: number; disabled?: boolean; className?: string;
}) {
  const [holding, setHolding] = useState(false);
  const timerRef = useRef<number | null>(null);
  const confirmedRef = useRef(false);

  const cancel = () => {
    if (timerRef.current !== null) { window.clearTimeout(timerRef.current); timerRef.current = null; }
    setHolding(false);
  };
  useEffect(() => cancel, []);
  useEffect(() => { if (disabled) cancel(); }, [disabled]);

  const begin = () => {
    if (disabled || holding) return;
    confirmedRef.current = false;
    setHolding(true);
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      confirmedRef.current = true;
      setHolding(false);
      void onConfirm();
    }, durationMs);
  };

  return (
    <button
      type="button" disabled={disabled} data-holding={holding ? "true" : undefined}
      aria-description={`Press and hold for ${(durationMs / 1000).toFixed(1)} seconds to confirm`}
      title={`Hold ${(durationMs / 1000).toFixed(1)}s to confirm`}
      onPointerDown={(e) => { if (e.button !== 0 && e.pointerType === "mouse") return; e.currentTarget.setPointerCapture?.(e.pointerId); begin(); }}
      onPointerUp={(e) => { e.currentTarget.releasePointerCapture?.(e.pointerId); cancel(); }}
      onPointerCancel={cancel} onLostPointerCapture={cancel} onBlur={cancel}
      onKeyDown={(e) => { if ((e.key === " " || e.key === "Enter") && !e.repeat) { e.preventDefault(); begin(); } }}
      onKeyUp={(e) => { if (e.key === " " || e.key === "Enter") { e.preventDefault(); cancel(); } }}
      onClick={(e) => { if (!confirmedRef.current) e.preventDefault(); }}
      className={`cloak-hold-btn ${className}`}
    >
      <span aria-hidden="true" className="cloak-hold-overlay"
        style={holding && durationMs !== 1500 ? { transitionDuration: `${durationMs}ms` } : undefined} />
      <span className="relative z-10 inline-flex items-center gap-1.5">{holding && holdingLabel ? holdingLabel : children}</span>
    </button>
  );
}

export function MonospaceLogCard({ headingId, title, subtitle, ariaLabel, text, emptyText, heightClass = "h-[140px]", headerActions, footer }: {
  headingId: string; title: string; subtitle?: string; ariaLabel: string; text: string | null; emptyText: string;
  heightClass?: string; headerActions?: ReactNode; footer?: ReactNode;
}) {
  const box = useRef<HTMLPreElement>(null);
  useEffect(() => { if (box.current) box.current.scrollTop = box.current.scrollHeight; }, [text]);
  return (
    <section aria-labelledby={headingId} className="cloak-card">
      <div className="space-y-3 p-4">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2 id={headingId} className="text-[14px] font-semibold">{title}</h2>
            {subtitle && <p className="mt-1 text-[12.5px] text-sec">{subtitle}</p>}
          </div>
          {headerActions && <div className="flex shrink-0 items-center gap-2">{headerActions}</div>}
        </div>
        <pre ref={box} tabIndex={0} aria-label={ariaLabel}
          className={`font-mono-cloak ${heightClass} overflow-auto rounded-[8px] p-2.5 text-[11.5px] leading-[1.5] bg-input border border-hairline ${text ? "text-ink" : "text-sec"}`}>
          {text === null ? "" : text || emptyText}
        </pre>
        {footer}
      </div>
    </section>
  );
}
